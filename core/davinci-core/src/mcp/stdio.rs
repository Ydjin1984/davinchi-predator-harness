use super::McpTransport;
use crate::error::{HarnessError, Result};
use async_trait::async_trait;
use parking_lot::Mutex;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::Mutex as AsyncMutex;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::Duration;

pub struct StdioTransport {
    stdin: AsyncMutex<Option<ChildStdin>>,
    child: Mutex<Option<Child>>,
    pending: Arc<Mutex<HashMap<u64, oneshot::Sender<Value>>>>,
    next_id: AtomicU64,
    reader: Mutex<Option<JoinHandle<()>>>,
}

impl StdioTransport {
    pub async fn spawn(command: &str, args: &[String]) -> Result<Self> {
        let mut cmd = Command::new(command);
        cmd.args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            cmd.creation_flags(0x08000000);
        }
        let mut child = cmd
            .spawn()
            .map_err(|e| HarnessError::Mcp(format!("cannot start MCP server {command}: {e}")))?;
        let stdin = child.stdin.take();
        let stdout = child.stdout.take().ok_or_else(|| HarnessError::Mcp("MCP stdout missing".into()))?;
        let stderr = child.stderr.take();
        let pending: Arc<Mutex<HashMap<u64, oneshot::Sender<Value>>>> = Arc::new(Mutex::new(HashMap::new()));

        if let Some(stderr) = stderr {
            tokio::spawn(async move {
                let mut lines = BufReader::new(stderr).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    tracing::debug!(target: "mcp", "{}", line);
                }
            });
        }

        let pending_reader = pending.clone();
        let reader = tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let Ok(value) = serde_json::from_str::<Value>(trimmed) else {
                    tracing::debug!(target: "mcp", "non-JSON stdout: {}", truncate(trimmed, 300));
                    continue;
                };
                if let Some(id) = value.get("id").and_then(|i| i.as_u64()) {
                    if let Some(tx) = pending_reader.lock().remove(&id) {
                        let _ = tx.send(value);
                        continue;
                    }
                }
                if value.get("method").is_some() {
                    tracing::debug!(target: "mcp", "server notification: {}", truncate(trimmed, 300));
                }
            }
            let mut map = pending_reader.lock();
            for (_, tx) in map.drain() {
                let _ = tx.send(json!({"error": {"code": -32000, "message": "MCP server closed stdout"}}));
            }
        });

        Ok(Self {
            stdin: AsyncMutex::new(stdin),
            child: Mutex::new(Some(child)),
            pending,
            next_id: AtomicU64::new(1),
            reader: Mutex::new(Some(reader)),
        })
    }

    async fn send_json(&self, value: &Value) -> Result<()> {
        let line = serde_json::to_string(value)? + "\n";
        let mut guard = self.stdin.lock().await;
        let stdin = guard.as_mut().ok_or_else(|| HarnessError::Mcp("MCP stdin is closed".into()))?;
        stdin.write_all(line.as_bytes()).await?;
        stdin.flush().await?;
        Ok(())
    }
}

#[async_trait]
impl McpTransport for StdioTransport {
    async fn request(&self, method: &str, params: Value) -> Result<Value> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().insert(id, tx);
        let msg = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        if let Err(e) = self.send_json(&msg).await {
            self.pending.lock().remove(&id);
            return Err(e);
        }
        match tokio::time::timeout(Duration::from_secs(120), rx).await {
            Ok(Ok(value)) => {
                if let Some(err) = value.get("error") {
                    return Err(HarnessError::Mcp(format!("{method}: {err}")));
                }
                Ok(value.get("result").cloned().unwrap_or(Value::Null))
            }
            Ok(Err(_)) => Err(HarnessError::Mcp(format!("{method}: response channel closed"))),
            Err(_) => {
                self.pending.lock().remove(&id);
                Err(HarnessError::Mcp(format!("{method}: timeout")))
            }
        }
    }

    async fn notify(&self, method: &str, params: Value) -> Result<()> {
        self.send_json(&json!({"jsonrpc": "2.0", "method": method, "params": params})).await
    }

    async fn close(&self) {
        let child = self.child.lock().take();
        if let Some(mut child) = child {
            let _ = child.kill().await;
        }
        *self.stdin.lock().await = None;
        if let Some(task) = self.reader.lock().take() {
            task.abort();
        }
    }
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max { s.into() } else { s.chars().take(max).collect::<String>() + "…" }
}
