//! Local HTTP API for the DaVinchi Predator Harness runtime. Binds to loopback only.

use axum::extract::{DefaultBodyLimit, Multipart, Path, Query, Request, State};
use axum::http::StatusCode;
use axum::middleware::{self, Next};
use axum::response::sse::{Event, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use davinci_core::agent_runtime::Runtime;
use davinci_core::config::AppConfig;
use davinci_core::error::HarnessError;
use davinci_core::logging;
use davinci_core::mcp::McpServerConfig;
use davinci_core::model::*;
use davinci_core::orchestrator::Orchestrator;
use davinci_core::scheduler::Scheduler;
use davinci_core::secrets::SecretVault;
use davinci_core::voice::{VoiceEngine, VoiceSession};
use futures_util::stream::Stream;
use serde::Deserialize;
use serde_json::{json, Value};
use std::convert::Infallible;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::broadcast;

#[derive(Clone)]
pub struct AppState {
    pub runtime: Arc<Runtime>,
    pub scheduler: Arc<Scheduler>,
    pub orchestrator: Orchestrator,
    pub voice: Arc<VoiceSession>,
    pub voice_engine: Arc<VoiceEngine>,
    pub vault: SecretVault,
    pub started: Instant,
}

pub struct ApiError(StatusCode, String);

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(json!({"error": self.1}))).into_response()
    }
}

impl From<HarnessError> for ApiError {
    fn from(e: HarnessError) -> Self {
        let status = match &e {
            HarnessError::NotFound(_) => StatusCode::NOT_FOUND,
            HarnessError::PermissionDenied(_) => StatusCode::FORBIDDEN,
            HarnessError::InvalidInput(_) => StatusCode::BAD_REQUEST,
            HarnessError::ApprovalRequired(_) => StatusCode::CONFLICT,
            // Upstream failures are not "our" 500: the client should be able
            // to tell a bad provider/MCP endpoint from a runtime crash.
            HarnessError::Provider(msg) if msg.contains("unknown provider") => StatusCode::NOT_FOUND,
            HarnessError::Provider(_) | HarnessError::Mcp(_) | HarnessError::Network(_) => {
                StatusCode::BAD_GATEWAY
            }
            _ => StatusCode::INTERNAL_SERVER_ERROR,
        };
        ApiError(status, e.to_string())
    }
}

impl From<anyhow::Error> for ApiError {
    fn from(e: anyhow::Error) -> Self {
        ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
    }
}

pub async fn serve(config_path: PathBuf) -> anyhow::Result<()> {
    let runtime = Runtime::new(config_path).await?;
    let cfg = runtime.app_config();
    let scheduler = Scheduler::new(runtime.store.clone(), runtime.clone(), runtime.events.clone());
    scheduler.start();
    let voice = Arc::new(VoiceSession::default());
    let voice_engine = Arc::new(VoiceEngine::new(cfg.voice.clone()));
    let vault = SecretVault::new(runtime.store.clone());
    let state = AppState {
        runtime: runtime.clone(),
        scheduler,
        orchestrator: Orchestrator::new(runtime.clone()),
        voice,
        voice_engine,
        vault,
        started: Instant::now(),
    };

    let app = Router::new()
        .route("/", get(root))
        .route("/api/health", get(health))
        .route("/api/debug", get(debug_status).post(set_debug))
        .route("/api/logs", get(log_tail))
        .route("/api/state", get(state_view))
        .route("/api/config", get(get_config).put(put_config))
        .route("/api/config/general", put(put_general_config))
        .route("/api/config/voice", put(put_voice_config))
        .route("/api/system", get(system_view))
        .route("/api/audit", get(audit))
        .route("/api/sessions", get(list_sessions).post(create_session))
        .route("/api/sessions/{id}", get(get_session).delete(delete_session))
        .route("/api/sessions/{id}/messages", get(session_messages))
        .route("/api/sessions/{id}/events", get(session_events))
        .route("/api/sessions/{id}/compact", post(compact_session))
        .route("/api/sessions/{id}/fork", post(fork_session))
        .route("/api/sessions/{id}/head", post(set_session_head))
        .route(
            "/api/sessions/{id}/attachments",
            // axum's default body limit is 2 MiB; attachments are advertised as
            // up to 64 MiB each (10 per message), so raise it for this route only.
            post(upload_attachments).layer(DefaultBodyLimit::max(80 * 1024 * 1024)),
        )
        .route("/api/skills", get(list_skills))
        .route(
            "/api/chat",
            // A pasted document easily passes axum's 2 MiB default; the body
            // is a local loopback request under token auth.
            post(chat).layer(DefaultBodyLimit::max(80 * 1024 * 1024)),
        )
        .route(
            "/api/structured",
            post(structured).layer(DefaultBodyLimit::max(80 * 1024 * 1024)),
        )
        .route("/api/tasks", get(list_tasks))
        .route("/api/tasks/{id}", get(get_task))
        .route("/api/tasks/{id}/cancel", post(cancel_task))
        .route("/api/tasks/{id}/pause", post(pause_task))
        .route("/api/tasks/{id}/resume", post(resume_task))
        .route(
            "/api/tasks/{id}/steer",
            post(steer_task).layer(DefaultBodyLimit::max(8 * 1024 * 1024)),
        )
        .route("/api/tasks/{id}/events", get(task_events))
        .route("/api/approvals", get(list_approvals))
        .route("/api/approvals/{id}", post(resolve_approval))
        .route("/api/events", get(events))
        .route("/api/agents", get(list_agents))
        .route("/api/agents/{id}", put(update_agent))
        .route("/api/providers", get(list_providers).post(add_provider))
        .route("/api/providers/{id}", put(update_provider))
        .route("/api/providers/{id}/secret", post(set_provider_secret))
        .route("/api/providers/{id}/test", post(test_provider))
        .route("/api/providers/{id}/models", get(provider_models))
        .route("/api/tools", get(list_tools))
        .route("/api/permissions/auto-approve", post(set_auto_approve))
        .route("/api/memory", get(list_memory).post(save_memory))
        .route("/api/memory/search", post(search_memory))
        .route("/api/memory/merge", post(merge_memory))
        .route("/api/memory/{id}", delete(delete_memory))
        .route("/api/memory/{id}/trust", post(set_memory_trust))
        .route("/api/mcp", get(list_mcp).post(add_mcp))
        .route("/api/mcp/{id}", delete(delete_mcp))
        .route("/api/mcp/{id}/connect", post(connect_mcp))
        .route("/api/mcp/{id}/disconnect", post(disconnect_mcp))
        .route("/api/mcp/{id}/restart", post(restart_mcp))
        .route("/api/schedules", get(list_schedules).post(create_schedule))
        .route("/api/schedules/{id}", delete(delete_schedule))
        .route("/api/schedules/{id}/enable", post(enable_schedule))
        .route("/api/voice/status", get(voice_status))
        .route("/api/voice/start", post(voice_start))
        .route("/api/voice/stop", post(voice_stop))
        .route(
            "/api/voice/transcribe",
            // A WAV recording easily exceeds 2 MiB; the default limit would
            // reject anything longer than ~11 seconds of 44.1 kHz mono audio.
            post(voice_transcribe).layer(DefaultBodyLimit::max(64 * 1024 * 1024)),
        )
        .route("/api/voice/speak", post(voice_speak))
        .layer(middleware::from_fn(request_log))
        .route_layer(middleware::from_fn_with_state(state.clone(), auth))
        .with_state(state);

    let addr = format!("{}:{}", cfg.api.host, cfg.api.port);
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    tracing::info!(%addr, "DaVinchi Predator Harness API listening on loopback");
    println!("DaVinchi Predator Harness API: http://{addr}");
    println!("API token: configured (see config.json)");
    axum::serve(listener, app).await?;
    Ok(())
}

