use axum::body::Body;
use axum::extract::Json;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::Router;
use davinci_core::events::EventBus;
use davinci_core::mcp::{McpManager, McpServerConfig};
use davinci_core::store::Store;
use davinci_core::tools::ToolRegistry;
use futures_util::stream;
use futures_util::StreamExt;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::convert::Infallible;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::net::TcpListener;

fn rpc_result(method: &str, body: &Value) -> Value {
    match method {
        "initialize" => json!({"protocolVersion":"2025-06-18","capabilities":{"tools":{}},"serverInfo":{"name":"http-mock","version":"1"}}),
        "tools/list" => json!({"tools":[{"name":"upper","description":"Uppercase","inputSchema":{"type":"object","properties":{"text":{"type":"string"}}}}]}),
        "tools/call" => {
            let text = body.pointer("/params/arguments/text").and_then(|t| t.as_str()).unwrap_or("");
            json!({"content":[{"type":"text","text":text.to_uppercase()}],"isError":false})
        }
        "resources/list" => json!({"resources":[]}),
        "prompts/list" => json!({"prompts":[]}),
        _ => json!({}),
    }
}

async fn rpc(Json(body): Json<Value>) -> Json<Value> {
    let id = body.get("id").cloned().unwrap_or(Value::Null);
    let method = body.get("method").and_then(|m| m.as_str()).unwrap_or("");
    Json(json!({"jsonrpc":"2.0","id":id,"result":rpc_result(method, &body)}))
}

#[allow(dead_code)]
/// A conforming Streamable HTTP server keeps the SSE stream open. The client
/// must read the reply out of the live stream instead of waiting for EOF.
/// This handler also enforces MCP-Protocol-Version on post-initialize calls.
async fn sse_rpc(headers: HeaderMap, Json(body): Json<Value>) -> Response {
    let id = body.get("id").cloned().unwrap_or(Value::Null);
    let method = body.get("method").and_then(|m| m.as_str()).unwrap_or("");
    if method != "initialize" && headers.get("mcp-protocol-version").is_none() {
        return (StatusCode::BAD_REQUEST, "missing MCP-Protocol-Version").into_response();
    }
    let payload = format!(
        "event: message\ndata: {}\n\n",
        json!({"jsonrpc":"2.0","id":id,"result":rpc_result(method, &body)})
    );
    let live = stream::once(async move { Ok::<_, Infallible>(payload) })
        .chain(stream::once(async {
            // Keep the connection open well past the test deadline: a client
            // that waits for EOF would hang here.
            tokio::time::sleep(Duration::from_secs(30)).await;
            Ok::<_, Infallible>(String::new())
        }));
    Response::builder()
        .status(StatusCode::OK)
        .header("content-type", "text/event-stream")
        .header("cache-control", "no-cache")
        .body(Body::from_stream(live))
        .unwrap()
}

fn http_config(addr: std::net::SocketAddr) -> McpServerConfig {
    McpServerConfig {
        id: "httpmock".into(),
        name: "HTTP Mock".into(),
        transport: "http".into(),
        command: None,
        args: vec![],
        url: Some(format!("http://{addr}/mcp")),
        headers: HashMap::new(),
        env: HashMap::new(),
        enabled: true,
        permission: "read_only".into(),
    }
}

fn manager() -> Arc<McpManager> {
    let store = Store::open_in_memory().unwrap();
    Arc::new(McpManager::new(store, EventBus::default(), ToolRegistry::empty()))
}

#[tokio::test]
async fn streamable_http_mcp_works() {
    let app = Router::new().route("/mcp", post(rpc));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap(); });

    let manager = manager();
    manager.connect(http_config(addr)).await.unwrap();
    assert_eq!(manager.tools().len(), 1);
    let result = manager.call("httpmock", "upper", json!({"text":"hello"})).await.unwrap();
    assert_eq!(result["content"][0]["text"].as_str().unwrap(), "HELLO");
}

