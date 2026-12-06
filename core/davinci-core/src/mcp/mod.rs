//! MCP client: STDIO, Streamable HTTP and legacy SSE transports.
//!
//! Tools are exposed to agents as mcp__<server>__<tool>. Every MCP tool is
//! approval-gated by default because MCP servers are external code.

pub mod http;
pub mod stdio;

use crate::error::{HarnessError, Result};
use crate::events::EventBus;
use crate::model::{ToolDef, ToolPermission, ToolSource};
use crate::store::Store;
use crate::tools::{Tool, ToolContext, ToolOutput, ToolRegistry};
use async_trait::async_trait;
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpServerConfig {
    pub id: String,
    pub name: String,
    pub transport: String,
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub headers: HashMap<String, String>,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    #[serde(default = "default_permission")]
    pub permission: String,
}

fn default_enabled() -> bool { true }
fn default_permission() -> String { "approval_required".into() }

impl McpServerConfig {
    pub fn permission(&self) -> ToolPermission {
        match self.permission.as_str() {
            "read_only" => ToolPermission::ReadOnly,
            "workspace_write" => ToolPermission::WorkspaceWrite,
            "denied" => ToolPermission::Denied,
            _ => ToolPermission::ApprovalRequired,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpTool {
    pub server_id: String,
    pub server_name: String,
    pub name: String,
    pub description: String,
    pub input_schema: Value,
    pub exposed_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpResource {
    pub uri: String,
    pub name: String,
    pub description: Option<String>,
    pub mime_type: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpPrompt {
    pub name: String,
    pub description: Option<String>,
    pub arguments: Value,
}

#[async_trait]
pub trait McpTransport: Send + Sync {
    async fn request(&self, method: &str, params: Value) -> Result<Value>;
    async fn notify(&self, method: &str, params: Value) -> Result<()>;
    async fn close(&self);
}

pub struct ServerHandle {
    pub cfg: McpServerConfig,
    pub transport: Arc<dyn McpTransport>,
}

pub struct McpManager {
    servers: Arc<RwLock<HashMap<String, Arc<ServerHandle>>>>,
    tools: Arc<RwLock<Vec<McpTool>>>,
    resources: Arc<RwLock<HashMap<String, Vec<McpResource>>>>,
    prompts: Arc<RwLock<HashMap<String, Vec<McpPrompt>>>>,
    store: Store,
    events: EventBus,
    http: reqwest::Client,
    registry: ToolRegistry,
}

impl McpManager {
    pub fn new(store: Store, events: EventBus, registry: ToolRegistry) -> Self {
        Self {
            servers: Arc::new(RwLock::new(HashMap::new())),
            tools: Arc::new(RwLock::new(Vec::new())),
            resources: Arc::new(RwLock::new(HashMap::new())),
            prompts: Arc::new(RwLock::new(HashMap::new())),
            store,
            events,
            registry,
            http: reqwest::Client::builder()
                .user_agent("DaVinchiPredatorHarness-MCP/0.1")
                .timeout(Duration::from_secs(120))
                .build()
                .expect("http client"),
        }
    }

    pub fn list_configs(&self) -> Result<Vec<McpServerConfig>> {
        let rows = self.store.list_mcp_servers()?;
        Ok(rows
            .into_iter()
            .filter_map(|v| serde_json::from_value::<McpServerConfig>(v).ok())
            .collect())
    }

    pub async fn start_all(&self) {
        let cfgs = self.list_configs().unwrap_or_default();
        for cfg in cfgs.into_iter().filter(|c| c.enabled) {
            if let Err(e) = self.connect(cfg.clone()).await {
                tracing::warn!(server = %cfg.id, error = %e, "MCP server failed to start");
                self.events.publish("mcp.error", None, None, json!({"server": cfg.id, "error": e.to_string()}));
            }
        }
    }

    pub async fn connect(&self, cfg: McpServerConfig) -> Result<()> {
        if cfg.id.trim().is_empty() {
            return Err(HarnessError::Mcp("server id is empty".into()));
        }
        let transport: Arc<dyn McpTransport> = match cfg.transport.as_str() {
            "stdio" => {
                let cmd = cfg.command.clone().ok_or_else(|| HarnessError::Mcp("stdio server needs command".into()))?;
                Arc::new(stdio::StdioTransport::spawn(&cmd, &cfg.args).await?)
            }
            "http" | "streamable_http" | "streamable-http" => {
                let url = cfg.url.clone().ok_or_else(|| HarnessError::Mcp("http server needs url".into()))?;
                Arc::new(http::StreamableHttpTransport::new(self.http.clone(), url, cfg.headers.clone()).await?)
            }
            "sse" => {
                let url = cfg.url.clone().ok_or_else(|| HarnessError::Mcp("sse server needs url".into()))?;
                Arc::new(http::SseTransport::connect(self.http.clone(), url, cfg.headers.clone()).await?)
            }
            other => return Err(HarnessError::Mcp(format!("unsupported transport: {other}"))),
        };

        let init = transport
            .request(
                "initialize",
                json!({
                    "protocolVersion": "2025-06-18",
                    "capabilities": {"roots": {"listChanged": false}, "sampling": {}},
                    "clientInfo": {"name": "DaVinchi Predator Harness", "version": crate::VERSION}
                }),
            )
            .await?;
        let _ = transport.notify("notifications/initialized", json!({})).await;

        let handle = Arc::new(ServerHandle { cfg: cfg.clone(), transport });
        let old = {
            let mut servers = self.servers.write();
            servers.insert(cfg.id.clone(), handle.clone())
        };
        if let Some(old) = old {
            old.transport.close().await;
        }
        self.refresh_server_tools(&handle).await?;
        self.refresh_resources(&handle).await.ok();
        self.refresh_prompts(&handle).await.ok();
        self.events.publish("mcp.connected", None, None, json!({
            "server": cfg.id, "tools": self.tools_for_server(&cfg.id).len(), "protocol": init.get("protocolVersion")
        }));
        tracing::info!(
            target: "mcp",
            server = %cfg.id,
            transport = %cfg.transport,
            tools = self.tools_for_server(&cfg.id).len(),
            "MCP connected"
        );
        Ok(())
    }

    pub async fn disconnect(&self, id: &str) {
        self.unregister_tools(id);
        let handle = self.servers.write().remove(id);
        if let Some(h) = handle {
            h.transport.close().await;
        }
        self.tools.write().retain(|t| t.server_id != id);
    }

    fn unregister_tools(&self, server_id: &str) {
        let prefix = format!("mcp__{}__", sanitize(server_id));
        let names: Vec<String> = self
            .tools
            .read()
            .iter()
            .filter(|t| t.server_id == server_id)
            .map(|t| t.exposed_name.clone())
            .collect();
        for name in names {
            if name.starts_with(&prefix) {
                self.registry.remove(&name);
            }
        }
    }

    pub async fn restart(&self, id: &str) -> Result<()> {
        let cfg = self.list_configs()?.into_iter().find(|c| c.id == id)
            .ok_or_else(|| HarnessError::NotFound(format!("MCP server {id}")))?;
        self.disconnect(id).await;
        self.connect(cfg).await
    }

    async fn refresh_server_tools(&self, handle: &ServerHandle) -> Result<()> {
        let mut cursor: Option<String> = None;
        let mut collected = Vec::new();
        loop {
            let params = match &cursor {
                Some(c) => json!({"cursor": c}),
                None => json!({}),
            };
            let resp = handle.transport.request("tools/list", params).await?;
            if let Some(arr) = resp.get("tools").and_then(|t| t.as_array()) {
                for t in arr {
                    let name = t.get("name").and_then(|n| n.as_str()).unwrap_or_default().to_string();
                    if name.is_empty() {
                        continue;
                    }
                    collected.push(McpTool {
                        server_id: handle.cfg.id.clone(),
                        server_name: handle.cfg.name.clone(),
                        exposed_name: format!("mcp__{}__{}", sanitize(&handle.cfg.id), sanitize_tool(&name)),
                        name,
                        description: t.get("description").and_then(|d| d.as_str()).unwrap_or("").to_string(),
                        input_schema: t.get("inputSchema").cloned().unwrap_or(json!({"type":"object"})),
                    });
                }
            }
            cursor = resp.get("nextCursor").and_then(|c| c.as_str()).map(str::to_string);
            if cursor.is_none() {
                break;
            }
        }
        self.tools.write().retain(|t| t.server_id != handle.cfg.id);
        self.tools.write().extend(collected);
        Ok(())
    }

    async fn refresh_resources(&self, handle: &ServerHandle) -> Result<()> {
        let mut resources = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let params = match &cursor {
                Some(c) => json!({"cursor": c}),
                None => json!({}),
            };
            let resp = handle.transport.request("resources/list", params).await?;
            if let Some(arr) = resp.get("resources").and_then(|r| r.as_array()) {
                for r in arr {
                    resources.push(McpResource {
                        uri: r.get("uri").and_then(|u| u.as_str()).unwrap_or_default().to_string(),
                        name: r.get("name").and_then(|n| n.as_str()).unwrap_or_default().to_string(),
                        description: r.get("description").and_then(|d| d.as_str()).map(str::to_string),
                        mime_type: r.get("mimeType").and_then(|m| m.as_str()).map(str::to_string),
                    });
                }
            }
            cursor = resp.get("nextCursor").and_then(|c| c.as_str()).map(str::to_string);
            if cursor.is_none() { break; }
        }
        self.resources.write().insert(handle.cfg.id.clone(), resources);
        Ok(())
    }

    async fn refresh_prompts(&self, handle: &ServerHandle) -> Result<()> {
        let resp = handle.transport.request("prompts/list", json!({})).await?;
        let mut prompts = Vec::new();
        if let Some(arr) = resp.get("prompts").and_then(|p| p.as_array()) {
            for p in arr {
                prompts.push(McpPrompt {
                    name: p.get("name").and_then(|n| n.as_str()).unwrap_or_default().to_string(),
                    description: p.get("description").and_then(|d| d.as_str()).map(str::to_string),
                    arguments: p.get("arguments").cloned().unwrap_or(json!([])),
                });
            }
        }
        self.prompts.write().insert(handle.cfg.id.clone(), prompts);
        Ok(())
    }

    pub fn tools(&self) -> Vec<McpTool> {
        self.tools.read().clone()
    }

    pub fn tools_for_server(&self, id: &str) -> Vec<McpTool> {
        self.tools.read().iter().filter(|t| t.server_id == id).cloned().collect()
    }

    pub fn defs(&self) -> Vec<ToolDef> {
        self.tools
            .read()
            .iter()
            .map(|t| ToolDef {
                name: t.exposed_name.clone(),
                description: format!("[MCP:{}] {}", t.server_name, t.description),
                input_schema: t.input_schema.clone(),
                output_schema: None,
                permission: self
                    .servers
                    .read()
                    .get(&t.server_id)
                    .map(|s| s.cfg.permission())
                    .unwrap_or(ToolPermission::ApprovalRequired),
                source: ToolSource::Mcp,
                enabled: true,
            })
            .collect()
    }

    pub async fn call(&self, server_id: &str, tool: &str, arguments: Value) -> Result<Value> {
        let handle = self
            .servers
            .read()
            .get(server_id)
            .cloned()
            .ok_or_else(|| HarnessError::Mcp(format!("server {server_id} is not connected")))?;
        let started = std::time::Instant::now();
        let resp = handle
            .transport
            .request("tools/call", json!({"name": tool, "arguments": arguments}))
            .await?;
        self.events.publish("mcp.call", None, None, json!({
            "server": server_id, "tool": tool, "latency_ms": started.elapsed().as_millis() as u64,
            "is_error": resp.get("isError").and_then(|v| v.as_bool()).unwrap_or(false)
        }));
        tracing::debug!(
            target: "mcp",
            server = %server_id,
            tool = %tool,
            latency_ms = started.elapsed().as_millis() as u64,
            is_error = resp.get("isError").and_then(|v| v.as_bool()).unwrap_or(false),
            "MCP tool call"
        );
        Ok(resp)
    }

    pub async fn read_resource(&self, server_id: &str, uri: &str) -> Result<Value> {
        let handle = self.servers.read().get(server_id).cloned()
            .ok_or_else(|| HarnessError::Mcp(format!("server {server_id} is not connected")))?;
        handle.transport.request("resources/read", json!({"uri": uri})).await
    }

    pub async fn get_prompt(&self, server_id: &str, name: &str, arguments: Value) -> Result<Value> {
        let handle = self.servers.read().get(server_id).cloned()
            .ok_or_else(|| HarnessError::Mcp(format!("server {server_id} is not connected")))?;
        handle.transport.request("prompts/get", json!({"name": name, "arguments": arguments})).await
    }

    pub fn resources(&self) -> HashMap<String, Vec<McpResource>> {
        self.resources.read().clone()
    }
    pub fn prompts(&self) -> HashMap<String, Vec<McpPrompt>> {
        self.prompts.read().clone()
    }
    pub fn connected(&self) -> Vec<String> {
        self.servers.read().keys().cloned().collect()
    }

    /// Register proxies for the current MCP tool set. Called by the runtime after
    /// start_all/connect, when an Arc<McpManager> exists.
    pub fn register_tools(self: &Arc<Self>, registry: &ToolRegistry) {
        for server_id in self.connected() {
            self.unregister_tools(&server_id);
        }
        for tool in self.tools.read().iter() {
            registry.register(Arc::new(McpToolProxy {
                manager: self.clone(),
                server_id: tool.server_id.clone(),
                tool_name: tool.name.clone(),
                exposed_name: tool.exposed_name.clone(),
                description: tool.description.clone(),
                schema: tool.input_schema.clone(),
                permission: self
                    .servers
                    .read()
                    .get(&tool.server_id)
                    .map(|s| s.cfg.permission())
                    .unwrap_or(ToolPermission::ApprovalRequired),
            }));
        }
    }
}

struct McpToolProxy {
    manager: Arc<McpManager>,
    server_id: String,
    tool_name: String,
    exposed_name: String,
    description: String,
    schema: Value,
    permission: ToolPermission,
}

#[async_trait]
impl Tool for McpToolProxy {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: self.exposed_name.clone(),
            description: self.description.clone(),
            input_schema: self.schema.clone(),
            output_schema: None,
            permission: self.permission,
            source: ToolSource::Mcp,
            enabled: true,
        }
    }
    async fn execute(&self, _ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        let resp = self.manager.call(&self.server_id, &self.tool_name, args).await?;
        let is_error = resp.get("isError").and_then(|v| v.as_bool()).unwrap_or(false);
        let content = resp
            .get("content")
            .and_then(|c| c.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|item| {
                        if item.get("type").and_then(|t| t.as_str()) == Some("text") {
                            item.get("text").and_then(|t| t.as_str()).map(str::to_string)
                        } else {
                            Some(item.to_string())
                        }
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .unwrap_or_else(|| resp.to_string());
        Ok(ToolOutput { content, is_error, data: Some(resp) })
    }
}

fn sanitize(s: &str) -> String {
    s.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '_' }).collect()
}
fn sanitize_tool(s: &str) -> String {
    s.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' }).collect()
}