async fn auth(State(state): State<AppState>, req: Request, next: Next) -> Result<Response, StatusCode> {
    if req.uri().path() == "/api/health" || req.uri().path() == "/" {
        return Ok(next.run(req).await);
    }
    let expected = state.runtime.app_config().api.token;
    let header_ok = req
        .headers()
        .get("x-davinci-token")
        .and_then(|v| v.to_str().ok())
        .map(|v| v == expected)
        .unwrap_or(false);
    let query_ok = req.uri().query().map(|q| {
        q.split('&').any(|p| p == format!("token={expected}"))
    }).unwrap_or(false);
    if header_ok || query_ok {
        Ok(next.run(req).await)
    } else {
        Err(StatusCode::UNAUTHORIZED)
    }
}

async fn request_log(req: Request, next: Next) -> Response {
    let method = req.method().clone();
    let path = req.uri().path().to_string();
    let started = Instant::now();
    let response = next.run(req).await;
    tracing::info!(
        target: "api.request",
        method = %method,
        path = %path,
        status = response.status().as_u16(),
        latency_ms = started.elapsed().as_millis() as u64,
        "http request"
    );
    response
}

async fn debug_status() -> Json<Value> {
    Json(logging::status())
}

#[derive(Deserialize)]
struct DebugBody {
    enabled: bool,
}

async fn set_debug(
    State(state): State<AppState>,
    Json(body): Json<DebugBody>,
) -> Result<Json<Value>, ApiError> {
    if !logging::set_debug(body.enabled) {
        return Err(ApiError(
            StatusCode::INTERNAL_SERVER_ERROR,
            "logging is not initialized".into(),
        ));
    }
    state.runtime.store.audit(
        "user",
        "debug.toggle",
        json!({"enabled": body.enabled}),
        "ok",
    )?;
    tracing::info!(target: "api.debug", enabled = body.enabled, "debug mode changed");
    Ok(Json(json!({"ok": true, "debug": logging::status()})))
}

#[derive(Deserialize)]
struct LogQuery {
    lines: Option<usize>,
}

async fn log_tail(Query(q): Query<LogQuery>) -> Json<Value> {
    let (file, lines) = logging::tail(q.lines.unwrap_or(500));
    Json(json!({
        "file": file.map(|p| p.to_string_lossy().to_string()),
        "lines": lines,
    }))
}

async fn root() -> Json<Value> {
    Json(json!({"name": "DaVinchi Predator Harness", "version": davinci_core::VERSION, "api": "loopback"}))
}

async fn health(State(state): State<AppState>) -> Json<Value> {
    Json(json!({
        "ok": true,
        "version": davinci_core::VERSION,
        "uptime_secs": state.started.elapsed().as_secs(),
        "workspace": state.runtime.app_config().workspace_root,
    }))
}

async fn state_view(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    let counts = state.runtime.store.counts()?;
    let usage = state.runtime.store.usage_summary()?;
    let gpu = davinci_core::windows::gpu_status().await;
    let memory = davinci_core::windows::memory_status().await;
    Ok(Json(json!({
        "counts": counts,
        "usage": usage,
        "gpu": gpu,
        "memory": memory,
        "active_tasks": state.orchestrator.active_tasks(),
        "connected_mcp": state.runtime.mcp.connected(),
        "voice_recording": state.voice.is_recording(),
        "scheduler": state.scheduler.list().unwrap_or_default(),
    })))
}

