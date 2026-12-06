use super::*;
use crate::model::ProviderConfig;
use futures_util::StreamExt;
use serde_json::{json, Value};
use tokio::sync::mpsc::Sender;
use tokio::time::Duration;

pub struct AnthropicProvider {
    cfg: ProviderConfig,
    key: Option<String>,
    http: reqwest::Client,
}

impl AnthropicProvider {
    pub fn new(cfg: ProviderConfig, key: Option<String>, http: reqwest::Client) -> Self {
        Self { cfg, key, http }
    }

    fn url(&self, path: &str) -> String {
        format!("{}/{}", self.cfg.base_url.trim_end_matches('/'), path)
    }

    fn anthropic_messages(messages: &[ChatMessage]) -> (String, Vec<Value>) {
        let mut system = String::new();
        let mut out: Vec<Value> = Vec::new();
        for m in messages {
            match m.role.as_str() {
                "system" => {
                    if !system.is_empty() {
                        system.push_str("\n\n");
                    }
                    system.push_str(&m.content);
                }
                "tool" => {
                    // Attach tool results to a user turn, merging adjacent blocks.
                    let block = json!({
                        "type": "tool_result",
                        "tool_use_id": m.tool_call_id.clone().unwrap_or_default(),
                        "content": m.content,
                    });
                    if let Some(last) = out.last_mut() {
                        if last["role"] == json!("user") {
                            if let Some(arr) = last.get_mut("content").and_then(|c| c.as_array_mut()) {
                                arr.push(block);
                                continue;
                            }
                        }
                    }
                    out.push(json!({"role":"user","content":[block]}));
                }
                "assistant" => {
                    let mut blocks: Vec<Value> = Vec::new();
                    if !m.content.is_empty() {
                        blocks.push(json!({"type":"text","text":m.content}));
                    }
                    for c in &m.tool_calls {
                        blocks.push(json!({
                            "type": "tool_use",
                            "id": c.id,
                            "name": c.name,
                            "input": c.arguments,
                        }));
                    }
                    out.push(json!({"role":"assistant","content":blocks}));
                }
                _ => {
                    let mut blocks: Vec<Value> = Vec::new();
                    if !m.content.is_empty() {
                        blocks.push(json!({"type":"text","text":m.content}));
                    }
                    for image in &m.images {
                        blocks.push(json!({
                            "type": "image",
                            "source": {
                                "type": "base64",
                                "media_type": image.mime,
                                "data": image.data_base64,
                            }
                        }));
                    }
                    if blocks.is_empty() {
                        blocks.push(json!({"type":"text","text":"(empty)"}));
                    }
                    out.push(json!({"role":"user","content":blocks}));
                }
            }
        }
        // Anthropic requires non-empty content.
        for m in &mut out {
            if m["content"].as_array().map(|a| a.is_empty()).unwrap_or(false) {
                m["content"] = json!([{"type":"text","text":"(empty)"}]);
            }
        }
        (system, out)
    }
}

#[async_trait]
impl LlmProvider for AnthropicProvider {
    fn id(&self) -> &str {
        &self.cfg.id
    }
    fn model(&self) -> &str {
        &self.cfg.model
    }
    fn config(&self) -> &ProviderConfig {
        &self.cfg
    }

