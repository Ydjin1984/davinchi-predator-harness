//! Self-extension tools: the agent can inspect and change its own runtime —
//! providers, MCP servers, agent profiles and general settings — through the
//! loopback API, then verify the result.

use super::*;
use crate::model::ToolPermission;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;

pub fn all() -> Vec<Arc<dyn Tool>> {
    vec![
        Arc::new(SelfStatus),
        Arc::new(ConfigSet),
        Arc::new(ProviderUpsert),
        Arc::new(ProviderTest),
        Arc::new(McpUpsert),
        Arc::new(McpControl),
        Arc::new(AgentUpdate),
        Arc::new(SelfVerify),
    ]
}

async fn api(ctx: &ToolContext, method: &str, path: &str, body: Option<Value>) -> Result<Value> {
    let url = format!("http://127.0.0.1:{}{}", ctx.config.api.port, path);
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(80))
        .build()?;
    let mut req = match method {
        "GET" => client.get(&url),
        "POST" => client.post(&url),
        "PUT" => client.put(&url),
        "DELETE" => client.delete(&url),
        other => return Err(HarnessError::InvalidInput(format!("unsupported method {other}"))),
    };
    req = req.header("x-davinci-token", ctx.config.api.token.as_str());
    if let Some(body) = body {
        req = req.json(&body);
    }
    let resp = req.send().await?;
    let status = resp.status();
    let text = resp.text().await?;
    let value: Value = serde_json::from_str(&text).unwrap_or_else(|_| json!({ "raw": text }));
    if !status.is_success() {
        let detail = serde_json::to_string(&value).unwrap_or_default();
        return Err(HarnessError::Tool(format!(
            "self API {method} {path} -> {status}: {}",
            detail.chars().take(600).collect::<String>()
        )));
    }
    Ok(value)
}

fn string_arg(args: &Value, key: &str) -> Option<String> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn apply_opt(target: &mut Value, args: &Value, key: &str) {
    if let Some(v) = args.get(key) {
        if !v.is_null() {
            target[key] = v.clone();
        }
    }
}

