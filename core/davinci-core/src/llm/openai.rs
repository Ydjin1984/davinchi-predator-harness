use super::*;
use crate::model::ProviderConfig;
use futures_util::StreamExt;
use serde_json::{json, Value};
use tokio::sync::mpsc::Sender;
use tokio::time::Duration;

pub struct OpenAiProvider {
    cfg: ProviderConfig,
    key: Option<String>,
    http: reqwest::Client,
}

impl OpenAiProvider {
    pub fn new(cfg: ProviderConfig, key: Option<String>, http: reqwest::Client) -> Self {
        Self { cfg, key, http }
    }

    fn url(&self, path: &str) -> String {
        let base = self.cfg.base_url.trim_end_matches('/');
        format!("{base}/{path}")
    }

    fn request(&self, body: &Value) -> reqwest::RequestBuilder {
        let mut b = self.http.post(self.url("chat/completions")).json(body);
        if let Some(key) = &self.key {
            if !key.is_empty() {
                b = b.bearer_auth(key);
            }
        }
        b
    }
}

#[async_trait]
impl LlmProvider for OpenAiProvider {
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
        let mut body = json!({
            "model": if req.model.is_empty() { &self.cfg.model } else { &req.model },
            "messages": messages_to_openai(&req.messages),
            "stream": req.stream && self.cfg.stream,
            "temperature": req.temperature,
            "top_p": req.top_p,
            "max_tokens": req.max_tokens,
        });
        if !req.tools.is_empty() && self.cfg.tool_calling {
            body["tools"] = tool_specs_to_openai(&req.tools);
            body["tool_choice"] = json!("auto");
        }
        if body["stream"] == json!(true) {
            body["stream_options"] = json!({"include_usage": true});
        }
        if let Some(fmt) = req.response_format {
            body["response_format"] = fmt;
        }
        if let Some(effort) = req.reasoning_effort.or_else(|| self.cfg.reasoning_effort.clone()) {
            body["reasoning_effort"] = json!(effort);
        }

        let mut attempts = 0u32;
        loop {
            attempts += 1;
            let resp = self.request(&body).timeout(Duration::from_secs(self.cfg.timeout_secs)).send().await;
            match resp {
                Ok(r) if r.status().is_success() => {
                    return self.consume(r, req.stream && self.cfg.stream, tx).await;
                }
                Ok(r) => {
                    let status = r.status();
                    let text = r.text().await.unwrap_or_default();
                    let retryable = status.as_u16() == 429 || status.is_server_error();
                    if retryable && attempts <= self.cfg.max_retries {
                        let wait = self.cfg.retry_base_ms * (1u64 << (attempts - 1));
                        tracing::warn!(status = %status, attempt = attempts, "provider retry in {wait}ms");
                        tokio::time::sleep(Duration::from_millis(wait)).await;
                        continue;
                    }
                    let msg = format!("provider HTTP {status}: {}", truncate(&text, 800));
                    let _ = tx.send(Err(HarnessError::Provider(msg.clone()))).await;
                    return Err(HarnessError::Provider(msg));
                }
                Err(e) => {
                    if attempts <= self.cfg.max_retries {
                        let wait = self.cfg.retry_base_ms * (1u64 << (attempts - 1));
                        tracing::warn!(error = %e, attempt = attempts, "provider connect retry in {wait}ms");
                        tokio::time::sleep(Duration::from_millis(wait)).await;
                        continue;
                    }
                    let msg = format!("provider connection failed: {e}");
                    let _ = tx.send(Err(HarnessError::Network(msg.clone()))).await;
                    return Err(HarnessError::Network(msg));
                }
            }
        }
    }

    async fn list_models(&self) -> Result<Vec<ModelInfo>> {
        let mut b = self.http.get(self.url("models"));
        if let Some(key) = &self.key {
            if !key.is_empty() {
                b = b.bearer_auth(key);
            }
        }
        let resp = b.timeout(Duration::from_secs(20)).send().await?;
        if !resp.status().is_success() {
            return Err(HarnessError::Provider(format!("models endpoint returned {}", resp.status())));
        }
        let v: Value = resp.json().await?;
        let mut out = Vec::new();
        if let Some(arr) = v.get("data").and_then(|d| d.as_array()) {
            for item in arr {
                if let Some(id) = item.get("id").and_then(|i| i.as_str()) {
                    out.push(ModelInfo {
                        id: id.to_string(),
                        owned_by: item.get("owned_by").and_then(|o| o.as_str()).map(str::to_string),
                        context_window: item
                            .get("context_length")
                            .or_else(|| item.get("context_window"))
                            .and_then(|c| c.as_u64())
                            .map(|c| c as usize),
                    });
                }
            }
        }
        Ok(out)
    }

    async fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        let model = if self.cfg.model.contains("embed") {
            self.cfg.model.clone()
        } else {
            "text-embedding-3-small".to_string()
        };
        let body = json!({"model": model, "input": texts});
        let mut req = self.http.post(self.url("embeddings")).json(&body);
        if let Some(key) = &self.key {
            if !key.is_empty() {
                req = req.bearer_auth(key);
            }
        }
        let resp = req.timeout(Duration::from_secs(60)).send().await?;
        if !resp.status().is_success() {
            return Err(HarnessError::Provider(format!("embeddings HTTP {}", resp.status())));
        }
        let v: Value = resp.json().await?;
        let mut out = Vec::new();
        if let Some(arr) = v.get("data").and_then(|d| d.as_array()) {
            for item in arr {
                if let Some(emb) = item.get("embedding").and_then(|e| e.as_array()) {
                    out.push(emb.iter().filter_map(|x| x.as_f64()).map(|x| x as f32).collect());
                }
            }
        }
        if out.len() != texts.len() {
            return Err(HarnessError::Provider("embedding count mismatch".into()));
        }
        Ok(out)
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            streaming: true,
            tool_calling: self.cfg.tool_calling,
            structured_output: true,
            embeddings: true,
            models_listing: true,
            reasoning: self.cfg.reasoning_effort.is_some(),
            notes: vec!["OpenAI-compatible wire protocol".into()],
        }
    }
}