async fn get_config(State(state): State<AppState>) -> Json<Value> {
    let cfg = state.runtime.app_config();
    let mut v = serde_json::to_value(&cfg).unwrap_or(Value::Null);
    // The master API token must never travel to clients or UI dumps.
    if let Some(api) = v.get_mut("api").and_then(|a| a.as_object_mut()) {
        api.remove("token");
    }
    if let Some(providers) = v.get_mut("providers").and_then(|p| p.as_array_mut()) {
        for p in providers {
            if let Some(obj) = p.as_object_mut() {
                obj.remove("api_key_secret");
                if let Some(id) = obj.get("id").and_then(|i| i.as_str()) {
                    if let Ok(Some(masked)) = state.vault.masked(&format!("{id}_api_key")) {
                        obj.insert("api_key_masked".into(), Value::String(masked));
                    }
                }
            }
        }
    }
    Json(v)
}

async fn put_config(State(state): State<AppState>, Json(mut cfg): Json<AppConfig>) -> Result<Json<Value>, ApiError> {
    // GET /api/config never exposes the master token, so a read-modify-write
    // client omits it. Capture that BEFORE normalize(), which would otherwise
    // generate a fresh random token and lock every client out.
    let token_was_missing = cfg.api.token.trim().is_empty();
    cfg.normalize();
    let previous = state.runtime.app_config();
    if token_was_missing {
        cfg.api.token = previous.api.token.clone();
    }
    if cfg.api.port == 0 {
        cfg.api.port = previous.api.port;
    }
    if cfg.api.host.trim().is_empty() {
        cfg.api.host = previous.api.host.clone();
    }
    state.runtime.config.update(|c| *c = cfg.clone())?;
    state.runtime.reload().await?;
    Ok(Json(json!({"ok": true, "config": cfg})))
}

#[derive(Deserialize)]
struct GeneralConfigBody {
    workspace_root: Option<String>,
    language: Option<String>,
    full_fs_access: Option<bool>,
    context_files: Option<bool>,
    /// "fast" or "deep"; remembered for the next chat in the GUI.
    agent_mode: Option<String>,
}

async fn put_general_config(State(state): State<AppState>, Json(body): Json<GeneralConfigBody>) -> Result<Json<Value>, ApiError> {
    state.runtime.config.update(|c| {
        if let Some(w) = &body.workspace_root {
            if !w.trim().is_empty() {
                c.workspace_root = w.clone();
                if !c.permissions.allowed_roots.contains(w) {
                    c.permissions.allowed_roots.push(w.clone());
                }
            }
        }
        if let Some(l) = &body.language {
            c.ui.language = l.clone();
        }
        if let Some(full) = body.full_fs_access {
            c.permissions.full_fs_access = full;
        }
        if let Some(enabled) = body.context_files {
            c.context_files = enabled;
        }
        if let Some(mode) = body.agent_mode.as_deref() {
            if mode == "fast" || mode == "deep" {
                c.ui.agent_mode = mode.to_string();
            }
        }
    })?;
    // A new workspace means new AGENTS.md files; drop the mtime cache.
    if body.workspace_root.is_some() {
        state.runtime.context_files.invalidate();
    }
    state.runtime.reload().await?;
    if let Some(full) = body.full_fs_access {
        state.runtime.store.audit(
            "user",
            "permissions.full_fs_access",
            json!({"enabled": full}),
            "ok",
        )?;
    }
    let cfg = state.runtime.app_config();
    Ok(Json(json!({
        "ok": true,
        "workspace_root": cfg.workspace_root,
        "full_fs_access": cfg.permissions.full_fs_access,
        "allowed_roots": cfg.permissions.allowed_roots,
        "context_files": cfg.context_files,
        "agent_mode": cfg.ui.agent_mode,
    })))
}

#[derive(Deserialize)]
struct VoiceConfigBody {
    whisper_server_url: Option<String>,
    language: Option<String>,
    push_to_talk_hotkey: Option<String>,
    vad_threshold: Option<f32>,
    tts_enabled: Option<bool>,
}

async fn put_voice_config(State(state): State<AppState>, Json(body): Json<VoiceConfigBody>) -> Result<Json<Value>, ApiError> {
    state.runtime.config.update(|c| {
        if let Some(v) = &body.whisper_server_url { c.voice.whisper_server_url = v.clone(); }
        if let Some(v) = &body.language { c.voice.language = v.clone(); }
        if let Some(v) = &body.push_to_talk_hotkey { c.voice.push_to_talk_hotkey = v.clone(); }
        if let Some(v) = body.vad_threshold { c.voice.vad_threshold = v; }
        if let Some(v) = body.tts_enabled { c.voice.tts_enabled = v; }
    })?;
    Ok(Json(json!({"ok": true, "note":"voice settings apply after runtime restart"})))
}

#[derive(Deserialize)]
struct AutoApproveBody {
    enabled: bool,
}

/// Enable/disable global auto-approval. This is an explicit user decision:
/// turning it on resolves any approvals that are already pending so a task
/// cannot remain stuck behind a dialog that will never be shown again.
async fn set_auto_approve(
    State(state): State<AppState>,
    Json(body): Json<AutoApproveBody>,
) -> Result<Json<Value>, ApiError> {
    state.runtime.config.update(|c| {
        c.permissions.auto_approve_tools = body.enabled;
        // The user's "allow everything without asking" switch is also the
        // request for unrestricted disk access: one decision, one consequence.
        if body.enabled {
            c.permissions.full_fs_access = true;
        }
    })?;
    state.runtime.reload().await?;
    state.runtime.store.audit(
        "user",
        "permissions.auto_approve",
        json!({"enabled": body.enabled}),
        "ok",
    )?;

    let mut resolved_pending = 0usize;
    if body.enabled {
        let pending = state.runtime.store.pending_approvals()?;
        for approval in pending {
            if state
                .runtime
                .resolve_approval(&approval.id, true, true)
                .await
                .is_ok()
            {
                resolved_pending += 1;
            }
        }
    }

    Ok(Json(json!({
        "ok": true,
        "enabled": body.enabled,
        "full_fs_access": body.enabled || state.runtime.app_config().permissions.full_fs_access,
        "resolved_pending": resolved_pending,
    })))
}

