use davinci_core::events::EventBus;
use davinci_core::mcp::{McpManager, McpServerConfig};
use davinci_core::store::Store;
use serde_json::json;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

#[tokio::test]
async fn stdio_mcp_lists_and_calls_tools() {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("mcp-mock.mjs");
    std::fs::write(&script, r#"
import readline from 'node:readline';
const rl = readline.createInterface({input: process.stdin});
function send(o){ process.stdout.write(JSON.stringify(o) + '\n'); }
rl.on('line', (line) => {
  let msg; try { msg = JSON.parse(line); } catch { return; }
  if (msg.method === 'initialize') {
    send({jsonrpc:'2.0', id: msg.id, result:{protocolVersion:'2025-06-18', capabilities:{tools:{},resources:{},prompts:{}}, serverInfo:{name:'mock', version:'1.0'}}});
  } else if (msg.method === 'notifications/initialized') {
  } else if (msg.method === 'tools/list') {
    send({jsonrpc:'2.0', id: msg.id, result:{tools:[{name:'echo', description:'Echo text', inputSchema:{type:'object',properties:{text:{type:'string'}},required:['text']}}]}});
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
"#).unwrap();

    let store = Store::open_in_memory().unwrap();
    let events = EventBus::default();
    let manager = Arc::new(McpManager::new(store, events, davinci_core::tools::ToolRegistry::empty()));
    let cfg = McpServerConfig {
        id: "mock".into(), name: "Mock".into(), transport: "stdio".into(),
        command: Some("node".into()), args: vec![script.to_string_lossy().to_string()],
        url: None, headers: HashMap::new(), enabled: true, permission: "approval_required".into(),
    };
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
    manager.disconnect("mock").await;
    tokio::time::sleep(Duration::from_millis(100)).await;
}
