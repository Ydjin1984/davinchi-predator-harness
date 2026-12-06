use super::McpTransport;
use crate::error::{HarnessError, Result};
use async_trait::async_trait;
use futures_util::StreamExt;
use parking_lot::RwLock;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use tokio::sync::oneshot;
use tokio::time::Duration;

pub struct StreamableHttpTransport {
    client: reqwest::Client,
    url: String,
    headers: HashMap<String, String>,
    session: RwLock<Option<String>>,
    next_id: AtomicU64,
}

impl StreamableHttpTransport {
    pub async fn new(client: reqwest::Client, url: String, headers: HashMap<String, String>) -> Result<Self> {
        Ok(Self { client, url, headers, session: RwLock::new(None), next_id: AtomicU64::new(1) })
    }

    fn apply_headers(&self, mut rb: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        for (k, v) in &self.headers {
            rb = rb.header(k, v);
        }
        if let Some(session) = self.session.read().clone() {
            rb = rb.header("Mcp-Session-Id", session);
        }
        rb
    }

    async fn post(&self, body: &Value) -> Result<reqwest::Response> {
        let rb = self
            .client
            .post(&self.url)
            .header("content-type", "application/json")
            .header("accept", "application/json, text/event-stream")
            .json(body);
        let resp = self.apply_headers(rb).send().await?;
        if let Some(session) = resp.headers().get("mcp-session-id").and_then(|v| v.to_str().ok()) {
            *self.session.write() = Some(session.to_string());
        }
        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            return Err(HarnessError::Mcp(format!("HTTP {status}: {}", truncate(&text, 500))));
        }
        Ok(resp)
    }
}

#[async_trait]
impl McpTransport for StreamableHttpTransport {
    async fn request(&self, method: &str, params: Value) -> Result<Value> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let body = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        let resp = self.post(&body).await?;
        let content_type = resp.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
        let value = if content_type.contains("text/event-stream") {
            let text = resp.text().await?;
            parse_sse_results(&text, id)
                .ok_or_else(|| HarnessError::Mcp(format!("{method}: no JSON-RPC response in SSE stream")))?
        } else {
            resp.json::<Value>().await?
        };
        if let Some(err) = value.get("error") {
            return Err(HarnessError::Mcp(format!("{method}: {err}")));
        }
        Ok(value.get("result").cloned().unwrap_or(Value::Null))
    }

    async fn notify(&self, method: &str, params: Value) -> Result<()> {
        let body = json!({"jsonrpc": "2.0", "method": method, "params": params});
        let _ = self.post(&body).await?;
        Ok(())
    }

    async fn close(&self) {}
}

// Legacy HTTP+SSE transport: GET /sse yields an endpoint event, requests are
// POSTed to that endpoint and responses arrive on the open SSE stream.
pub struct SseTransport {
    client: reqwest::Client,
    post_url: Arc<RwLock<Option<String>>>,
    pending: Arc<RwLock<HashMap<u64, oneshot::Sender<Value>>>>,
    next_id: AtomicU64,
    reader: tokio::task::JoinHandle<()>,
}

