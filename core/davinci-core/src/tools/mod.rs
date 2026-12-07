pub mod builtins;
pub mod codemode;
pub mod script;
pub mod selfext;

use crate::config::AppConfig;
use crate::error::{HarnessError, Result};
use crate::events::EventBus;
use crate::memory::MemoryManager;
use crate::model::{AgentProfile, ToolDef, ToolPermission};
use crate::permissions::PermissionManager;
use crate::store::Store;
use async_trait::async_trait;
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Clone)]
pub struct ToolContext {
    pub workspace: PathBuf,
    pub config: AppConfig,
    pub task_id: Option<String>,
    pub agent_id: Option<String>,
    pub session_id: Option<String>,
    pub store: Store,
    pub events: EventBus,
    pub permissions: PermissionManager,
    pub memory: Arc<MemoryManager>,
    pub skills: Arc<crate::skills::SkillRegistry>,
    /// Registry for tools that invoke other tools (batch_tools).
    pub registry: Option<ToolRegistry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolOutput {
    pub content: String,
    #[serde(default)]
    pub is_error: bool,
    #[serde(default)]
    pub data: Option<Value>,
}

impl ToolOutput {
    pub fn ok(content: impl Into<String>) -> Self {
        Self { content: content.into(), is_error: false, data: None }
    }
    pub fn ok_json(data: Value) -> Self {
        Self { content: serde_json::to_string_pretty(&data).unwrap_or_default(), is_error: false, data: Some(data) }
    }
    pub fn err(content: impl Into<String>) -> Self {
        Self { content: content.into(), is_error: true, data: None }
    }
}

#[async_trait]
pub trait Tool: Send + Sync {
    fn def(&self) -> ToolDef;
    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput>;
}

#[derive(Clone)]
pub struct ToolRegistry {
    tools: Arc<RwLock<HashMap<String, Arc<dyn Tool>>>>,
}

impl ToolRegistry {
    pub fn empty() -> Self {
        Self { tools: Arc::new(RwLock::new(HashMap::new())) }
    }

    pub fn with_builtins() -> Self {
        let reg = Self::empty();
        for t in builtins::all() {
            reg.register(t);
        }
        for t in selfext::all() {
            reg.register(t);
        }
        reg.register(std::sync::Arc::new(codemode::Codemode));
        reg
    }

    pub fn register(&self, tool: Arc<dyn Tool>) {
        self.tools.write().insert(tool.def().name.clone(), tool);
    }

    pub fn remove(&self, name: &str) {
        self.tools.write().remove(name);
    }

    /// Drops every plugin-provided tool; used when script tools are reloaded.
    pub fn remove_plugins(&self) {
        let mut map = self.tools.write();
        let stale: Vec<String> = map
            .iter()
            .filter(|(_, tool)| tool.def().source == crate::model::ToolSource::Plugin)
            .map(|(name, _)| name.clone())
            .collect();
        for name in stale {
            map.remove(&name);
        }
    }

    pub fn get(&self, name: &str) -> Option<Arc<dyn Tool>> {
        self.tools.read().get(name).cloned()
    }

    pub fn all_defs(&self) -> Vec<ToolDef> {
        let mut v: Vec<ToolDef> = self.tools.read().values().map(|t| t.def()).collect();
        v.sort_by(|a, b| a.name.cmp(&b.name));
        v
    }

    pub fn defs_for(&self, agent: &AgentProfile, mcp_tools: &[ToolDef]) -> Vec<ToolDef> {
        let mut all = self.all_defs();
        all.extend_from_slice(mcp_tools);
        // The same predicate is enforced at execution time (agent_runtime
        // execute_one): the prompt must never advertise a tool the profile
        // is not allowed to run.
        let allowed = |name: &str| agent.allowed_tools.iter().any(|a| a == "*" || a == name);
        all.into_iter().filter(|d| d.enabled && allowed(&d.name)).collect()
    }

    pub fn defs_for_names(&self, names: &[String]) -> Vec<ToolDef> {
        let all = self.all_defs();
        all.into_iter()
            .filter(|d| d.enabled && (names.is_empty() || names.iter().any(|n| n == &d.name || n == "*")))
            .collect()
    }

    pub fn set_enabled(&self, name: &str, enabled: bool) -> Result<()> {
        // Enabled state is advisory in-memory for built-ins; MCP tools have their
        // own manager-level enabled flag. Persisted policy lives in config.
        let _ = (name, enabled);
        Ok(())
    }
}

pub fn resolve_path(ctx: &ToolContext, raw: &str) -> Result<PathBuf> {
    let path = PathBuf::from(raw);
    let candidate = if path.is_absolute() { path } else { ctx.workspace.join(path) };
    let normalized = crate::permissions::normalize_path(&candidate);
    if !ctx.config.permissions.full_fs_access
        && !crate::permissions::is_inside_roots(&normalized, &ctx.config.permissions.allowed_roots)
    {
        return Err(HarnessError::PermissionDenied(format!(
            "путь вне разрешённых каталогов: {}",
            normalized.display()
        )));
    }
    Ok(normalized)
}

pub fn def(
    name: &str,
    description: &str,
    schema: Value,
    permission: ToolPermission,
) -> ToolDef {
    ToolDef {
        name: name.into(),
        description: description.into(),
        input_schema: schema,
        output_schema: Some(serde_json::json!({"type": "object"})),
        permission,
        source: crate::model::ToolSource::Builtin,
        enabled: true,
    }
}