impl OpenAiProvider {
    async fn consume(
        &self,
        resp: reqwest::Response,
        stream: bool,
        tx: Sender<Result<StreamEvent>>,
    ) -> Result<()> {
        if !stream {
            let v: Value = resp.json().await?;
            let choice = v.get("choices").and_then(|c| c.get(0));
            let text = choice
                .and_then(|c| c.get("message"))
                .and_then(|m| m.get("content"))
                .and_then(|c| c.as_str())
                .unwrap_or_default()
                .to_string();
            if !text.is_empty() {
                let _ = tx.send(Ok(StreamEvent::Text(text))).await;
            }
            if let Some(calls) = choice
                .and_then(|c| c.get("message"))
                .and_then(|m| m.get("tool_calls"))
                .and_then(|t| t.as_array())
            {
                for (i, call) in calls.iter().enumerate() {
                    let id = call.get("id").and_then(|v| v.as_str()).unwrap_or_default().to_string();
                    let name = call
                        .get("function")
                        .and_then(|f| f.get("name"))
                        .and_then(|v| v.as_str())
                        .unwrap_or_default()
                        .to_string();
                    let args = call
                        .get("function")
                        .and_then(|f| f.get("arguments"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("{}");
                    let _ = tx.send(Ok(StreamEvent::ToolCallStart { index: i, id, name })).await;
                    let _ = tx.send(Ok(StreamEvent::ToolCallArguments { index: i, delta: args.to_string() })).await;
                }
            }
            if let Some(u) = v.get("usage") {
                let _ = tx
                    .send(Ok(StreamEvent::Usage {
                        input_tokens: u.get("prompt_tokens").and_then(|x| x.as_u64()).unwrap_or(0),
                        output_tokens: u.get("completion_tokens").and_then(|x| x.as_u64()).unwrap_or(0),
                    }))
                    .await;
            }
            if let Some(reason) = choice.and_then(|c| c.get("finish_reason")).and_then(|r| r.as_str()) {
                let _ = tx.send(Ok(StreamEvent::Finish { reason: reason.to_string() })).await;
            }
            return Ok(());
        }

        let mut bytes = resp.bytes_stream();
        // Buffer raw bytes: a chunk boundary can split a multi-byte UTF-8
        // character, and from_utf8_lossy would turn Cyrillic into U+FFFD.
        let mut buffer: Vec<u8> = Vec::new();
        let mut saw_done = false;
        while let Some(chunk) = bytes.next().await {
            let chunk = match chunk {
                Ok(c) => c,
                Err(e) => {
                    let msg = format!("stream read failed: {e}");
                    let _ = tx.send(Err(HarnessError::Network(msg.clone()))).await;
                    return Err(HarnessError::Network(msg));
                }
            };
            buffer.extend_from_slice(&chunk);
            while let Some(pos) = buffer.iter().position(|v| *v == b'\n') {
                let line = String::from_utf8_lossy(&buffer[..pos]).trim_end_matches('\r').to_string();
                buffer.drain(..=pos);
                if line.is_empty() {
                    continue;
                }
                let Some(data) = line.strip_prefix("data:") else { continue };
                let data = data.trim();
                if data == "[DONE]" {
                    saw_done = true;
                    continue;
                }
                let Ok(v) = serde_json::from_str::<Value>(data) else { continue };
                if let Some(err) = v.get("error") {
                    let msg = format!("provider stream error: {err}");
                    let _ = tx.send(Err(HarnessError::Provider(msg.clone()))).await;
                    return Err(HarnessError::Provider(msg));
                }
                if let Some(u) = v.get("usage").filter(|u| !u.is_null()) {
                    let input = u.get("prompt_tokens").and_then(|x| x.as_u64()).unwrap_or(0);
                    let output = u.get("completion_tokens").and_then(|x| x.as_u64()).unwrap_or(0);
                    if input > 0 || output > 0 {
                        let _ = tx.send(Ok(StreamEvent::Usage { input_tokens: input, output_tokens: output })).await;
                    }
                }
                let Some(choice) = v.get("choices").and_then(|c| c.get(0)) else { continue };
                if let Some(delta) = choice.get("delta") {
                    if let Some(reasoning) = delta.get("reasoning_content").and_then(|r| r.as_str()) {
                        if !reasoning.is_empty() {
                            let _ = tx.send(Ok(StreamEvent::Reasoning(reasoning.to_string()))).await;
                        }
                    }
                    if let Some(text) = delta.get("content").and_then(|c| c.as_str()) {
                        if !text.is_empty() {
                            let _ = tx.send(Ok(StreamEvent::Text(text.to_string()))).await;
                        }
                    }
                    if let Some(calls) = delta.get("tool_calls").and_then(|c| c.as_array()) {
                        for (fallback_idx, call) in calls.iter().enumerate() {
                            let index = call.get("index").and_then(|i| i.as_u64()).map(|i| i as usize).unwrap_or(fallback_idx);
                            let id = call.get("id").and_then(|i| i.as_str()).unwrap_or_default().to_string();
                            let name = call
                                .get("function")
                                .and_then(|f| f.get("name"))
                                .and_then(|n| n.as_str())
                                .unwrap_or_default()
                                .to_string();
                            if !id.is_empty() || !name.is_empty() {
                                let _ = tx.send(Ok(StreamEvent::ToolCallStart { index, id, name })).await;
                            }
                            if let Some(args) = call
                                .get("function")
                                .and_then(|f| f.get("arguments"))
                                .and_then(|a| a.as_str())
                            {
                                if !args.is_empty() {
                                    let _ = tx.send(Ok(StreamEvent::ToolCallArguments { index, delta: args.to_string() })).await;
                                }
                            }
                        }
                    }
                }
                if let Some(reason) = choice.get("finish_reason").and_then(|r| r.as_str()) {
                    let _ = tx.send(Ok(StreamEvent::Finish { reason: reason.to_string() })).await;
                }
            }
        }
        if buffer.iter().any(|b| !b.is_ascii_whitespace()) {
            let tail = String::from_utf8_lossy(&buffer);
            tracing::debug!(tail = %truncate(&tail, 200), "unparsed stream tail");
        }
        if !saw_done {
            tracing::debug!("stream ended without [DONE]");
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