impl SseTransport {
    pub async fn connect(
        client: reqwest::Client,
        url: String,
        headers: HashMap<String, String>,
    ) -> Result<Self> {
        let pending: Arc<RwLock<HashMap<u64, oneshot::Sender<Value>>>> = Arc::new(RwLock::new(HashMap::new()));
        let post_url: Arc<RwLock<Option<String>>> = Arc::new(RwLock::new(None));
        let pending_bg = pending.clone();
        let post_bg = post_url.clone();
        let origin = url.split("/sse").next().unwrap_or(&url).trim_end_matches('/').to_string();
        let mut rb = client.get(&url).header("accept", "text/event-stream");
        for (k, v) in &headers {
            rb = rb.header(k, v);
        }
        let resp = rb.send().await?;
        if !resp.status().is_success() {
            return Err(HarnessError::Mcp(format!("SSE connect HTTP {}", resp.status())));
        }
        let reader = tokio::spawn(async move {
            let mut bytes = resp.bytes_stream();
            let mut buffer = String::new();
            while let Some(chunk) = bytes.next().await {
                let Ok(chunk) = chunk else { break };
                buffer.push_str(&String::from_utf8_lossy(&chunk));
                while let Some(pos) = buffer.find("\n\n") {
                    let raw = buffer[..pos].replace("\r\n", "\n");
                    buffer.drain(..pos + 2);
                    let event = parse_sse_event(&raw);
                    match event.0.as_str() {
                        "endpoint" => {
                            let data = event.1.trim();
                            let full = if data.starts_with("http") {
                                data.to_string()
                            } else {
                                format!("{origin}{}", if data.starts_with('/') { data.to_string() } else { format!("/{data}") })
                            };
                            *post_bg.write() = Some(full);
                        }
                        "message" | "" => {
                            if let Ok(v) = serde_json::from_str::<Value>(&event.1) {
                                if let Some(id) = v.get("id").and_then(|i| i.as_u64()) {
                                    if let Some(tx) = pending_bg.write().remove(&id) {
                                        let _ = tx.send(v);
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            for (_, tx) in pending_bg.write().drain() {
                let _ = tx.send(json!({"error": {"code": -32000, "message": "SSE stream closed"}}));
            }
        });

        let transport = Self { client, post_url, pending, next_id: AtomicU64::new(1), reader };
        for _ in 0..100 {
            if transport.post_url.read().is_some() {
                return Ok(transport);
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        Err(HarnessError::Mcp("SSE endpoint event was not received".into()))
    }
}

#[async_trait]
impl McpTransport for SseTransport {
    async fn request(&self, method: &str, params: Value) -> Result<Value> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let post_url = self.post_url.read().clone()
            .ok_or_else(|| HarnessError::Mcp("SSE endpoint is not ready".into()))?;
        let (tx, rx) = oneshot::channel();
        self.pending.write().insert(id, tx);
        let body = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        let resp = self.client.post(post_url).json(&body).send().await?;
        if !resp.status().is_success() {
            self.pending.write().remove(&id);
            return Err(HarnessError::Mcp(format!("SSE POST HTTP {}", resp.status())));
        }
        match tokio::time::timeout(Duration::from_secs(120), rx).await {
            Ok(Ok(v)) => {
                if let Some(err) = v.get("error") {
                    return Err(HarnessError::Mcp(format!("{method}: {err}")));
                }
                Ok(v.get("result").cloned().unwrap_or(Value::Null))
            }
            Ok(Err(_)) => Err(HarnessError::Mcp(format!("{method}: channel closed"))),
            Err(_) => {
                self.pending.write().remove(&id);
                Err(HarnessError::Mcp(format!("{method}: timeout")))
            }
        }
    }

    async fn notify(&self, method: &str, params: Value) -> Result<()> {
        let post_url = self.post_url.read().clone()
            .ok_or_else(|| HarnessError::Mcp("SSE endpoint is not ready".into()))?;
        let body = json!({"jsonrpc": "2.0", "method": method, "params": params});
        let _ = self.client.post(post_url).json(&body).send().await?;
        Ok(())
    }

    async fn close(&self) {
        self.reader.abort();
    }
}

fn parse_sse_event(raw: &str) -> (String, String) {
    let mut event = String::new();
    let mut data = Vec::new();
    for line in raw.lines() {
        if let Some(e) = line.strip_prefix("event:") {
            event = e.trim().to_string();
        } else if let Some(d) = line.strip_prefix("data:") {
            data.push(d.trim_start().to_string());
        }
    }
    (event, data.join("\n"))
}

fn parse_sse_results(text: &str, id: u64) -> Option<Value> {
    for block in text.split("\n\n") {
        let (_, data) = parse_sse_event(block);
        if data.trim().is_empty() {
            continue;
        }
        if let Ok(v) = serde_json::from_str::<Value>(&data) {
            if v.get("id").and_then(|i| i.as_u64()) == Some(id) {
                return Some(v);
            }
        }
    }
    None
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max { s.into() } else { s.chars().take(max).collect::<String>() + "…" }
}