pub struct SelfStatus;
#[async_trait]
impl Tool for SelfStatus {
    fn def(&self) -> ToolDef {
        def(
            "self_status",
            "Показать текущее состояние самого runtime: версия, workspace, разрешения, провайдеры, MCP-серверы, агенты и число инструментов. Вызывай перед изменением себя и после него.",
            json!({"type":"object","properties":{}}),
            ToolPermission::ReadOnly,
        )
    }
    async fn execute(&self, ctx: &ToolContext, _args: Value) -> Result<ToolOutput> {
        let health = api(ctx, "GET", "/api/health", None).await.unwrap_or(json!({"ok": false}));
        let cfg = api(ctx, "GET", "/api/config", None).await?;
        let providers = api(ctx, "GET", "/api/providers", None).await.unwrap_or(json!([]));
        let mcp = api(ctx, "GET", "/api/mcp", None).await.unwrap_or(json!({}));
        let tools = api(ctx, "GET", "/api/tools", None).await.unwrap_or(json!([]));
        let agents = api(ctx, "GET", "/api/agents", None).await.unwrap_or(json!([]));

        let provider_rows: Vec<Value> = providers
            .as_array()
            .map(|list| {
                list.iter()
                    .map(|p| {
                        json!({
                            "id": p["id"], "name": p["name"], "kind": p["kind"],
                            "base_url": p["base_url"], "model": p["model"],
                            "has_key": p["has_key"],
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let agent_rows: Vec<Value> = agents
            .as_array()
            .map(|list| {
                list.iter()
                    .map(|a| json!({"id": a["id"], "name": a["name"], "model": a["model"], "provider_id": a["provider_id"]}))
                    .collect()
            })
            .unwrap_or_default();

        Ok(ToolOutput::ok_json(json!({
            "health": health["ok"],
            "version": health["version"],
            "workspace_root": cfg["workspace_root"],
            "full_fs_access": cfg["permissions"]["full_fs_access"],
            "auto_approve": cfg["permissions"]["auto_approve_tools"],
            "language": cfg["ui"]["language"],
            "default_provider": cfg["default_provider"],
            "providers": provider_rows,
            "mcp": {
                "connected": mcp["connected"],
                "servers": mcp["servers"],
                "tools_count": mcp["tools"].as_array().map(Vec::len).unwrap_or(0),
            },
            "agents": agent_rows,
            "tools_count": tools.as_array().map(Vec::len).unwrap_or(0),
        })))
    }
}

pub struct ConfigSet;
#[async_trait]
impl Tool for ConfigSet {
    fn def(&self) -> ToolDef {
        def(
            "config_set",
            "Изменить общие настройки runtime: рабочую папку, доступ ко всему диску, авто-подтверждение, язык. Применяется сразу.",
            json!({"type":"object","properties":{
                "workspace_root":{"type":"string"},
                "language":{"type":"string","enum":["ru","en"]},
                "full_fs_access":{"type":"boolean"},
                "auto_approve":{"type":"boolean"}
            }}),
            ToolPermission::ApprovalRequired,
        )
    }
    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        let mut general = json!({});
        if let Some(w) = string_arg(&args, "workspace_root") { general["workspace_root"] = json!(w); }
        if let Some(l) = string_arg(&args, "language") { general["language"] = json!(l); }
        if let Some(f) = args.get("full_fs_access").and_then(Value::as_bool) { general["full_fs_access"] = json!(f); }
        if general.as_object().map(|o| !o.is_empty()).unwrap_or(false) {
            api(ctx, "PUT", "/api/config/general", Some(general)).await?;
        }
        if let Some(a) = args.get("auto_approve").and_then(Value::as_bool) {
            api(ctx, "POST", "/api/permissions/auto-approve", Some(json!({"enabled": a}))).await?;
        }
        let cfg = api(ctx, "GET", "/api/config", None).await?;
        Ok(ToolOutput::ok_json(json!({
            "ok": true,
            "workspace_root": cfg["workspace_root"],
            "full_fs_access": cfg["permissions"]["full_fs_access"],
            "auto_approve": cfg["permissions"]["auto_approve_tools"],
            "language": cfg["ui"]["language"],
        })))
    }
}

pub struct ProviderUpsert;
#[async_trait]
impl Tool for ProviderUpsert {
    fn def(&self) -> ToolDef {
        def(
            "provider_upsert",
            "Добавить или обновить LLM-провайдера (OpenAI-совместимый, Anthropic, DeepSeek, Ollama, LM Studio, llama.cpp). Ключ сохраняется в зашифрованном хранилище.",
            json!({"type":"object","properties":{
                "id":{"type":"string","description":"Короткий id, например openrouter"},
                "name":{"type":"string"},
                "kind":{"type":"string","enum":["open_ai_compatible","open_ai","anthropic","deepseek","ollama","llama_cpp","lm_studio","custom"]},
                "base_url":{"type":"string","description":"Например https://openrouter.ai/api/v1"},
                "model":{"type":"string"},
                "api_key":{"type":"string","description":"Ключ; сохраняется в vault, в ответ не попадает"},
                "context_window":{"type":"integer"},
                "max_output_tokens":{"type":"integer"},
                "temperature":{"type":"number"},
                "tool_calling":{"type":"boolean"},
                "stream":{"type":"boolean"}
            },"required":["id"]}),
            ToolPermission::ApprovalRequired,
        )
    }
    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        let id = string_arg(&args, "id").ok_or_else(|| HarnessError::InvalidInput("id is required".into()))?;
        let cfg = api(ctx, "GET", "/api/config", None).await?;
        let existing = cfg["providers"]
            .as_array()
            .and_then(|list| list.iter().find(|p| p["id"] == json!(id)).cloned());
        let existed = existing.is_some();
        let mut provider = match existing {
            Some(p) => p,
            None => json!({
                "id": id,
                "name": id,
                "kind": "open_ai_compatible",
                "base_url": "http://127.0.0.1:8083/v1",
                "model": "",
                "context_window": 131072,
                "max_output_tokens": 8192,
                "temperature": 0.3,
                "top_p": 0.95,
                "stream": true,
                "tool_calling": true,
                "timeout_secs": 300,
                "max_retries": 2,
                "retry_base_ms": 800
            }),
        };
        for key in [
            "name", "kind", "base_url", "model", "context_window", "max_output_tokens",
            "temperature", "tool_calling", "stream",
        ] {
            apply_opt(&mut provider, &args, key);
        }
        provider["id"] = json!(id);
        if provider["base_url"].as_str().map(|s| s.is_empty()).unwrap_or(true) {
            return Err(HarnessError::InvalidInput("base_url is required for a new provider".into()));
        }
        if provider["model"].as_str().map(|s| s.is_empty()).unwrap_or(true) {
            return Err(HarnessError::InvalidInput("model is required for a new provider".into()));
        }
        if existed {
            api(ctx, "PUT", &format!("/api/providers/{id}"), Some(provider.clone())).await?;
        } else {
            api(ctx, "POST", "/api/providers", Some(provider.clone())).await?;
        }
        if let Some(key) = string_arg(&args, "api_key") {
            api(ctx, "POST", &format!("/api/providers/{id}/secret"), Some(json!({"value": key}))).await?;
        }
        let rows = api(ctx, "GET", "/api/providers", None).await?;
        let saved = rows
            .as_array()
            .and_then(|list| list.iter().find(|p| p["id"] == json!(id)).cloned())
            .unwrap_or(json!({"id": id}));
        Ok(ToolOutput::ok_json(json!({"ok": true, "provider": saved})))
    }
}

pub struct ProviderTest;
#[async_trait]
impl Tool for ProviderTest {
    fn def(&self) -> ToolDef {
        def(
            "provider_test",
            "Проверить провайдера: запросить список моделей по его base_url и ключу.",
            json!({"type":"object","properties":{"id":{"type":"string"}},"required":["id"]}),
            ToolPermission::ReadOnly,
        )
    }
    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        let id = string_arg(&args, "id").ok_or_else(|| HarnessError::InvalidInput("id is required".into()))?;
        let result = api(ctx, "POST", &format!("/api/providers/{id}/test"), Some(json!({}))).await?;
        Ok(ToolOutput::ok_json(json!({"ok": true, "provider": id, "models": result["models"]})))
    }
}

pub struct McpUpsert;
#[async_trait]
impl Tool for McpUpsert {
    fn def(&self) -> ToolDef {
        def(
            "mcp_upsert",
            "Добавить MCP-сервер и сразу подключить его. Поддерживаются stdio (command+args), Streamable HTTP и SSE (url+headers). Инструменты сервера появятся как mcp__<id>__<tool>.",
            json!({"type":"object","properties":{
                "id":{"type":"string"},
                "name":{"type":"string"},
                "transport":{"type":"string","enum":["stdio","http","sse"]},
                "command":{"type":"string","description":"Для stdio, например npx"},
                "args":{"type":"array","items":{"type":"string"}},
                "url":{"type":"string","description":"Для http/sse"},
                "headers":{"type":"object"},
                "permission":{"type":"string","enum":["read_only","workspace_write","approval_required","denied"]}
            },"required":["id","transport"]}),
            ToolPermission::ApprovalRequired,
        )
    }
    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        let id = string_arg(&args, "id").ok_or_else(|| HarnessError::InvalidInput("id is required".into()))?;
        let transport = string_arg(&args, "transport").ok_or_else(|| HarnessError::InvalidInput("transport is required".into()))?;
        let cfg = json!({
            "id": id,
            "name": string_arg(&args, "name").unwrap_or_else(|| id.clone()),
            "transport": transport,
            "command": args.get("command").cloned().unwrap_or(Value::Null),
            "args": args.get("args").cloned().unwrap_or(json!([])),
            "url": args.get("url").cloned().unwrap_or(Value::Null),
            "headers": args.get("headers").cloned().unwrap_or(json!({})),
            "enabled": true,
            "permission": string_arg(&args, "permission").unwrap_or_else(|| "approval_required".into()),
        });
        if cfg["transport"] == json!("stdio") && cfg["command"].is_null() {
            return Err(HarnessError::InvalidInput("command is required for stdio transport".into()));
        }
        if cfg["transport"] != json!("stdio") && cfg["url"].is_null() {
            return Err(HarnessError::InvalidInput("url is required for http/sse transport".into()));
        }
        let out = api(ctx, "POST", "/api/mcp", Some(cfg)).await?;
        let all = api(ctx, "GET", "/api/mcp", None).await.unwrap_or(json!({}));
        let tools: Vec<Value> = all["tools"]
            .as_array()
            .map(|list| {
                list.iter()
                    .filter(|t| t["server_id"] == json!(id))
                    .map(|t| json!({"name": t["name"], "description": t["description"]}))
                    .collect()
            })
            .unwrap_or_default();
        Ok(ToolOutput::ok_json(json!({"ok": true, "server": out["server"], "tools": tools})))
    }
}

pub struct McpControl;
#[async_trait]
impl Tool for McpControl {
    fn def(&self) -> ToolDef {
        def(
            "mcp_control",
            "Управлять MCP-сервером: connect, disconnect, restart или delete.",
            json!({"type":"object","properties":{
                "id":{"type":"string"},
                "action":{"type":"string","enum":["connect","disconnect","restart","delete"]}
            },"required":["id","action"]}),
            ToolPermission::ApprovalRequired,
        )
    }
    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        let id = string_arg(&args, "id").ok_or_else(|| HarnessError::InvalidInput("id is required".into()))?;
        let action = string_arg(&args, "action").ok_or_else(|| HarnessError::InvalidInput("action is required".into()))?;
        match action.as_str() {
            "connect" => api(ctx, "POST", &format!("/api/mcp/{id}/connect"), Some(json!({}))).await?,
            "disconnect" => api(ctx, "POST", &format!("/api/mcp/{id}/disconnect"), Some(json!({}))).await?,
            "restart" => api(ctx, "POST", &format!("/api/mcp/{id}/restart"), Some(json!({}))).await?,
            "delete" => api(ctx, "DELETE", &format!("/api/mcp/{id}"), None).await?,
            other => return Err(HarnessError::InvalidInput(format!("unknown action {other}"))),
        };
        let all = api(ctx, "GET", "/api/mcp", None).await.unwrap_or(json!({}));
        Ok(ToolOutput::ok_json(json!({
            "ok": true,
            "action": action,
            "connected": all["connected"],
            "servers": all["servers"],
        })))
    }
}

pub struct AgentUpdate;
#[async_trait]
impl Tool for AgentUpdate {
    fn def(&self) -> ToolDef {
        def(
            "agent_update",
            "Изменить профиль агента: системный промпт, модель, провайдера, список инструментов, лимиты. Так агент улучшает собственные инструкции.",
            json!({"type":"object","properties":{
                "id":{"type":"string","description":"orchestrator, developer, researcher, reviewer, memory, worker"},
                "name":{"type":"string"},
                "description":{"type":"string"},
                "system_prompt":{"type":"string"},
                "provider_id":{"type":"string"},
                "model":{"type":"string"},
                "allowed_tools":{"type":"array","items":{"type":"string"}},
                "max_iterations":{"type":"integer"},
                "max_tokens":{"type":"integer"},
                "max_output_tokens":{"type":"integer"},
                "temperature":{"type":"number"},
                "timeout_secs":{"type":"integer"}
            },"required":["id"]}),
            ToolPermission::ApprovalRequired,
        )
    }
    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        let id = string_arg(&args, "id").ok_or_else(|| HarnessError::InvalidInput("id is required".into()))?;
        let agents = api(ctx, "GET", "/api/agents", None).await?;
        let mut agent = agents
            .as_array()
            .and_then(|list| list.iter().find(|a| a["id"] == json!(id)).cloned())
            .ok_or_else(|| HarnessError::Tool(format!("agent {id} not found")))?;
        for key in [
            "name", "description", "system_prompt", "provider_id", "model", "allowed_tools",
            "max_iterations", "max_tokens", "max_output_tokens", "temperature", "timeout_secs",
        ] {
            apply_opt(&mut agent, &args, key);
        }
        let saved = api(ctx, "PUT", &format!("/api/agents/{id}"), Some(agent)).await?;
        Ok(ToolOutput::ok_json(json!({"ok": true, "agent": saved})))
    }
}

