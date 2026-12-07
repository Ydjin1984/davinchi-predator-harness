use super::McpTransport;
use crate::error::{HarnessError, Result};
use async_trait::async_trait;
use parking_lot::Mutex;
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::oneshot;
use tokio::sync::Mutex as AsyncMutex;
use tokio::task::JoinHandle;
use tokio::time::Duration;

const STDERR_TAIL: usize = 12;

pub struct StdioTransport {
    stdin: AsyncMutex<Option<ChildStdin>>,
    child: Mutex<Option<Child>>,
    pending: Arc<Mutex<HashMap<String, oneshot::Sender<Value>>>>,
    next_id: AtomicU64,
    reader: Mutex<Option<JoinHandle<()>>>,
    stderr_tail: Arc<Mutex<VecDeque<String>>>,
    pid: Mutex<Option<u32>>,
}

impl StdioTransport {
    pub async fn spawn(command: &str, args: &[String], env: &HashMap<String, String>) -> Result<Self> {
        let resolved = resolve_program(command).ok_or_else(|| {
            HarnessError::Mcp(format!(
                "cannot start MCP server {command}: executable not found. \
                 Give an absolute path, or install the runtime it needs (npx and npm come with Node.js). \
                 PATH is searched with PATHEXT, so .cmd and .bat shims work."
            ))
        })?;

        // A .cmd/.bat shim (npx.cmd, npm.cmd, ...) can only be run by
        // CreateProcess through cmd.exe; a bare Command::new("npx") fails with
        // "program not found" even though the shim is on PATH.
        let mut cmd = if resolved.via_cmd {
            let mut c = Command::new("cmd.exe");
            c.arg("/C").arg(&resolved.path);
            c
        } else {
            Command::new(&resolved.path)
        };
        cmd.args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if !env.is_empty() {
            cmd.envs(env);
        }
        #[cfg(windows)]
        {
            cmd.creation_flags(0x08000000);
        }
        let mut child = cmd.spawn().map_err(|e| {
            HarnessError::Mcp(format!("cannot start MCP server {command} ({}): {e}", resolved.path.display()))
        })?;
        let pid = child.id();
        let stdin = child.stdin.take();
        let stdout = child.stdout.take().ok_or_else(|| HarnessError::Mcp("MCP stdout missing".into()))?;
        let stderr = child.stderr.take();
        let pending: Arc<Mutex<HashMap<String, oneshot::Sender<Value>>>> = Arc::new(Mutex::new(HashMap::new()));
        let stderr_tail: Arc<Mutex<VecDeque<String>>> = Arc::new(Mutex::new(VecDeque::new()));

        if let Some(stderr) = stderr {
            let tail = stderr_tail.clone();
            tokio::spawn(async move {
                let mut lines = BufReader::new(stderr).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    let line = line.trim().to_string();
                    if line.is_empty() {
                        continue;
                    }
                    tracing::debug!(target: "mcp", "{}", truncate(&line, 400));
                    let mut t = tail.lock();
                    t.push_back(truncate(&line, 400));
                    while t.len() > STDERR_TAIL {
                        t.pop_front();
                    }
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
                if let Some(key) = id_key(&value) {
                    if let Some(tx) = pending_reader.lock().remove(&key) {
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
            stderr_tail,
            pid: Mutex::new(pid),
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

    fn stderr_hint(&self) -> String {
        let tail = self.stderr_tail.lock();
        if tail.is_empty() {
            return String::new();
        }
        format!(" | stderr: {}", tail.iter().cloned().collect::<Vec<_>>().join(" / "))
    }
}

#[async_trait]
impl McpTransport for StdioTransport {
    async fn request(&self, method: &str, params: Value) -> Result<Value> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let key = format!("n:{id}");
        let (tx, rx) = oneshot::channel();
        self.pending.lock().insert(key.clone(), tx);
        let msg = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        if let Err(e) = self.send_json(&msg).await {
            self.pending.lock().remove(&key);
            return Err(e);
        }
        match tokio::time::timeout(Duration::from_secs(120), rx).await {
            Ok(Ok(value)) => {
                if let Some(err) = value.get("error") {
                    return Err(HarnessError::Mcp(format!("{method}: {err}{}", self.stderr_hint())));
                }
                Ok(value.get("result").cloned().unwrap_or(Value::Null))
            }
            Ok(Err(_)) => Err(HarnessError::Mcp(format!(
                "{method}: response channel closed (server exited){}",
                self.stderr_hint()
            ))),
            Err(_) => {
                self.pending.lock().remove(&key);
                Err(HarnessError::Mcp(format!("{method}: timeout after 120s{}", self.stderr_hint())))
            }
        }
    }

    async fn notify(&self, method: &str, params: Value) -> Result<()> {
        self.send_json(&json!({"jsonrpc": "2.0", "method": method, "params": params})).await
    }

    async fn close(&self) {
        let child = { self.child.lock().take() };
        if let Some(mut child) = child {
            // cmd.exe only wraps the real server; kill the whole tree so the
            // node or python process behind the shim does not survive restart.
            #[cfg(windows)]
            {
                let pid = *self.pid.lock();
                if let Some(pid) = pid {
                    let _ = Command::new("taskkill")
                        .args(["/PID", &pid.to_string(), "/T", "/F"])
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .status()
                        .await;
                }
            }
            let _ = child.kill().await;
        }
        *self.stdin.lock().await = None;
        if let Some(task) = self.reader.lock().take() {
            task.abort();
        }
    }
}

/// JSON-RPC allows a string or a number id; servers use both.
fn id_key(value: &Value) -> Option<String> {
    match value.get("id") {
        Some(Value::Number(n)) => Some(format!("n:{n}")),
        Some(Value::String(s)) => Some(format!("s:{s}")),
        _ => None,
    }
}

struct Resolved {
    path: PathBuf,
    via_cmd: bool,
}

/// Find the executable the user means by a command name.
///
/// On Windows a package manager is normally a .cmd shim (npx.cmd), and
/// CreateProcess does not search PATHEXT, so the shim has to be located here
/// and handed to cmd.exe.
fn resolve_program(command: &str) -> Option<Resolved> {
    let cmd = command.trim();
    if cmd.is_empty() {
        return None;
    }
    if cmd.contains('\\') || cmd.contains('/') {
        let p = PathBuf::from(cmd);
        if p.is_file() {
            return Some(as_resolved(p));
        }
        if let Some(found) = with_extensions(&p) {
            return Some(as_resolved(found));
        }
        return None;
    }
    let path = std::env::var_os("PATH")?;
    let exts = executable_extensions();
    for dir in std::env::split_paths(&path) {
        let base = dir.join(cmd);
        if base.is_file() {
            return Some(as_resolved(base));
        }
        for ext in &exts {
            let candidate = PathBuf::from(format!("{}.{}", base.display(), ext));
            if candidate.is_file() {
                return Some(as_resolved(candidate));
            }
        }
    }
    None
}

fn as_resolved(path: PathBuf) -> Resolved {
    let via_cmd = matches!(
        path.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).as_deref(),
        Some("cmd") | Some("bat")
    );
    Resolved { path, via_cmd }
}

fn with_extensions(path: &PathBuf) -> Option<PathBuf> {
    for ext in executable_extensions() {
        let candidate = PathBuf::from(format!("{}.{}", path.display(), ext));
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn executable_extensions() -> Vec<String> {
    #[cfg(windows)]
    {
        let raw = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into());
        let mut v: Vec<String> = raw
            .split(';')
            .filter_map(|e| {
                let e = e.trim().trim_start_matches('.').to_ascii_lowercase();
                if e.is_empty() { None } else { Some(e) }
            })
            .collect();
        for fallback in ["exe", "cmd", "bat", "com"] {
            if !v.iter().any(|e| e == fallback) {
                v.push(fallback.into());
            }
        }
        v
    }
    #[cfg(not(windows))]
    {
        vec![String::new()]
    }
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max { s.into() } else { s.chars().take(max).collect::<String>() + "…" }
}
