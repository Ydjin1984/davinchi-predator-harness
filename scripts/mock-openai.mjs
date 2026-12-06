import http from 'node:http';

const server = http.createServer((req, res) => {
  if (req.url === '/v1/models') {
    res.writeHead(200, {'content-type':'application/json'});
    res.end(JSON.stringify({data:[{id:'Kibborg_Flash_v5.7',owned_by:'local'},{id:'Kibborg_Auto',owned_by:'local'}]}));
    return;
  }
  if (req.url === '/v1/chat/completions' && req.method === 'POST') {
    let body = '';
    req.on('data', c => body += c);
    req.on('end', () => {
      let json = {};
      try { json = JSON.parse(body); } catch {}
      const messages = json.messages || [];
      const system = (messages.find(m => m.role === 'system')?.content || '');
      const hasTool = messages.some(m => m.role === 'tool');
      let text;
      if (system.includes('строгий Reviewer')) {
        text = JSON.stringify({complete:true, reason:'цель достигнута', missing:[]});
      } else if (hasTool) {
        text = 'Готово. Результат инструмента получен и проверен.';
      } else {
        text = 'Привет! Это локальная OpenAI-совместимая модель Kibborg. Runtime DaVinchi подключён, потоковая генерация работает.';
      }
      res.writeHead(200, {'content-type':'text/event-stream','cache-control':'no-cache','connection':'keep-alive'});
      for (const part of text.match(/.{1,8}/gs) || [text]) {
        res.write('data: ' + JSON.stringify({choices:[{delta:{content:part}}]}) + '\n\n');
      }
      res.write('data: ' + JSON.stringify({choices:[{delta:{},finish_reason:'stop'}], usage:{prompt_tokens:120,completion_tokens:24}}) + '\n\n');
      res.write('data: [DONE]\n\n');
      res.end();
    });
    return;
  }
  res.writeHead(404); res.end('not found');
});
server.listen(8083, '127.0.0.1', () => console.log('mock kibborg on 8083'));
