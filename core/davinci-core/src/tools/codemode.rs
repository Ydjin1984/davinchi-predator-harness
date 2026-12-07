//! Codemode: the model writes a small JavaScript program that calls other
//! tools and returns only its own output. A Node.js child process runs the
//! script in a plain function scope without fs/network/process access; every
//! tool call is proxied to this runtime over stdin/stdout, so permissions,
//! approval policy and output limits stay on the Rust side.

use crate::error::{HarnessError, Result};
use crate::model::{ToolDef, ToolPermission, ToolSource};
use crate::tools::{Tool, ToolContext, ToolOutput};
use async_trait::async_trait;
use serde_json::{json, Value};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

const MAX_OUTPUT_CHARS: usize = 20_000;

pub struct Codemode;

#[async_trait]
impl Tool for Codemode {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: "codemode".into(),
            description: "Выполнить JavaScript-скрипт, который вызывает инструменты (tools.<name>(args)) \
                          и возвращает только свой результат. Скрипт работает в изолированной функции без \
                          fs/сети; доступны только READ_ONLY инструменты, text(), console, store/load."
                .into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "script": {"type": "string", "description": "JavaScript: тело async-функции, доступен top-level await/return"},
                    "timeout_ms": {"type": "integer"}
                },
                "required": ["script"]
            }),
            output_schema: None,
            permission: ToolPermission::ReadOnly,
            source: ToolSource::Builtin,
            enabled: true,
        }
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        let script = args.get("script").and_then(|v| v.as_str()).unwrap_or("").trim();
        if script.is_empty() {
            return Err(HarnessError::InvalidInput("script is empty".into()));
        }
        let timeout_ms = args
            .get("timeout_ms")
            .and_then(|v| v.as_u64())
            .unwrap_or(60_000)
            .clamp(1_000, 600_000);

        let dir = std::env::temp_dir().join(format!("davinci-codemode-{}", crate::model::new_id()));
        std::fs::create_dir_all(&dir)?;
        let runtime_path = dir.join("runtime.mjs");
        let script_path = dir.join("script.mjs");
        std::fs::write(&runtime_path, RUNTIME)?;
        std::fs::write(&script_path, script)?;

        let result = run_node(ctx, &runtime_path, &script_path, timeout_ms).await;
        let _ = std::fs::remove_dir_all(&dir);
        result
    }
}

async fn run_node(
    ctx: &ToolContext,
    runtime: &std::path::Path,
    script: &std::path::Path,
    timeout_ms: u64,
) -> Result<ToolOutput> {
    let mut child = tokio::process::Command::new("node")
        .arg(runtime)
        .arg(script)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| {
            HarnessError::Tool(format!(
                "codemode requires Node.js on PATH (node --version): {e}"
            ))
        })?;

    let mut stdin = child.stdin.take().ok_or_else(|| HarnessError::Tool("no stdin".into()))?;
    let stdout = child.stdout.take().ok_or_else(|| HarnessError::Tool("no stdout".into()))?;
    let mut lines = BufReader::new(stdout).lines();
    let deadline = tokio::time::Instant::now() + Duration::from_millis(timeout_ms);

    loop {
        let next = tokio::select! {
            _ = tokio::time::sleep_until(deadline) => {
                if let Some(pid) = child.id() {
                    #[cfg(windows)]
                    {
                        let _ = std::process::Command::new("taskkill")
                            .args(["/PID", &pid.to_string(), "/T", "/F"])
                            .output();
                    }
                    #[cfg(not(windows))]
                    {
                        let _ = std::process::Command::new("kill")
                            .args(["-9", &pid.to_string()])
                            .output();
                    }
                }
                let _ = child.kill().await;
                return Err(HarnessError::Tool(format!("codemode timed out after {timeout_ms} ms")));
            }
            line = lines.next_line() => line?,
        };
        let Some(line) = next else { break };
        if line.trim().is_empty() {
            continue;
        }
        let message: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(_) => continue,
        };

        if let Some(name) = message.get("call").and_then(|v| v.as_str()) {
            let id = message.get("id").cloned().unwrap_or(Value::Null);
            let call_args = message.get("args").cloned().unwrap_or_else(|| json!({}));
            let (ok, content) = execute_tool(ctx, name, call_args).await;
            let reply = json!({"id": id, "ok": ok, "content": content}).to_string();
            stdin.write_all(reply.as_bytes()).await?;
            stdin.write_all(b"\n").await?;
            stdin.flush().await?;
            continue;
        }

        if message.get("done").and_then(|v| v.as_bool()).unwrap_or(false) {
            let _ = child.wait().await;
            let mut text = String::new();
            if let Some(items) = message.get("output").and_then(|v| v.as_array()) {
                for item in items {
                    if let Some(s) = item.as_str() {
                        text.push_str(s);
                        text.push('\n');
                    }
                }
            }
            if let Some(logs) = message.get("console").and_then(|v| v.as_array()) {
                if !logs.is_empty() {
                    text.push_str("\n<console>\n");
                    for item in logs {
                        if let Some(s) = item.as_str() {
                            text.push_str(s);
                            text.push('\n');
                        }
                    }
                    text.push_str("</console>\n");
                }
            }
            if let Some(error) = message.get("error").and_then(|v| v.as_str()) {
                return Ok(ToolOutput::err(format!("Script error:\n{error}\n\n{text}")));
            }
            if text.chars().count() > MAX_OUTPUT_CHARS {
                text = text.chars().take(MAX_OUTPUT_CHARS).collect::<String>() + "\n[…обрезано]";
            }
            if text.trim().is_empty() {
                text = "Script completed (no output).".into();
            }
            return Ok(ToolOutput::ok(text));
        }
    }

    let status = child.wait().await?;
    let stderr = String::from_utf8_lossy(&[]).to_string();
    let _ = stderr;
    Err(HarnessError::Tool(format!(
        "codemode produced no result (node exited with {:?})",
        status.code()
    )))
}