async fn system_view() -> Json<Value> {
    Json(json!({
        "memory": davinci_core::windows::memory_status().await,
        "gpu": davinci_core::windows::gpu_status().await,
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "cpus": std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1),
    }))
}

async fn audit(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    Ok(Json(json!(state.runtime.store.list_audit(300)?)))
}

async fn list_sessions(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    Ok(Json(json!(state.runtime.store.list_sessions(false)?)))
}

#[derive(Deserialize)]
struct CreateSessionBody {
    title: Option<String>,
    agent_id: Option<String>,
}

async fn create_session(State(state): State<AppState>, Json(body): Json<CreateSessionBody>) -> Result<Json<Value>, ApiError> {
    let agent = body.agent_id.unwrap_or_else(|| state.runtime.app_config().agents.first().map(|a| a.id.clone()).unwrap_or_else(|| "orchestrator".into()));
    let s = Session::new(body.title.unwrap_or_else(|| "Новая сессия".into()), agent);
    state.runtime.store.create_session(&s)?;
    Ok(Json(json!(s)))
}

async fn get_session(State(state): State<AppState>, Path(id): Path<String>) -> Result<Json<Value>, ApiError> {
    let s = state.runtime.store.get_session(&id)?.ok_or_else(|| HarnessError::NotFound(id.clone()))?;
    let messages = state.runtime.store.list_messages(&id, 500)?;
    Ok(Json(json!({"session": s, "messages": messages})))
}

async fn delete_session(State(state): State<AppState>, Path(id): Path<String>) -> Result<Json<Value>, ApiError> {
    // The id is percent-decoded by the router, so "%2F" would otherwise let a
    // caller point the attachment cleanup (remove_dir_all) anywhere on disk.
    if id.is_empty()
        || id.len() > 128
        || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(ApiError(StatusCode::BAD_REQUEST, "invalid session id".into()));
    }
    if state.runtime.store.get_session(&id)?.is_none() {
        return Err(ApiError(StatusCode::NOT_FOUND, format!("session not found: {id}")));
    }
    // Stop background work first: a running task would recreate rows for the
    // deleted session on its next save.
    for task in state.runtime.store.list_tasks(1000)? {
        if task.session_id == id && !task.status.is_terminal() {
            state.runtime.cancel_task(&task.id);
        }
    }
    state.runtime.store.delete_session(&id)?;
    let attachments = PathBuf::from(&state.runtime.app_config().workspace_root)
        .join(".davinci")
        .join("attachments")
        .join(&id);
    let _ = std::fs::remove_dir_all(attachments);
    Ok(Json(json!({"ok": true})))
}

async fn session_messages(State(state): State<AppState>, Path(id): Path<String>) -> Result<Json<Value>, ApiError> {
    Ok(Json(json!(state.runtime.store.list_messages(&id, 500)?)))
}

/// Persisted runtime events of a session, used to rebuild the GUI action feed.
async fn session_events(State(state): State<AppState>, Path(id): Path<String>, Query(q): Query<EventsQuery>) -> Result<Json<Value>, ApiError> {
    let events = events_json(&state.runtime.store.list_session_events(&id, q.limit.unwrap_or(4000).min(10_000))?);
    Ok(Json(json!({"events": events})))
}

#[derive(Deserialize)]
struct SteerBody {
    message: String,
}

async fn steer_task(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<SteerBody>,
) -> Result<Json<Value>, ApiError> {
    if body.message.trim().is_empty() {
        return Err(ApiError(StatusCode::BAD_REQUEST, "message is empty".into()));
    }
    let task = state
        .runtime
        .store
        .get_task(&id)?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("task not found: {id}")))?;
    if task.status.is_terminal() {
        // Follow-up: the user sends another message after the task finished.
        // Starting it here keeps the same session and the same mode instead of
        // making the client decide between steer and chat.
        let follow = state
            .runtime
            .start_task_mode(
                Some(task.session_id.clone()),
                &task.agent_id,
                body.message.trim(),
                task.mode,
            )
            .await?;
        return Ok(Json(json!({
            "ok": true,
            "follow_up_task": follow.id,
            "pending": 0,
        })));
    }
    state.runtime.store.add_steering(&id, body.message.trim())?;
    let pending = state.runtime.store.pending_steering(&id)?;
    Ok(Json(json!({"ok": true, "pending": pending})))
}

#[derive(Deserialize)]
struct ForkBody {
    message_id: String,
    title: Option<String>,
    /// Summarize the part of the original branch that is left behind.
    #[serde(default)]
    summarize_tail: bool,
}

async fn fork_session(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<ForkBody>,
) -> Result<Json<Value>, ApiError> {
    let title = body
        .title
        .filter(|t| !t.trim().is_empty())
        .unwrap_or_else(|| "Ветка".to_string());
    let session = state
        .runtime
        .fork_session(&id, &body.message_id, &title, body.summarize_tail)
        .await?;
    Ok(Json(json!({"session": session})))
}

#[derive(Deserialize)]
struct HeadBody {
    /// Message that becomes the tip; null returns to the latest state.
    message_id: Option<String>,
}

async fn set_session_head(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<HeadBody>,
) -> Result<Json<Value>, ApiError> {
    state.runtime.store.set_head(&id, body.message_id.as_deref())?;
    let session = state
        .runtime
        .store
        .get_session(&id)?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("session not found: {id}")))?;
    Ok(Json(json!({"ok": true, "session": session})))
}

async fn compact_session(State(state): State<AppState>, Path(id): Path<String>) -> Result<Json<Value>, ApiError> {
    let compaction = state.runtime.compact_session(&id).await?;
    Ok(Json(json!({
        "ok": compaction.is_some(),
        "compaction": compaction,
    })))
}

