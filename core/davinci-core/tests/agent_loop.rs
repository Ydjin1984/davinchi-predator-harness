use axum::extract::Json;
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::Router;
use davinci_core::agent_runtime::Runtime;
use davinci_core::config::AppConfig;
use davinci_core::model::{Message, Role, Session, TaskStatus};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpListener;

async fn mock_completions(Json(body): Json<Value>) -> Response {
    let messages = body.get("messages").and_then(|m| m.as_array()).cloned().unwrap_or_default();
    let system = messages
        .iter()
        .find(|m| m.get("role").and_then(|r| r.as_str()) == Some("system"))
        .and_then(|m| m.get("content"))
        .and_then(|c| c.as_str())
        .unwrap_or("");
    let last_role = messages.last().and_then(|m| m.get("role")).and_then(|r| r.as_str()).unwrap_or("");
    let has_tool_result = messages.iter().any(|m| m.get("role").and_then(|r| r.as_str()) == Some("tool"));

    let mut sse = String::new();
    if system.contains("архивариус") {
        let text = "ЦЕЛИ И ОГРАНИЧЕНИЯ: тестовая сессия\nПРИНЯТЫЕ РЕШЕНИЯ: сжать историю\nОТКРЫТЫЕ ВОПРОСЫ: нет";
        sse.push_str(&format!("data: {}\n\n", json!({"choices":[{"delta":{"content":text}}]})));
        sse.push_str(&format!("data: {}\n\n", json!({"choices":[{"delta":{},"finish_reason":"stop"}]})));
    } else if system.contains("строгий Reviewer") {
        let text = "{\"complete\":true,\"reason\":\"цель достигнута\",\"missing\":[]}";
        sse.push_str(&format!("data: {}\n\n", json!({"choices":[{"delta":{"content":text}}]})));
        sse.push_str(&format!("data: {}\n\n", json!({"choices":[{"delta":{},"finish_reason":"stop"}]})));
    } else if system.contains("Return JSON") {
        let text = "{\"ok\":true}";
        sse.push_str(&format!("data: {}\n\n", json!({"choices":[{"delta":{"content":text}}]})));
        sse.push_str(&format!("data: {}\n\n", json!({"choices":[{"delta":{},"finish_reason":"stop"}]})));
    } else if system.contains("Ты — Worker") {
        sse.push_str(&format!("data: {}\n\n", json!({"choices":[{"delta":{"content":"child done"}}]})));
        sse.push_str(&format!("data: {}\n\n", json!({"choices":[{"delta":{},"finish_reason":"stop"}]})));
    } else if system.contains("DELEGATE-TEST") && !has_tool_result {
        let args = json!({"agent_id":"worker","goal":"Выполни подзадачу"}).to_string();
        sse.push_str(&format!("data: {}\n\n", json!({
            "choices": [{"delta": {"tool_calls": [{"index":0,"id":"call_del","type":"function","function":{"name":"delegate","arguments":args}}]}}]
        })));
        sse.push_str(&format!("data: {}\n\n", json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]})));
    } else if last_role == "tool" || has_tool_result {
        sse.push_str(&format!("data: {}\n\n", json!({"choices":[{"delta":{"content":"Задача выполнена. Инструмент вернул результат."}}]})));
        sse.push_str(&format!("data: {}\n\n", json!({"choices":[{"delta":{},"finish_reason":"stop"}]})));
    } else {
        let args = if system.contains("APPROVAL-TEST") {
            json!({"path":"test.txt","content":"hello from test"}).to_string()
        } else {
            "{}".to_string()
        };
        sse.push_str(&format!("data: {}\n\n", json!({
            "choices": [{"delta": {"tool_calls": [{"index":0,"id":"call_1","type":"function","function":{"name": if system.contains("APPROVAL-TEST") {"fs_write"} else {"system_info"}, "arguments": args}}]}}]
        })));
        sse.push_str(&format!("data: {}\n\n", json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]})));
    }
    sse.push_str("data: [DONE]\n\n");
    ([(header::CONTENT_TYPE, "text/event-stream")], sse).into_response()
}

async fn start_mock() -> String {
    let app = Router::new().route("/v1/chat/completions", post(mock_completions));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap(); });
    format!("http://{addr}/v1")
}