/// Minimal chunked SSE server: one reply, then the connection stays open.
/// Used to prove the client reads the reply without waiting for EOF, without
/// depending on how an HTTP framework buffers its own response body.
async fn raw_sse_serve(listener: TcpListener) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    loop {
        let Ok((socket, _)) = listener.accept().await else { return };
        tokio::spawn(handle_sse_conn(socket));
    }
}

async fn handle_sse_conn(mut socket: tokio::net::TcpStream) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut buf = Vec::new();
    let mut tmp = [0u8; 8192];
    for _ in 0..4 {
        let (head, body) = loop {
            let n = match socket.read(&mut tmp).await { Ok(0) | Err(_) => return, Ok(n) => n };
            buf.extend_from_slice(&tmp[..n]);
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                let head = String::from_utf8_lossy(&buf[..pos]).to_string();
                let start = pos + 4;
                let len = head
                    .lines()
                    .find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap_or(0)))
                    .unwrap_or(0);
                while buf.len() < start + len {
                    let n = match socket.read(&mut tmp).await { Ok(0) | Err(_) => return, Ok(n) => n };
                    buf.extend_from_slice(&tmp[..n]);
                }
                let body = String::from_utf8_lossy(&buf[start..start + len]).to_string();
                buf.drain(..start + len);
                break (head, body);
            }
        };
        let value: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
        let id = value.get("id").cloned().unwrap_or(Value::Null);
        let method = value.get("method").and_then(|m| m.as_str()).unwrap_or("");
        if method != "initialize" && !head.to_ascii_lowercase().contains("mcp-protocol-version:") {
            let _ = socket.write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
            return;
        }
        if method.starts_with("notifications/") {
            let _ = socket.write_all(b"HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\n\r\n").await;
            continue;
        }
        let payload = format!(
            "event: message\ndata: {}\n\n",
            json!({"jsonrpc":"2.0","id":id,"result":rpc_result(method, &value)})
        );
        let mut out = String::from("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nTransfer-Encoding: chunked\r\n\r\n");
        out.push_str(&format!("{:x}\r\n{}\r\n", payload.len(), payload));
        if socket.write_all(out.as_bytes()).await.is_err() { return }
        let _ = socket.flush().await;
    }
    // Keep the socket open past the test deadline: a client that waits for
    // EOF hangs here instead of returning the reply.
    tokio::time::sleep(Duration::from_secs(30)).await;
}

#[tokio::test]
async fn sse_stream_is_read_without_waiting_for_close() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(raw_sse_serve(listener));

    let manager = manager();
    let started = Instant::now();
    manager.connect(http_config(addr)).await.unwrap();
    let elapsed = started.elapsed();
    assert!(
        elapsed < Duration::from_secs(10),
        "SSE transport waited for the stream to close ({elapsed:?}) instead of reading the reply"
    );
    assert_eq!(manager.tools().len(), 1);
    let result = manager.call("httpmock", "upper", json!({"text":"sse"})).await.unwrap();
    assert_eq!(result["content"][0]["text"].as_str().unwrap(), "SSE");
}

#[tokio::test]
async fn stale_context7_endpoint_is_migrated() {
    assert_eq!(
        davinci_core::mcp::normalize_url("https://context7.com/api/mcp/"),
        "https://mcp.context7.com/mcp"
    );
    assert_eq!(
        davinci_core::mcp::normalize_url("https://example.com/mcp"),
        "https://example.com/mcp"
    );
}

#[tokio::test]
async fn http_error_reports_the_url_problem() {
    let app = Router::new().route("/mcp", post(rpc));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap(); });

    let manager = manager();
    let mut cfg = http_config(addr);
    cfg.url = Some(format!("http://{addr}/nope"));
    let err = manager.connect(cfg).await.unwrap_err().to_string();
    assert!(err.contains("404"), "unexpected error: {err}");
    assert!(err.contains("no MCP endpoint"), "unexpected hint: {err}");
    assert_eq!(manager.status_for("httpmock").unwrap().state, "error");
}