pub struct SelfVerify;
#[async_trait]
impl Tool for SelfVerify {
    fn def(&self) -> ToolDef {
        def(
            "self_verify",
            "Проверить себя после изменения: health, конфиг, провайдер (при необходимости с тестом моделей), MCP и наличие инструментов. Возвращает pass/fail и проблемы.",
            json!({"type":"object","properties":{
                "provider_id":{"type":"string","description":"Проверить и протестировать этого провайдера"},
                "mcp_id":{"type":"string","description":"Проверить, что сервер подключён"},
                "test_provider":{"type":"boolean","default":false,"description":"Запросить список моделей у провайдера"}
            }}),
            ToolPermission::ReadOnly,
        )
    }
    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        let mut problems: Vec<String> = Vec::new();
        let health = api(ctx, "GET", "/api/health", None).await;
        let health_ok = health.as_ref().map(|h| h["ok"] == json!(true)).unwrap_or(false);
        if !health_ok {
            problems.push("runtime health check failed".into());
        }
        let cfg = api(ctx, "GET", "/api/config", None).await?;
        let tools = api(ctx, "GET", "/api/tools", None).await.unwrap_or(json!([]));
        let tools_count = tools.as_array().map(Vec::len).unwrap_or(0);
        if tools_count == 0 {
            problems.push("no tools registered".into());
        }
        let providers = api(ctx, "GET", "/api/providers", None).await.unwrap_or(json!([]));
        if let Some(pid) = string_arg(&args, "provider_id") {
            match providers.as_array().and_then(|list| list.iter().find(|p| p["id"] == json!(pid))) {
                Some(p) => {
                    let base_url = p["base_url"].as_str().unwrap_or_default();
                    let local = base_url.contains("127.0.0.1")
                        || base_url.contains("localhost")
                        || base_url.contains("[::1]");
                    if p["has_key"] == json!(false) && !local {
                        problems.push(format!("provider {pid} has no api key"));
                    }
                    if args.get("test_provider").and_then(Value::as_bool).unwrap_or(false) {
                        if let Err(e) = api(ctx, "POST", &format!("/api/providers/{pid}/test"), Some(json!({}))).await {
                            problems.push(format!("provider {pid} test failed: {e}"));
                        }
                    }
                }
                None => problems.push(format!("provider {pid} is not configured")),
            }
        }
        let mcp = api(ctx, "GET", "/api/mcp", None).await.unwrap_or(json!({}));
        if let Some(mid) = string_arg(&args, "mcp_id") {
            let list = mcp["connected"].as_array().cloned().unwrap_or_default();
            if !list.iter().any(|v| v == &json!(mid)) {
                problems.push(format!("mcp server {mid} is not connected"));
            }
        }
        Ok(ToolOutput::ok_json(json!({
            "ok": problems.is_empty(),
            "problems": problems,
            "health": health_ok,
            "workspace_root": cfg["workspace_root"],
            "full_fs_access": cfg["permissions"]["full_fs_access"],
            "auto_approve": cfg["permissions"]["auto_approve_tools"],
            "providers": providers.as_array().map(Vec::len).unwrap_or(0),
            "mcp_connected": mcp["connected"],
            "tools_count": tools_count,
        })))
    }
}