async fn list_skills(State(state): State<AppState>) -> Json<Value> {
    let cfg = state.runtime.app_config();
    state
        .runtime
        .skills
        .ensure_fresh(std::path::Path::new(&cfg.workspace_root), &[], std::time::Duration::from_secs(30));
    let entries = state.runtime.skills.list();
    Json(json!({
        "skills": entries,
        "count": entries.len(),
    }))
}

/// Store chat attachments inside the workspace so the agent can read them with
/// its normal file tools even when it is limited to the workspace root.
async fn upload_attachments(
    State(state): State<AppState>,
    Path(id): Path<String>,
    mut multipart: Multipart,
) -> Result<Json<Value>, ApiError> {
    state
        .runtime
        .store
        .get_session(&id)?
        .ok_or_else(|| HarnessError::NotFound(id.clone()))?;

    let workspace = PathBuf::from(&state.runtime.app_config().workspace_root);
    let root = workspace.join(".davinci").join("attachments").join(&id);
    tokio::fs::create_dir_all(&root)
        .await
        .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, format!("attachments dir: {e}")))?;

    let mut saved = Vec::new();
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| ApiError(StatusCode::BAD_REQUEST, format!("multipart: {e}")))?
    {
        let original = field.file_name().unwrap_or("file").to_string();
        let mime = field
            .content_type()
            .map(|s| s.to_string())
            .filter(|s| !s.is_empty() && s != "application/octet-stream")
            .unwrap_or_else(|| mime_for_name(&original).to_string());
        let bytes = field
            .bytes()
            .await
            .map_err(|e| ApiError(StatusCode::BAD_REQUEST, format!("file body: {e}")))?;
        if bytes.len() > 64 * 1024 * 1024 {
            return Err(ApiError(StatusCode::PAYLOAD_TOO_LARGE, "file is larger than 64 MB".into()));
        }
        let safe = sanitize_file_name(&original);
        let stored_name = format!("{}_{}", &new_id().replace('-', "")[..10], safe);
        let path = root.join(&stored_name);
        tokio::fs::write(&path, &bytes)
            .await
            .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, format!("save file: {e}")))?;
        saved.push(json!({
            "name": original,
            "path": path.to_string_lossy(),
            "size": bytes.len(),
            "mime": mime,
        }));
        if saved.len() >= 10 {
            break;
        }
    }

    Ok(Json(json!({ "attachments": saved })))
}

fn sanitize_file_name(name: &str) -> String {
    let base = std::path::Path::new(name)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("file");
    let cleaned: String = base
        .chars()
        .map(|c| if c.is_alphanumeric() || matches!(c, '.' | '-' | '_' | ' ') { c } else { '_' })
        .collect();
    let trimmed = cleaned.trim_matches(|c| c == '.' || c == ' ').to_string();
    if trimmed.is_empty() { "file".into() } else { trimmed.chars().take(120).collect() }
}

fn mime_for_name(name: &str) -> &'static str {
    let ext = std::path::Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "svg" => "image/svg+xml",
        "pdf" => "application/pdf",
        "txt" | "log" => "text/plain",
        "md" => "text/markdown",
        "json" => "application/json",
        "csv" => "text/csv",
        "xml" => "application/xml",
        "zip" => "application/zip",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "mp4" => "video/mp4",
        "doc" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xls" => "application/vnd.ms-excel",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        _ => "application/octet-stream",
    }
}

#[derive(Deserialize)]
struct ChatBody {
    session_id: Option<String>,
    agent_id: Option<String>,
    message: String,
    /// "deep" (default) runs plan and verification, "fast" answers directly.
    mode: Option<String>,
}

async fn chat(State(state): State<AppState>, Json(body): Json<ChatBody>) -> Result<Json<Value>, ApiError> {
    if body.message.trim().is_empty() {
        return Err(ApiError(StatusCode::BAD_REQUEST, "message is empty".into()));
    }
    // An unknown agent used to fall back to the orchestrator silently, which
    // runs the request with wider tools than the caller asked for.
    if let Some(id) = &body.agent_id {
        if state.runtime.app_config().agent(id).is_none() {
            return Err(ApiError(StatusCode::NOT_FOUND, format!("agent not found: {id}")));
        }
    }
    let agent = body.agent_id.unwrap_or_else(|| "orchestrator".into());
    let mode = match body.mode.as_deref() {
        None | Some("") | Some("deep") => davinci_core::model::TaskMode::Deep,
        Some("fast") => davinci_core::model::TaskMode::Fast,
        Some(other) => {
            return Err(ApiError(
                StatusCode::BAD_REQUEST,
                format!("unknown mode {other}; use fast or deep"),
            ))
        }
    };
    let task = state
        .runtime
        .start_task_mode(body.session_id, &agent, &body.message, mode)
        .await?;
    Ok(Json(json!({"task": task})))
}

#[derive(Deserialize)]
struct StructuredBody {
    provider_id: Option<String>,
    model: Option<String>,
    system: Option<String>,
    prompt: String,
    schema: Value,
}

async fn structured(State(state): State<AppState>, Json(body): Json<StructuredBody>) -> Result<Json<Value>, ApiError> {
    let cfg = state.runtime.app_config();
    let provider_id = body.provider_id.unwrap_or(cfg.default_provider.clone());
    let model = body.model.or_else(|| cfg.provider(&provider_id).map(|p| p.model.clone())).unwrap_or_default();
    let system = body.system.unwrap_or_else(|| "Return only JSON matching the requested schema.".into());
    let v = state.runtime.structured_chat(&provider_id, &model, &system, &body.prompt, body.schema).await?;
    Ok(Json(v))
}

async fn list_tasks(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    Ok(Json(json!(state.runtime.store.list_tasks(300)?)))
}

