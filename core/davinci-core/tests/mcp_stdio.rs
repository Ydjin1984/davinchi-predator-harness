use davinci_core::events::EventBus;
use davinci_core::mcp::{McpManager, McpServerConfig};
use davinci_core::store::Store;
use davinci_core::tools::ToolRegistry;
use serde_json::json;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

const MOCK: &str = r#"
import readline from 'node:readline';
const rl = readline.createInterface({input: process.stdin});
function send(o){ process.stdout.write(JSON.stringify(o) + '\n'); }
rl.on('line', (line) => {
  let msg; try { msg = JSON.parse(line); } catch { return; }
  if (msg.method === 'initialize') {
    send({jsonrpc:'2.0', id: msg.id, result:{protocolVersion:'2025-06-18', capabilities:{tools:{},resources:{},prompts:{}}, serverInfo:{name:'mock', version:'1.0'}}});
  } else if (msg.method === 'notifications/initialized') {
  } else if (msg.method === 'tools/list') {
    const token = process.env.MCP_TEST_TOKEN || 'none';
    send({jsonrpc:'2.0', id: msg.id, result:{tools:[
      {name:'echo', description:'Echo text token=' + token, inputSchema:{type:'object',properties:{text:{type:'string'}},required:['text']}}
    ]}});
  } else if (msg.method === 'resources/list') {
    send({jsonrpc:'2.0', id: msg.id, result:{resources:[{uri:'mock://doc', name:'doc', mimeType:'text/plain'}]}});
  } else if (msg.method === 'prompts/list') {
    send({jsonrpc:'2.0', id: msg.id, result:{prompts:[{name:'hello', description:'hello prompt'}]}});
  } else if (msg.method === 'tools/call') {
    const text = msg.params?.arguments?.text ?? '';
    send({jsonrpc:'2.0', id: msg.id, result:{content:[{type:'text', text:'echo:' + text}], isError:false}});
  } else if (msg.id !== undefined) {
    send({jsonrpc:'2.0', id: msg.id, error:{code:-32601, message:'not found'}});
  }
});
"#;

fn base_config(command: String, args: Vec<String>) -> McpServerConfig {
    McpServerConfig {
        id: "mock".into(),
        name: "Mock".into(),
        transport: "stdio".into(),
        command: Some(command),
        args,
        url: None,
        headers: HashMap::new(),
        env: HashMap::new(),
        enabled: true,
        permission: "approval_required".into(),
    }
}

fn manager() -> Arc<McpManager> {
    let store = Store::open_in_memory().unwrap();
    Arc::new(McpManager::new(store, EventBus::default(), ToolRegistry::empty()))
}

#[tokio::test]
async fn stdio_mcp_lists_and_calls_tools() {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("mcp-mock.mjs");
    std::fs::write(&script, MOCK).unwrap();

    let manager = manager();
    let cfg = base_config("node".into(), vec![script.to_string_lossy().to_string()]);
    manager.connect(cfg).await.unwrap();
    let tools = manager.tools();
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0].name, "echo");
    assert_eq!(tools[0].exposed_name, "mcp__mock__echo");
    let result = manager.call("mock", "echo", json!({"text":"hi"})).await.unwrap();
    let text = result["content"][0]["text"].as_str().unwrap();
    assert_eq!(text, "echo:hi");
    assert!(manager.resources().get("mock").unwrap().len() == 1);
    assert!(manager.prompts().get("mock").unwrap().len() == 1);
    assert_eq!(manager.status_for("mock").unwrap().state, "connected");
    manager.disconnect("mock").await;
    tokio::time::sleep(Duration::from_millis(100)).await;
}

#[tokio::test]
async fn stdio_env_reaches_the_server() {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("mcp-mock.mjs");
    std::fs::write(&script, MOCK).unwrap();

    let manager = manager();
    let mut cfg = base_config("node".into(), vec![script.to_string_lossy().to_string()]);
    cfg.env.insert("MCP_TEST_TOKEN".into(), "s3cret-value".into());
    manager.connect(cfg).await.unwrap();
    let tools = manager.tools();
    assert_eq!(tools.len(), 1);
    assert!(
        tools[0].description.contains("s3cret-value"),
        "env was not passed to the server: {}",
        tools[0].description
    );
}

/// Windows package managers are .cmd shims: CreateProcess cannot run them
/// directly, so the transport must go through cmd.exe.
#[cfg(windows)]
#[tokio::test]
async fn stdio_runs_a_cmd_shim() {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("mcp-mock.mjs");
    std::fs::write(&script, MOCK).unwrap();
    let shim = dir.path().join("mock-server.cmd");
    std::fs::write(&shim, "@echo off\r\nnode \"%~dp0mcp-mock.mjs\"\r\n").unwrap();

    let manager = manager();
    let cfg = base_config(shim.to_string_lossy().to_string(), vec![]);
    manager.connect(cfg).await.unwrap();
    assert_eq!(manager.tools().len(), 1);
    let result = manager.call("mock", "echo", json!({"text":"via-cmd"})).await.unwrap();
    assert_eq!(result["content"][0]["text"].as_str().unwrap(), "echo:via-cmd");
}

#[tokio::test]
async fn unknown_command_reports_a_useful_error() {
    let manager = manager();
    let cfg = base_config("definitely-not-a-real-mcp-binary".into(), vec![]);
    let err = manager.connect(cfg).await.unwrap_err().to_string();
    assert!(err.contains("executable not found"), "unexpected error: {err}");
    assert_eq!(manager.status_for("mock").unwrap().state, "error");
}
