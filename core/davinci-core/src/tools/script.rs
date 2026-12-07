//! Script tools: user-defined instruments loaded from .davinci/tools.
//!
//! A directory with tool.json becomes one more tool for the agent:
//!
//!   .davinci/tools/my-tool/tool.json
//!   {
//!     "name": "my_tool",
//!     "description": "What it does and when to use it.",
//!     "command": ["powershell", "-NoProfile", "-File", "run.ps1"],
//!     "permission": "approval_required",
//!     "timeout_secs": 60
//!   }
//!
//! Arguments arrive as JSON on stdin, stdout is the result. Commands run as an
//! argument vector (no shell), inside the tool directory, with a timeout and an
//! output cap. Everything is opt-in by placing a file on disk.

use crate::error::{HarnessError, Result};
use crate::model::{ToolDef, ToolPermission, ToolSource};
use crate::tools::{Tool, ToolContext, ToolOutput};
use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

const MAX_DEPTH: usize = 2;

#[derive(Debug, Clone, Deserialize)]
pub struct ScriptToolSpec {
    pub name: String,
    pub description: String,
    #[serde(default)]
    pub input_schema: Option<Value>,
    /// argv, never a shell string: quoting mistakes must not become code.
    pub command: Vec<String>,
    /// read_only | workspace_write | approval_required (default).
    #[serde(default)]
    pub permission: Option<String>,
    #[serde(default)]
    pub timeout_secs: Option<u64>,
    #[serde(default)]
    pub max_output_bytes: Option<usize>,
}

pub struct ScriptTool {
    spec: ScriptToolSpec,
    dir: PathBuf,
}

impl ScriptTool {
    fn permission(&self) -> ToolPermission {
        match self.spec.permission.as_deref().unwrap_or("approval_required") {
            "read_only" => ToolPermission::ReadOnly,
            "workspace_write" => ToolPermission::WorkspaceWrite,
            _ => ToolPermission::ApprovalRequired,
        }
    }
}

#[async_trait]
impl Tool for ScriptTool {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: self.spec.name.clone(),
            description: format!("{} (скриптовый инструмент проекта)", self.spec.description),
            input_schema: self
                .spec
                .input_schema
                .clone()
                .unwrap_or_else(|| json!({"type":"object","properties":{}})),
            output_schema: None,
            permission: self.permission(),
            source: ToolSource::Plugin,
            enabled: true,
        }
    }

    async fn execute(&self, _ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        let Some(program) = self.spec.command.first() else {
            return Err(HarnessError::Tool("script tool has an empty command".into()));
        };
        let mut cmd = tokio::process::Command::new(program);
        cmd.args(&self.spec.command[1..]);
        cmd.current_dir(&self.dir);
        cmd.stdin(std::process::Stdio::piped());
        cmd.stdout(std::process::Stdio::piped());
        cmd.stderr(std::process::Stdio::piped());
        let mut child = cmd
            .spawn()
            .map_err(|e| HarnessError::Tool(format!("cannot start {program}: {e}")))?;

        // Arguments go through stdin so no quoting layer touches them.
        if let Some(mut stdin) = child.stdin.take() {
            let payload = serde_json::to_vec(&args).unwrap_or_else(|_| b"{}".to_vec());
            tokio::spawn(async move {
                use tokio::io::AsyncWriteExt;
                let _ = stdin.write_all(&payload).await;
                let _ = stdin.shutdown().await;
            });
        }

        let timeout = Duration::from_secs(self.spec.timeout_secs.unwrap_or(60).clamp(1, 600));
        let pid = child.id();
        let output = match tokio::time::timeout(timeout, child.wait_with_output()).await {
            Ok(result) => result?,
            Err(_) => {
                if let Some(pid) = pid {
                    kill_pid(pid);
                }
                return Err(HarnessError::Tool(format!(
                    "script tool timed out after {} s",
                    timeout.as_secs()
                )));
            }
        };

        let mut text = String::from_utf8_lossy(&output.stdout).to_string();
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            if !stderr.trim().is_empty() {
                text.push_str("\n[stderr]\n");
                text.push_str(stderr.trim());
            }
        }
        let max = self.spec.max_output_bytes.unwrap_or(200_000);
        if text.chars().count() > max {
            text = text.chars().take(max).collect::<String>() + "\n[…обрезано]";
        }
        if output.status.success() {
            Ok(ToolOutput::ok(text))
        } else {
            Ok(ToolOutput::err(format!("exit {}\n{}", output.status.code().unwrap_or(-1), text)))
        }
    }
}

/// Loads every tool.json from the workspace and the user directory.
pub fn load(workspace: &Path) -> Vec<Arc<dyn Tool>> {
    let mut roots = vec![workspace.join(".davinci").join("tools")];
    if let Some(home) = directories::UserDirs::new() {
        roots.push(home.home_dir().join(".davinci").join("tools"));
    }
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for root in roots {
        scan(&root, &mut out, &mut seen, 0);
    }
    out
}

fn scan(dir: &Path, out: &mut Vec<Arc<dyn Tool>>, seen: &mut HashSet<String>, depth: usize) {
    if depth > MAX_DEPTH || out.len() >= 64 {
        return;
    }
    let spec_path = dir.join("tool.json");
    if spec_path.is_file() {
        if let Some(tool) = parse(&spec_path, dir) {
            if seen.insert(tool.def().name.clone()) {
                out.push(tool);
            }
        }
    }
    let Ok(read) = std::fs::read_dir(dir) else { return };
    let mut children: Vec<PathBuf> = read.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    children.sort();
    for child in children {
        scan(&child, out, seen, depth + 1);
    }
}

fn parse(spec_path: &Path, dir: &Path) -> Option<Arc<dyn Tool>> {
    let raw = std::fs::read_to_string(spec_path).ok()?;
    let spec: ScriptToolSpec = serde_json::from_str(&raw).ok()?;
    if !valid_name(&spec.name) || spec.command.is_empty() || spec.description.trim().is_empty() {
        return None;
    }
    Some(Arc::new(ScriptTool { spec, dir: dir.to_path_buf() }))
}

fn kill_pid(pid: u32) {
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

fn valid_name(name: &str) -> bool {
    let mut chars = name.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("davinci-script-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn loads_a_valid_spec_and_ignores_bad_names() {
        let root = temp_dir("load");
        let tool = root.join(".davinci").join("tools").join("hello");
        std::fs::create_dir_all(&tool).unwrap();
        let mut f = std::fs::File::create(tool.join("tool.json")).unwrap();
        f.write_all(br#"{"name":"hello_tool","description":"test","command":["cmd","/c","echo","ok"]}"#).unwrap();

        let bad = root.join(".davinci").join("tools").join("bad");
        std::fs::create_dir_all(&bad).unwrap();
        let mut f = std::fs::File::create(bad.join("tool.json")).unwrap();
        f.write_all(br#"{"name":"Bad Name","description":"x","command":["cmd"]}"#).unwrap();

        let tools = load(&root);
        let names: Vec<String> = tools.iter().map(|t| t.def().name).collect();
        assert_eq!(names, vec!["hello_tool".to_string()]);
    }

    #[test]
    fn default_permission_requires_approval() {
        let spec = ScriptToolSpec {
            name: "x".into(),
            description: "d".into(),
            input_schema: None,
            command: vec!["cmd".into()],
            permission: None,
            timeout_secs: None,
            max_output_bytes: None,
        };
        let tool = ScriptTool { spec, dir: PathBuf::new() };
        assert_eq!(tool.permission(), ToolPermission::ApprovalRequired);
    }
}