async fn get_task(State(state): State<AppState>, Path(id): Path<String>) -> Result<Json<Value>, ApiError> {
    let task = state.runtime.store.get_task(&id)?.ok_or_else(|| HarnessError::NotFound(id.clone()))?;
    let messages = state.runtime.store.messages_for_task(&id)?;
    let events = events_json(&state.runtime.store.list_events(&id, 0, 2000)?);
    Ok(Json(json!({"task": task, "messages": messages, "events": events})))
}

async fn cancel_task(State(state): State<AppState>, Path(id): Path<String>) -> Result<Json<Value>, ApiError> {
    if state.runtime.store.get_task(&id)?.is_none() {
        return Err(ApiError(StatusCode::NOT_FOUND, format!("task not found: {id}")));
    }
    // A finished task is not an error: cancel is idempotent for known ids.
    let found = state.runtime.cancel_task(&id);
    Ok(Json(json!({"ok": true, "running_control_found": found})))
}

async fn pause_task(State(state): State<AppState>, Path(id): Path<String>) -> Result<Json<Value>, ApiError> {
    let found = state.runtime.pause_task(&id);
    if !found {
        return Err(ApiError(StatusCode::CONFLICT, "task is not running".into()));
    }
    Ok(Json(json!({"ok": true})))
}

async fn resume_task(State(state): State<AppState>, Path(id): Path<String>) -> Result<Json<Value>, ApiError> {
    Ok(Json(json!(state.runtime.resume_task(&id).await?)))
}

#[derive(Deserialize)]
struct EventsQuery {
    after: Option<i64>,
    limit: Option<usize>,
}

async fn task_events(State(state): State<AppState>, Path(id): Path<String>, Query(q): Query<EventsQuery>) -> Result<Json<Value>, ApiError> {
    let events = events_json(&state.runtime.store.list_events(
        &id,
        q.after.unwrap_or(0),
        q.limit.unwrap_or(2000).min(10_000),
    )?);
    Ok(Json(json!(events)))
}

async fn list_approvals(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    Ok(Json(json!(state.runtime.store.pending_approvals()?)))
}

#[derive(Deserialize)]
struct ApprovalBody {
    approved: bool,
    #[serde(default)]
    remember: bool,
}

async fn resolve_approval(State(state): State<AppState>, Path(id): Path<String>, Json(body): Json<ApprovalBody>) -> Result<Json<Value>, ApiError> {
    let task = state.runtime.resolve_approval(&id, body.approved, body.remember).await?;
    Ok(Json(json!(task)))
}

#[derive(Deserialize)]
struct EventsFilter {
    task_id: Option<String>,
    session_id: Option<String>,
}

async fn events(State(state): State<AppState>, Query(filter): Query<EventsFilter>) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let rx = state.runtime.events.subscribe();
    let stream = futures_util::stream::unfold((rx, filter), |(mut rx, filter)| async move {
        loop {
            match rx.recv().await {
                Ok(ev) => {
                    if let Some(t) = &filter.task_id {
                        if ev.task_id.as_deref() != Some(t.as_str()) {
                            continue;
                        }
                    }
                    if let Some(s) = &filter.session_id {
                        if ev.session_id.as_deref() != Some(s.as_str()) {
                            continue;
                        }
                    }
                    let data = serde_json::to_string(&ev).unwrap_or_default();
                    let event = Event::default().event(ev.kind.clone()).data(data);
                    return Some((Ok(event), (rx, filter)));
                }
                Err(broadcast::error::RecvError::Lagged(n)) => {
                    let event = Event::default().event("lagged").data(json!({"skipped": n}).to_string());
                    return Some((Ok(event), (rx, filter)));
                }
                Err(broadcast::error::RecvError::Closed) => return None,
            }
        }
    });
    Sse::new(stream).keep_alive(axum::response::sse::KeepAlive::default())
}

async fn list_agents(State(state): State<AppState>) -> Json<Value> {
    Json(json!(state.orchestrator.agents()))
}

async fn update_agent(State(state): State<AppState>, Path(id): Path<String>, Json(mut agent): Json<AgentProfile>) -> Result<Json<Value>, ApiError> {
    if agent.id != id {
        agent.id = id;
    }
    state.runtime.config.update(|c| {
        if let Some(existing) = c.agents.iter_mut().find(|a| a.id == agent.id) {
            *existing = agent.clone();
        } else {
            c.agents.push(agent.clone());
        }
    })?;
    state.runtime.reload().await?;
    Ok(Json(json!(agent)))
}

async fn list_providers(State(state): State<AppState>) -> Json<Value> {
    let cfg = state.runtime.app_config();
    let providers: Vec<Value> = cfg.providers.iter().map(|p| json!({
        "id": p.id, "name": p.name, "kind": p.kind, "base_url": p.base_url, "model": p.model,
        "context_window": p.context_window, "max_output_tokens": p.max_output_tokens,
        "stream": p.stream, "tool_calling": p.tool_calling, "has_key": p.api_key_secret.as_ref().map(|n| state.vault.get(n).ok().flatten().is_some()).unwrap_or(false),
    })).collect();
    Json(json!(providers))
}

async fn add_provider(State(state): State<AppState>, Json(p): Json<ProviderConfig>) -> Result<Json<Value>, ApiError> {
    state.runtime.config.update(|c| {
        c.providers.retain(|x| x.id != p.id);
        c.providers.push(p.clone());
    })?;
    state.runtime.reload().await?;
    Ok(Json(json!(p)))
}

async fn update_provider(State(state): State<AppState>, Path(id): Path<String>, Json(mut p): Json<ProviderConfig>) -> Result<Json<Value>, ApiError> {
    p.id = id;
    state.runtime.config.update(|c| {
        if let Some(existing) = c.providers.iter_mut().find(|x| x.id == p.id) {
            let secret = existing.api_key_secret.clone();
            *existing = p.clone();
            if existing.api_key_secret.is_none() {
                existing.api_key_secret = secret;
            }
        } else {
            c.providers.push(p.clone());
        }
    })?;
    state.runtime.reload().await?;
    Ok(Json(json!(p)))
}