async fn execute_tool(ctx: &ToolContext, name: &str, args: Value) -> (bool, String) {
    if name == "codemode" {
        return (false, "codemode cannot call itself".into());
    }
    let Some(registry) = &ctx.registry else {
        return (false, "tool registry is unavailable".into());
    };
    let Some(tool) = registry.get(name) else {
        return (false, format!("unknown tool {name}"));
    };
    if tool.def().permission != ToolPermission::ReadOnly {
        return (
            false,
            format!("{name} changes state; codemode runs READ_ONLY tools only"),
        );
    }
    match tool.execute(ctx, args).await {
        Ok(out) => (!out.is_error, out.content),
        Err(e) => (false, e.to_string()),
    }
}

const RUNTIME: &str = include_str!("codemode-runtime.mjs");

#[cfg(test)]
mod tests {
    use super::*;

    fn node_available() -> bool {
        std::process::Command::new("node")
            .arg("--version")
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    }

    #[test]
    fn runtime_bundle_is_embedded() {
        assert!(RUNTIME.contains("readSync"));
        assert!(RUNTIME.contains("tools"));
    }

    #[tokio::test]
    async fn calls_a_read_only_tool_through_the_bridge() {
        if !node_available() {
            return;
        }
        let store = crate::store::Store::open_in_memory().unwrap();
        let cfg = crate::config::AppConfig::default();
        let ctx = ToolContext {
            workspace: std::env::temp_dir(),
            config: cfg.clone(),
            task_id: None,
            agent_id: None,
            session_id: None,
            store: store.clone(),
            events: crate::events::EventBus::default(),
            permissions: crate::permissions::PermissionManager::new(cfg.permissions.clone()),
            memory: std::sync::Arc::new(crate::memory::MemoryManager::new(store)),
            skills: std::sync::Arc::new(crate::skills::SkillRegistry::new()),
            registry: Some(crate::tools::ToolRegistry::with_builtins()),
        };
        let out = Codemode
            .execute(
                &ctx,
                json!({"script": "const raw = await tools.skill_list({}); const data = JSON.parse(raw); text('count=' + data.count);"}),
            )
            .await
            .unwrap();
        assert!(out.content.contains("count="), "{}", out.content);
    }

    #[tokio::test]
    async fn runs_a_script_without_tools() {
        if !node_available() {
            return;
        }
        let store = crate::store::Store::open_in_memory().unwrap();
        let cfg = crate::config::AppConfig::default();
        let ctx = ToolContext {
            workspace: std::env::temp_dir(),
            config: cfg.clone(),
            task_id: None,
            agent_id: None,
            session_id: None,
            store: store.clone(),
            events: crate::events::EventBus::default(),
            permissions: crate::permissions::PermissionManager::new(cfg.permissions.clone()),
            memory: std::sync::Arc::new(crate::memory::MemoryManager::new(store)),
            skills: std::sync::Arc::new(crate::skills::SkillRegistry::new()),
            registry: None,
        };
        let out = Codemode
            .execute(&ctx, json!({"script": "const a = 2; const b = 3; text(String(a + b));"}))
            .await
            .unwrap();
        assert!(out.content.contains('5'), "{}", out.content);
    }
}
