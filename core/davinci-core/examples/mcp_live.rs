//! Live check: connect the real Context7 MCP server and call a tool.
use davinci_core::events::EventBus;
use davinci_core::mcp::{McpManager, McpServerConfig};
use davinci_core::store::Store;
use davinci_core::tools::ToolRegistry;
use serde_json::json;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

#[tokio::main]
async fn main() {
    let store = Store::open_in_memory().unwrap();
    let manager = Arc::new(McpManager::new(store, EventBus::default(), ToolRegistry::empty()));
    // Deliberately use the retired endpoint: connect() must migrate it.
    let cfg = McpServerConfig {
        id: "context7".into(),
        name: "Context7 Documentation".into(),
        transport: "http".into(),
        command: None,
        args: vec![],
        url: Some("https://context7.com/api/mcp".into()),
        headers: HashMap::new(),
        env: HashMap::new(),
        enabled: true,
        permission: "read_only".into(),
    };
    let started = Instant::now();
    match manager.connect(cfg).await {
        Ok(()) => println!("connected in {:?}", started.elapsed()),
        Err(e) => {
            println!("CONNECT FAILED: {e}");
            std::process::exit(1);
        }
    }
    let tools = manager.tools();
    println!("tools: {}", tools.len());
    for t in &tools {
        println!("  {} - {}", t.exposed_name, t.description.chars().take(80).collect::<String>());
    }
    println!("status: {:?}", manager.status_for("context7"));

    let Some(tool) = tools.iter().find(|t| t.name == "resolve-library-id").cloned() else {
        println!("resolve-library-id is not advertised; skipping the call");
        return;
    };
    let started = Instant::now();
    let result = match manager
        .call("context7", &tool.name, json!({"libraryName": "serde", "query": "derive macros"}))
        .await
    {
        Ok(v) => v,
        Err(e) => {
            println!("CALL FAILED: {e}");
            std::process::exit(1);
        }
    };
    let text = result
        .get("content")
        .and_then(|c| c.as_array())
        .and_then(|a| a.first())
        .and_then(|i| i.get("text"))
        .and_then(|t| t.as_str())
        .unwrap_or("");
    println!("call finished in {:?}, isError={:?}, bytes={}", started.elapsed(), result.get("isError"), text.len());
    println!("--- preview ---");
    println!("{}", text.chars().take(1200).collect::<String>());
}