#[derive(Deserialize)]
struct SecretBody {
    value: String,
}

async fn set_provider_secret(State(state): State<AppState>, Path(id): Path<String>, Json(body): Json<SecretBody>) -> Result<Json<Value>, ApiError> {
    if state.runtime.app_config().provider(&id).is_none() {
        return Err(ApiError(StatusCode::NOT_FOUND, format!("provider not found: {id}")));
    }
    if body.value.trim().is_empty() {
        return Err(ApiError(StatusCode::BAD_REQUEST, "secret value is empty".into()));
    }
    let key = format!("{id}_api_key");
    state.vault.set(&key, &body.value)?;
    state.runtime.config.update(|c| {
        if let Some(p) = c.providers.iter_mut().find(|p| p.id == id) {
            p.api_key_secret = Some(key.clone());
        }
    })?;
    state.runtime.reload().await?;
    Ok(Json(json!({"ok": true})))
}

async fn test_provider(State(state): State<AppState>, Path(id): Path<String>) -> Result<Json<Value>, ApiError> {
    let models = state.runtime.providers.list_models(&id).await?;
    Ok(Json(json!({"ok": true, "models": models})))
}

async fn provider_models(State(state): State<AppState>, Path(id): Path<String>) -> Result<Json<Value>, ApiError> {
    let models = state.runtime.providers.list_models(&id).await?;
    Ok(Json(json!(models)))
}

async fn list_tools(State(state): State<AppState>) -> Json<Value> {
    let cfg = state.runtime.app_config();
    let agent = cfg.agents.first().cloned().unwrap_or_else(|| AgentProfile::orchestrator(&cfg.default_provider, ""));
    let defs = state.runtime.tools.defs_for(&agent, &[]);
    Json(json!(defs))
}

async fn list_memory(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    Ok(Json(json!(state.runtime.memory.list(500)?)))
}

#[derive(Deserialize)]
struct SaveMemoryBody {
    kind: String,
    text: String,
    source: Option<String>,
    trust: Option<String>,
}

async fn save_memory(State(state): State<AppState>, Json(body): Json<SaveMemoryBody>) -> Result<Json<Value>, ApiError> {
    let trust = match body.trust.as_deref() {
        Some("trusted") => TrustLevel::Trusted,
        Some("validated") => TrustLevel::Validated,
        _ => TrustLevel::Candidate,
    };
    let rec = state.runtime.memory.save(&body.kind, &body.text, body.source.as_deref().unwrap_or("api"), trust)?;
    Ok(Json(json!(rec)))
}

#[derive(Deserialize)]
struct SearchMemoryBody {
    query: String,
    limit: Option<usize>,
}

async fn search_memory(State(state): State<AppState>, Json(body): Json<SearchMemoryBody>) -> Result<Json<Value>, ApiError> {
    Ok(Json(json!(state.runtime.memory.search(&body.query, body.limit.unwrap_or(10)).await?)))
}

async fn delete_memory(State(state): State<AppState>, Path(id): Path<String>) -> Result<Json<Value>, ApiError> {
    state.runtime.memory.delete(&id)?;
    Ok(Json(json!({"ok": true})))
}

#[derive(Deserialize)]
struct TrustBody {
    trust: String,
}

async fn set_memory_trust(State(state): State<AppState>, Path(id): Path<String>, Json(body): Json<TrustBody>) -> Result<Json<Value>, ApiError> {
    let trust = match body.trust.as_str() {
        "trusted" => TrustLevel::Trusted,
        "validated" => TrustLevel::Validated,
        _ => TrustLevel::Candidate,
    };
    state.runtime.memory.set_trust(&id, trust)?;
    Ok(Json(json!({"ok": true})))
}

async fn merge_memory(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    Ok(Json(json!({"removed": state.runtime.memory.merge_duplicates()?})))
}

async fn list_mcp(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    Ok(Json(json!({
        "servers": state.runtime.mcp.list_configs()?,
        "connected": state.runtime.mcp.connected(),
        "status": state.runtime.mcp.statuses(),
        "tools": state.runtime.mcp.tools(),
        "resources": state.runtime.mcp.resources(),
        "prompts": state.runtime.mcp.prompts(),
    })))
}

async fn add_mcp(State(state): State<AppState>, Json(mut cfg): Json<McpServerConfig>) -> Result<Json<Value>, ApiError> {
    // Validate before touching the database: a broken row used to survive and
    // then fail on every start with an opaque 500.
    let id = cfg.id.trim().to_string();
    if id.is_empty() {
        return Err(ApiError(StatusCode::BAD_REQUEST, "MCP server id is required".into()));
    }
    if id.len() > 64 || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.') {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "MCP server id may contain only letters, digits, '-', '_' and '.'".into(),
        ));
    }
    cfg.id = id;
    if cfg.name.trim().is_empty() {
        cfg.name = cfg.id.clone();
    }
    let transport = cfg.transport.trim().to_ascii_lowercase();
    cfg.transport = match transport.as_str() {
        "stdio" | "http" | "sse" | "streamable_http" | "streamable-http" => transport,
        _ => {
            return Err(ApiError(
                StatusCode::BAD_REQUEST,
                format!("unsupported MCP transport: {}", cfg.transport),
            ))
        }
    };
    if cfg.transport == "stdio" {
        if cfg.command.as_deref().unwrap_or("").trim().is_empty() {
            return Err(ApiError(StatusCode::BAD_REQUEST, "stdio server needs a command".into()));
        }
    } else {
        let url = cfg.url.as_deref().unwrap_or("").trim().to_string();
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            return Err(ApiError(
                StatusCode::BAD_REQUEST,
                "http/sse server needs an http(s) URL".into(),
            ));
        }
        cfg.url = Some(davinci_core::mcp::normalize_url(&url));
    }
    state.runtime.store.put_mcp_server(
        &cfg.id,
        &cfg.name,
        &cfg.transport,
        cfg.command.as_deref(),
        &json!(cfg.args),
        cfg.url.as_deref(),
        &json!(cfg.headers),
        &json!(cfg.env),
    )?;
    state.runtime.mcp.connect(cfg.clone()).await?;
    state.runtime.mcp.register_tools(&state.runtime.tools);
    Ok(Json(json!({
        "ok": true,
        "server": cfg,
        "status": state.runtime.mcp.status_for(&cfg.id),
        "tools": state.runtime.mcp.tools_for_server(&cfg.id),
    })))
}

