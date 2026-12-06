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
    send({jsonrpc:'2.0', id: msg.id, result:{resources:[]}});
  } else if (msg.method === 'prompts/list') {
    send({jsonrpc:'2.0', id: msg.id, result:{prompts:[]}});
  } else if (msg.method === 'tools/call') {
    const text = msg.params?.arguments?.text ?? '';
    send({jsonrpc:'2.0', id: msg.id, result:{content:[{type:'text', text:'echo:' + text}], isError:false}});
  } else if (msg.id !== undefined) {
    send({jsonrpc:'2.0', id: msg.id, error:{code:-32601, message:'not found'}});
  }
});