    async fn stream(&self, req: ChatRequest, tx: Sender<Result<StreamEvent>>) -> Result<()> {
        let key = self
            .key
            .clone()
            .filter(|k| !k.is_empty())
            .ok_or_else(|| HarnessError::Provider("Anthropic API key is not configured".into()))?;
        let (system, messages) = Self::anthropic_messages(&req.messages);
        let mut body = json!({
            "model": if req.model.is_empty() { &self.cfg.model } else { &req.model },
            "messages": messages,
            "max_tokens": req.max_tokens,
            "temperature": req.temperature,
            "top_p": req.top_p,
            "stream": req.stream && self.cfg.stream,
        });
        if !system.is_empty() {
            body["system"] = json!(system);
        }
        if !req.tools.is_empty() && self.cfg.tool_calling {
            body["tools"] = json!(req.tools.iter().map(|t| json!({
                "name": t.name,
                "description": t.description,
                "input_schema": t.parameters,
            })).collect::<Vec<_>>());
        }
        if let Some(fmt) = req.response_format {
            body["output_config"] = json!({"format": fmt});
        }

        let mut attempts = 0u32;
        loop {
            attempts += 1;
            let mut rb = self
                .http
                .post(self.url("messages"))
                .header("x-api-key", &key)
                .header("anthropic-version", "2023-06-01")
                .json(&body)
                .timeout(Duration::from_secs(self.cfg.timeout_secs));
            if req.stream && self.cfg.stream {
                rb = rb.header("accept", "text/event-stream");
            }
            match rb.send().await {
                Ok(r) if r.status().is_success() => {
                    return self.consume(r, req.stream && self.cfg.stream, tx).await;
                }
                Ok(r) => {
                    let status = r.status();
                    let text = r.text().await.unwrap_or_default();
                    if (status.as_u16() == 429 || status.is_server_error()) && attempts <= self.cfg.max_retries {
                        let wait = self.cfg.retry_base_ms * (1u64 << (attempts - 1));
                        tokio::time::sleep(Duration::from_millis(wait)).await;
                        continue;
                    }
                    let msg = format!("Anthropic HTTP {status}: {}", truncate(&text, 800));
                    let _ = tx.send(Err(HarnessError::Provider(msg.clone()))).await;
                    return Err(HarnessError::Provider(msg));
                }
                Err(e) => {
                    if attempts <= self.cfg.max_retries {
                        let wait = self.cfg.retry_base_ms * (1u64 << (attempts - 1));
                        tokio::time::sleep(Duration::from_millis(wait)).await;
                        continue;
                    }
                    let msg = format!("Anthropic connection failed: {e}");
                    let _ = tx.send(Err(HarnessError::Network(msg.clone()))).await;
                    return Err(HarnessError::Network(msg));
                }
            }
        }
    }

    async fn list_models(&self) -> Result<Vec<ModelInfo>> {
        // Anthropic does not expose a public models listing on all plans; return
        // the configured model with a clear capability note.
        Ok(vec![ModelInfo { id: self.cfg.model.clone(), owned_by: Some("anthropic".into()), context_window: Some(self.cfg.context_window) }])
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            streaming: true,
            tool_calling: self.cfg.tool_calling,
            structured_output: true,
            embeddings: false,
            models_listing: false,
            reasoning: true,
            notes: vec!["Anthropic Messages API".into()],
        }
    }
}