async fn delete_mcp(State(state): State<AppState>, Path(id): Path<String>) -> Result<Json<Value>, ApiError> {
    state.runtime.mcp.disconnect(&id).await;
    state.runtime.store.delete_mcp_server(&id)?;
    Ok(Json(json!({"ok": true})))
}

async fn connect_mcp(State(state): State<AppState>, Path(id): Path<String>) -> Result<Json<Value>, ApiError> {
    let cfg = state.runtime.mcp.list_configs()?.into_iter().find(|c| c.id == id).ok_or_else(|| HarnessError::NotFound(id.clone()))?;
    state.runtime.mcp.connect(cfg).await?;
    state.runtime.mcp.register_tools(&state.runtime.tools);
    Ok(Json(json!({
        "ok": true,
        "status": state.runtime.mcp.status_for(&id),
        "tools": state.runtime.mcp.tools_for_server(&id),
    })))
}

async fn disconnect_mcp(State(state): State<AppState>, Path(id): Path<String>) -> Result<Json<Value>, ApiError> {
    state.runtime.mcp.disconnect(&id).await;
    Ok(Json(json!({"ok": true})))
}

async fn restart_mcp(State(state): State<AppState>, Path(id): Path<String>) -> Result<Json<Value>, ApiError> {
    state.runtime.mcp.restart(&id).await?;
    state.runtime.mcp.register_tools(&state.runtime.tools);
    Ok(Json(json!({"ok": true})))
}

async fn list_schedules(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    Ok(Json(json!(state.scheduler.list()?)))
}

#[derive(Deserialize)]
struct ScheduleBody {
    title: String,
    kind: String,
    expression: String,
    payload: Option<Value>,
}

async fn create_schedule(State(state): State<AppState>, Json(body): Json<ScheduleBody>) -> Result<Json<Value>, ApiError> {
    let s = state.scheduler.create(&body.title, &body.kind, &body.expression, body.payload.unwrap_or(json!({})))?;
    Ok(Json(json!(s)))
}

async fn delete_schedule(State(state): State<AppState>, Path(id): Path<String>) -> Result<Json<Value>, ApiError> {
    state.scheduler.delete(&id)?;
    Ok(Json(json!({"ok": true})))
}

#[derive(Deserialize)]
struct EnableBody {
    enabled: bool,
}

async fn enable_schedule(State(state): State<AppState>, Path(id): Path<String>, Json(body): Json<EnableBody>) -> Result<Json<Value>, ApiError> {
    state.scheduler.set_enabled(&id, body.enabled)?;
    Ok(Json(json!({"ok": true})))
}

async fn voice_status(State(state): State<AppState>) -> Json<Value> {
    Json(json!({
        "recording": state.voice.is_recording(),
        "elapsed_ms": state.voice.elapsed().map(|d| d.as_millis() as u64),
        "config": state.runtime.app_config().voice,
    }))
}

async fn voice_start(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    let max = state.runtime.app_config().voice.max_record_secs;
    state.voice.start(max)?;
    Ok(Json(json!({"ok": true, "max_secs": max})))
}

async fn voice_stop(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    let started = Instant::now();
    let captured = tokio::task::spawn_blocking(move || state.voice.stop())
        .await
        .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))??;
    let text = state.voice_engine.transcribe_samples(&captured.samples, captured.sample_rate).await?;
    Ok(Json(json!({"text": text, "latency_ms": started.elapsed().as_millis() as u64})))
}

async fn voice_transcribe(State(state): State<AppState>, mut multipart: Multipart) -> Result<Json<Value>, ApiError> {
    let mut data: Option<Vec<u8>> = None;
    while let Some(field) = multipart.next_field().await.map_err(|e| ApiError(StatusCode::BAD_REQUEST, e.to_string()))? {
        if field.name() == Some("file") {
            data = Some(field.bytes().await.map_err(|e| ApiError(StatusCode::BAD_REQUEST, e.to_string()))?.to_vec());
        }
    }
    let data = data.ok_or_else(|| ApiError(StatusCode::BAD_REQUEST, "file field is required".into()))?;
    let tmp = std::env::temp_dir().join(format!("davinci-upload-{}.wav", uuid::Uuid::new_v4().simple()));
    tokio::fs::write(&tmp, &data).await.map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let result = state.voice_engine.transcribe_file(&tmp).await;
    let _ = tokio::fs::remove_file(&tmp).await;
    Ok(Json(json!({"text": result?})))
}

#[derive(Deserialize)]
struct SpeakBody {
    text: String,
}

async fn voice_speak(State(state): State<AppState>, Json(body): Json<SpeakBody>) -> Result<Json<Value>, ApiError> {
    state.voice_engine.speak(&body.text).await?;
    Ok(Json(json!({"ok": true})))
}
fn events_json(events: &[(i64, davinci_core::model::TaskEvent)]) -> Vec<Value> {
    events
        .iter()
        .map(|(seq, e)| json!({
            "seq": seq,
            "id": e.id,
            "task_id": e.task_id,
            "session_id": e.session_id,
            "kind": e.kind,
            "data": e.data,
            "created_at": e.created_at,
        }))
        .collect()
}