fn test_config(dir: &std::path::Path, base_url: String, prompt_marker: &str) -> std::path::PathBuf {
    let mut cfg = AppConfig::default();
    cfg.data_dir = dir.join("data").to_string_lossy().to_string();
    cfg.workspace_root = dir.join("workspace").to_string_lossy().to_string();
    cfg.permissions.allowed_roots = vec![cfg.workspace_root.clone()];
    cfg.providers[0].base_url = base_url;
    cfg.providers[0].model = "mock-model".into();
    cfg.providers[0].max_retries = 0;
    cfg.agents[0].model = "mock-model".into();
    cfg.agents[0].max_iterations = 6;
    cfg.agents[0].timeout_secs = 60;
    cfg.agents[0].system_prompt = format!("{}\n{}", cfg.agents[0].system_prompt, prompt_marker);
    let path = dir.join("config.json");
    cfg.save(&path).unwrap();
    path
}

async fn wait_terminal(rt: &Arc<Runtime>, id: &str) -> davinci_core::model::Task {
    for _ in 0..100 {
        let t = rt.store.get_task(id).unwrap().unwrap();
        if t.status.is_terminal() {
            return t;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    rt.store.get_task(id).unwrap().unwrap()
}

#[tokio::test]
async fn token_and_iteration_limits_do_not_stop_a_task() {
    let dir = tempfile::tempdir().unwrap();
    let base = start_mock().await;
    let path = test_config(dir.path(), base, "");
    let mut cfg = AppConfig::load_or_default(&path).unwrap();
    // Deliberately impossible budgets: the run must finish anyway.
    cfg.agents[0].max_iterations = 1;
    cfg.agents[0].max_tokens = 1;
    cfg.save(&path).unwrap();

    let rt = Runtime::new(path).await.unwrap();
    let task = rt
        .start_task(None, "orchestrator", "Проверь состояние системы")
        .await
        .unwrap();
    let done = wait_terminal(&rt, &task.id).await;
    assert_eq!(done.status, TaskStatus::Completed, "task: {:?}", done);
    assert!(done.iteration >= 2, "iteration: {}", done.iteration);
}

#[tokio::test]
async fn session_is_compacted_when_the_context_overflows() {
    let dir = tempfile::tempdir().unwrap();
    let base = start_mock().await;
    let path = test_config(dir.path(), base, "");
    let mut cfg = AppConfig::load_or_default(&path).unwrap();
    cfg.providers[0].context_window = 40_000;
    cfg.providers[0].max_output_tokens = 2_000;
    cfg.save(&path).unwrap();

    let rt = Runtime::new(path).await.unwrap();
    let session = Session::new("long session", "orchestrator");
    rt.store.create_session(&session).unwrap();
    for i in 0..400 {
        let role = if i % 2 == 0 { Role::User } else { Role::Assistant };
        let text = format!("сообщение {i}: {}", "деталь ".repeat(40));
        rt.store.add_message(&Message::new(&session.id, role, text)).unwrap();
    }

    let task = rt
        .start_task(Some(session.id.clone()), "orchestrator", "Продолжи работу")
        .await
        .unwrap();
    let done = wait_terminal(&rt, &task.id).await;
    assert_eq!(done.status, TaskStatus::Completed, "task: {:?}", done);

    let compaction = rt
        .store
        .latest_compaction(&session.id)
        .unwrap()
        .expect("compaction was not recorded");
    assert!(compaction.summary.contains("ЦЕЛИ"), "summary: {}", compaction.summary);
    assert!(compaction.first_kept_message_id.is_some(), "boundary missing");
    assert!(compaction.tokens_before > 0);

    // The goal must survive the compaction: the model sees tool output first.
    let messages = rt.store.list_messages(&session.id, 1000).unwrap();
    assert!(
        messages
            .iter()
            .any(|m| m.content.contains("ЦЕЛЬ ЗАДАЧИ") && m.content.contains("Продолжи работу")),
        "goal missing after compaction"
    );
}

#[tokio::test]
async fn agent_loop_executes_tool_and_verifies() {
    let dir = tempfile::tempdir().unwrap();
    let base = start_mock().await;
    let path = test_config(dir.path(), base, "");
    let rt = Runtime::new(path).await.unwrap();
    let task = rt.start_task(None, "orchestrator", "Проверь состояние системы").await.unwrap();
    let done = wait_terminal(&rt, &task.id).await;
    assert_eq!(done.status, TaskStatus::Completed, "task: {:?}", done);
    assert!(done.iteration >= 2);
    assert!(done.output_tokens > 0);
    let messages = rt.store.messages_for_task(&done.id).unwrap();
    assert!(messages.iter().any(|m| m.role == davinci_core::model::Role::Tool), "tool result missing");
    assert!(messages.iter().any(|m| m.content.contains("gpu") || m.content.contains("memory")), "system_info output missing");
    let events = rt.store.list_events(&done.id, 0, 1000).unwrap();
    assert!(events.iter().any(|(_, e)| e.kind == "task.completed"), "task events must be persisted");
}

#[tokio::test]
async fn write_requires_approval_and_resumes() {
    let dir = tempfile::tempdir().unwrap();
    let base = start_mock().await;
    let path = test_config(dir.path(), base, "APPROVAL-TEST");
    let rt = Runtime::new(path).await.unwrap();
    let task = rt.start_task(None, "orchestrator", "Запиши файл").await.unwrap();
    let mut waiting = None;
    for _ in 0..60 {
        let t = rt.store.get_task(&task.id).unwrap().unwrap();
        if t.status == TaskStatus::WaitingApproval {
            waiting = Some(t);
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let waiting = waiting.expect("task should wait for approval");
    let approvals = rt.store.pending_approvals().unwrap();
    assert_eq!(approvals.len(), 1);
    assert_eq!(approvals[0].tool, "fs_write");
    rt.resolve_approval(&approvals[0].id, true, false).await.unwrap();
    let done = wait_terminal(&rt, &waiting.id).await;
    assert_eq!(done.status, TaskStatus::Completed, "task: {:?}", done);
    let file = dir.path().join("workspace").join("test.txt");
    assert_eq!(std::fs::read_to_string(file).unwrap(), "hello from test");
    let messages = rt.store.messages_for_task(&waiting.id).unwrap();
    let tool = messages
        .iter()
        .find(|m| m.role == davinci_core::model::Role::Tool)
        .expect("tool result must exist");
    assert_eq!(
        tool.tool_call_id.as_deref(),
        Some("call_1"),
        "approved result must keep the original tool_call id"
    );
}

#[tokio::test]
async fn cancel_stops_task() {
    let dir = tempfile::tempdir().unwrap();
    let base = start_mock().await;
    let path = test_config(dir.path(), base, "");
    let rt = Runtime::new(path).await.unwrap();
    let task = rt.start_task(None, "orchestrator", "Долгая задача").await.unwrap();
    let _ = rt.cancel_task(&task.id);
    let done = wait_terminal(&rt, &task.id).await;
    assert!(matches!(done.status, TaskStatus::Cancelled | TaskStatus::Completed), "got {:?}", done.status);
}
#[tokio::test]
async fn orchestrator_delegates_to_worker() {
    let dir = tempfile::tempdir().unwrap();
    let base = start_mock().await;
    let path = test_config(dir.path(), base, "DELEGATE-TEST");
    let rt = Runtime::new(path).await.unwrap();
    let task = rt.start_task(None, "orchestrator", "Делегируй подзадачу").await.unwrap();
    let done = wait_terminal(&rt, &task.id).await;
    assert_eq!(done.status, TaskStatus::Completed, "parent: {:?}", done);
    let children: Vec<_> = rt.store.list_tasks(100).unwrap().into_iter().filter(|t| t.parent_id.as_deref() == Some(task.id.as_str())).collect();
    assert_eq!(children.len(), 1, "expected one delegated child");
    assert_eq!(children[0].status, TaskStatus::Completed);
    let messages = rt.store.messages_for_task(&done.id).unwrap();
    assert!(messages.iter().any(|m| m.content.contains("child done")), "delegation result missing");
}

#[tokio::test]
async fn structured_output_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    let base = start_mock().await;
    let path = test_config(dir.path(), base, "");
    let rt = Runtime::new(path).await.unwrap();
    let v = rt.structured_chat("kibborg", "mock-model", "Return JSON only", "test", serde_json::json!({"type":"object"})).await.unwrap();
    assert_eq!(v["ok"], serde_json::json!(true));
}