impl AnthropicProvider {
    async fn consume(&self, resp: reqwest::Response, stream: bool, tx: Sender<Result<StreamEvent>>) -> Result<()> {
        if !stream {
            let v: Value = resp.json().await?;
            if let Some(arr) = v.get("content").and_then(|c| c.as_array()) {
                for block in arr {
                    match block.get("type").and_then(|t| t.as_str()) {
                        Some("text") => {
                            if let Some(t) = block.get("text").and_then(|t| t.as_str()) {
                                let _ = tx.send(Ok(StreamEvent::Text(t.to_string()))).await;
                            }
                        }
                        Some("tool_use") => {
                            let id = block.get("id").and_then(|v| v.as_str()).unwrap_or_default().to_string();
                            let name = block.get("name").and_then(|v| v.as_str()).unwrap_or_default().to_string();
                            let input = block.get("input").cloned().unwrap_or(json!({}));
                            let _ = tx.send(Ok(StreamEvent::ToolCallStart { index: 0, id, name })).await;
                            let _ = tx.send(Ok(StreamEvent::ToolCallArguments { index: 0, delta: input.to_string() })).await;
                        }
                        _ => {}
                    }
                }
            }
            if let Some(u) = v.get("usage") {
                let _ = tx
                    .send(Ok(StreamEvent::Usage {
                        input_tokens: u.get("input_tokens").and_then(|x| x.as_u64()).unwrap_or(0),
                        output_tokens: u.get("output_tokens").and_then(|x| x.as_u64()).unwrap_or(0),
                    }))
                    .await;
            }
            let reason = v.get("stop_reason").and_then(|r| r.as_str()).unwrap_or("stop");
            let _ = tx.send(Ok(StreamEvent::Finish { reason: reason.into() })).await;
            return Ok(());
        }

        let mut bytes = resp.bytes_stream();
        // Buffer raw bytes: a chunk boundary can split a multi-byte UTF-8
        // character, and from_utf8_lossy would turn Cyrillic into U+FFFD.
        let mut buffer: Vec<u8> = Vec::new();
        let mut current_tool: Option<(usize, String, String)> = None;
        let mut usage_in = 0u64;
        let mut usage_out = 0u64;
        while let Some(chunk) = bytes.next().await {
            let chunk = match chunk {
                Ok(c) => c,
                Err(e) => {
                    let msg = format!("Anthropic stream read failed: {e}");
                    let _ = tx.send(Err(HarnessError::Network(msg.clone()))).await;
                    return Err(HarnessError::Network(msg));
                }
            };
            buffer.extend_from_slice(&chunk);
            while let Some(pos) = buffer.iter().position(|v| *v == b'\n') {
                let line = String::from_utf8_lossy(&buffer[..pos]).trim_end_matches('\r').to_string();
                buffer.drain(..=pos);
                let Some(data) = line.strip_prefix("data:") else { continue };
                let data = data.trim();
                if data.is_empty() || data == "[DONE]" {
                    continue;
                }
                let Ok(v) = serde_json::from_str::<Value>(data) else { continue };
                match v.get("type").and_then(|t| t.as_str()).unwrap_or_default() {
                    "error" => {
                        let msg = format!("Anthropic stream error: {}", v.get("error").cloned().unwrap_or(Value::Null));
                        let _ = tx.send(Err(HarnessError::Provider(msg.clone()))).await;
                        return Err(HarnessError::Provider(msg));
                    }
                    "content_block_start" => {
                        let idx = v.get("index").and_then(|i| i.as_u64()).unwrap_or(0) as usize;
                        if let Some(block) = v.get("content_block") {
                            if block.get("type").and_then(|t| t.as_str()) == Some("tool_use") {
                                let id = block.get("id").and_then(|i| i.as_str()).unwrap_or_default().to_string();
                                let name = block.get("name").and_then(|n| n.as_str()).unwrap_or_default().to_string();
                                current_tool = Some((idx, id.clone(), name.clone()));
                                let _ = tx.send(Ok(StreamEvent::ToolCallStart { index: idx, id, name })).await;
                            }
                        }
                    }
                    "content_block_delta" => {
                        let idx = v.get("index").and_then(|i| i.as_u64()).unwrap_or(0) as usize;
                        if let Some(delta) = v.get("delta") {
                            match delta.get("type").and_then(|t| t.as_str()) {
                                Some("text_delta") => {
                                    if let Some(t) = delta.get("text").and_then(|t| t.as_str()) {
                                        let _ = tx.send(Ok(StreamEvent::Text(t.to_string()))).await;
                                    }
                                }
                                Some("thinking_delta") => {
                                    if let Some(t) = delta.get("thinking").and_then(|t| t.as_str()) {
                                        let _ = tx.send(Ok(StreamEvent::Reasoning(t.to_string()))).await;
                                    }
                                }
                                Some("input_json_delta") => {
                                    if let Some(p) = delta.get("partial_json").and_then(|p| p.as_str()) {
                                        let _ = tx.send(Ok(StreamEvent::ToolCallArguments { index: idx, delta: p.to_string() })).await;
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    "content_block_stop" => {
                        current_tool = None;
                    }
                    "message_delta" => {
                        if let Some(u) = v.get("usage") {
                            usage_out = u.get("output_tokens").and_then(|x| x.as_u64()).unwrap_or(usage_out);
                        }
                        if let Some(reason) = v.pointer("/delta/stop_reason").and_then(|r| r.as_str()) {
                            let _ = tx.send(Ok(StreamEvent::Finish { reason: reason.into() })).await;
                        }
                    }
                    "message_start" => {
                        if let Some(u) = v.pointer("/message/usage/input_tokens").and_then(|x| x.as_u64()) {
                            usage_in = u;
                        }
                    }
                    "message_stop" => {
                        let _ = tx.send(Ok(StreamEvent::Usage { input_tokens: usage_in, output_tokens: usage_out })).await;
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    }
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.into()
    } else {
        s.chars().take(max).collect::<String>() + "…"
    }
}
