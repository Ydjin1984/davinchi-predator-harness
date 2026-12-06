use axum::extract::Json;
use axum::routing::post;
use axum::Router;
use davinci_core::events::EventBus;
use davinci_core::mcp::{McpManager, McpServerConfig};
use davinci_core::store::Store;
use davinci_core::tools::ToolRegistry;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::net::TcpListener;

async fn rpc(Json(body): Json<Value>) -> Json<Value> {
    let id = body.get("id").cloned().unwrap_or(Value::Null);
    let method = body.get("method").and_then(|m| m.as_str()).unwrap_or("");
    let result = match method {
        "initialize" => json!({"protocolVersion":"2025-06-18","capabilities":{"tools":{}},"serverInfo":{"name":"http-mock","version":"1"}}),
        "tools/list" => json!({"tools":[{"name":"upper","description":"Uppercase","inputSchema":{"type":"object","properties":{"text":{"type":"string"}}}}]}),
        "tools/call" => {
            let text = body.pointer("/params/arguments/text").and_then(|t| t.as_str()).unwrap_or("");
            json!({"content":[{"type":"text","text":text.to_uppercase()}],"isError":false})
        }
        "resources/list" => json!({"resources":[]}),
        "prompts/list" => json!({"prompts":[]}),
        _ => json!({}),
    };
    Json(json!({"jsonrpc":"2.0","id":id,"result":result}))
}

#[tokio::test]
async fn streamable_http_mcp_works() {
    let app = Router::new().route("/mcp", post(rpc));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap(); });

    let store = Store::open_in_memory().unwrap();
    let manager = Arc::new(McpManager::new(store, EventBus::default(), ToolRegistry::empty()));
    let cfg = McpServerConfig {
        id: "httpmock".into(), name: "HTTP Mock".into(), transport: "http".into(),
        command: None, args: vec![], url: Some(format!("http://{addr}/mcp")),
        headers: HashMap::new(), enabled: true, permission: "read_only".into(),
    };
    manager.connect(cfg).await.unwrap();
    assert_eq!(manager.tools().len(), 1);
    let result = manager.call("httpmock", "upper", json!({"text":"hello"})).await.unwrap();
    assert_eq!(result["content"][0]["text"].as_str().unwrap(), "HELLO");
}
