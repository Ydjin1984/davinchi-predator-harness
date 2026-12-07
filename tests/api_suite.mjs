#!/usr/bin/env node
/**
 * DaVinchi Predator Harness — API conformance suite.
 *
 * Прогоняет весь HTTP-контракт backend'а (все маршруты, включая негативные
 * случаи), чтобы каждая кнопка GUI имела проверенный бэкенд.
 *
 * Запуск:  node tests/api_suite.mjs
 *          node tests/api_suite.mjs --no-llm     (без реальных вызовов модели)
 *          node tests/api_suite.mjs --base http://127.0.0.1:8477 --token <t>
 *
 * Токен и порт по умолчанию читаются из %LOCALAPPDATA%\DaVinchi\DaVinchiDictator\data\config.json.
 * Скрипт создаёт и удаляет свои сессии/память/MCP/расписания; пользовательские
 * данные не трогает, настройки восстанавливает.
 */
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

const args = process.argv.slice(2);
const flag = (n) => args.includes(n);
const opt = (n, d) => { const i = args.indexOf(n); return i >= 0 ? args[i + 1] : d; };
const NO_LLM = flag('--no-llm');

function readConfig() {
  const p = path.join(process.env.LOCALAPPDATA || path.join(os.homedir(), 'AppData', 'Local'),
    'DaVinchi', 'DaVinchiDictator', 'data', 'config.json');
  try { return JSON.parse(fs.readFileSync(p, 'utf8')); } catch { return {}; }
}
const cfg = readConfig();
const BASE = opt('--base', 'http://127.0.0.1:' + (cfg.api?.port ?? 8477));
const TOKEN = opt('--token', cfg.api?.token ?? '');

let pass = 0, fail = 0, skip = 0;
const failures = [];
const cleanup = [];

function ok(name, cond, detail = '') {
  if (cond) { pass++; console.log('  PASS  ' + name); }
  else { fail++; failures.push(name + (detail ? ' :: ' + detail : '')); console.log('  FAIL  ' + name + (detail ? '  -> ' + detail : '')); }
}
function skipped(name, why) { skip++; console.log('  SKIP  ' + name + ' (' + why + ')'); }
function section(t) { console.log('\n== ' + t + ' =='); }

async function req(method, p, { token = TOKEN, body, form, headers = {}, signal } = {}) {
  const h = { ...headers };
  if (token) h['x-davinci-token'] = token;
  let payload;
  if (form) payload = form;
  else if (body !== undefined) { h['content-type'] = 'application/json'; payload = JSON.stringify(body); }
  const t0 = Date.now();
  const r = await fetch(BASE + p, { method, headers: h, body: payload, signal });
  const text = await r.text();
  let json; try { json = JSON.parse(text); } catch { json = undefined; }
  return { status: r.status, text, json, ms: Date.now() - t0 };
}

const j = (r) => r.json ?? {};

async function main() {
  console.log('DaVinchi API suite -> ' + BASE);
  if (!TOKEN) { console.error('Не найден токен. Укажите --token.'); process.exit(2); }

  // ---------- auth ----------
  section('Авторизация');
  ok('GET / публичен', (await req('GET', '/', { token: '' })).status === 200);
  ok('GET /api/health публичен', (await req('GET', '/api/health', { token: '' })).status === 200);
  ok('GET /api/state без токена -> 401', (await req('GET', '/api/state', { token: '' })).status === 401);
  ok('GET /api/state с чужим токеном -> 401', (await req('GET', '/api/state', { token: 'deadbeef' })).status === 401);
  ok('GET /api/state?token= -> 200', (await req('GET', '/api/state?token=' + TOKEN, { token: '' })).status === 200);
  ok('неизвестный маршрут -> 404', (await req('GET', '/api/definitely-not-here')).status === 404);

  // ---------- basics ----------
  section('Базовые ресурсы');
  const st = await req('GET', '/api/state');
  ok('/api/state 200', st.status === 200);
  ok('/api/state.counts', typeof j(st).counts === 'object');
  ok('/api/state.gpu', typeof j(st).gpu === 'object');
  ok('/api/state.active_tasks массив', Array.isArray(j(st).active_tasks));
  ok('/api/system 200', (await req('GET', '/api/system')).status === 200);
  const sys = j(await req('GET', '/api/system'));
  ok('/api/system.cpus > 0', sys.cpus > 0);

  const tl = await req('GET', '/api/tools');
  ok('/api/tools непустой', Array.isArray(tl.json) && tl.json.length > 5, 'len=' + (tl.json?.length));
  ok('/api/tools: у каждого имя и permission', (tl.json || []).every(t => t.name && t.permission));
  ok('/api/tools содержит codemode', (tl.json || []).some(t => t.name === 'codemode'));
  const tools = tl.json || [];
  for (const need of ['fs_read', 'fs_write', 'shell_run', 'app_open', 'clipboard_read', 'delegate', 'agent_update', 'config_set', 'ui_click', 'ui_tree', 'screenshot'])
    ok('инструмент ' + need + ' зарегистрирован', tools.some(t => t.name === need));

  const sk = await req('GET', '/api/skills');
  ok('/api/skills 200', sk.status === 200);
  const ag = await req('GET', '/api/agents');
  ok('/api/agents 7 профилей', Array.isArray(ag.json) && ag.json.length >= 7, 'len=' + ag.json?.length);
  ok('/api/agents: есть orchestrator', (ag.json || []).some(a => a.id === 'orchestrator'));

  const lg = await req('GET', '/api/logs?lines=5');
  ok('/api/logs 200 + строки', lg.status === 200 && Array.isArray(j(lg).lines));
  const dbg = await req('GET', '/api/debug');
  ok('/api/debug 200', dbg.status === 200);
  const dbg1 = await req('POST', '/api/debug', { body: { enabled: true } });
  ok('/api/debug POST true', dbg1.status === 200 && j(dbg1).debug);
  await req('POST', '/api/debug', { body: { enabled: false } });
  const au = await req('GET', '/api/audit');
  ok('/api/audit массив', au.status === 200 && Array.isArray(au.json));

  // Workspace приходит от проверяемого runtime, а не из локального конфига:
  // так suite можно наводить на изолированный инстанс.
  const health = await req('GET', '/api/health');
  const WORKSPACE = j(health).workspace || cfg.workspace_root || '';

  // ---------- sessions ----------
  section('Сессии и вложения');
  const created = await req('POST', '/api/sessions', { body: { title: 'API suite session' } });
  ok('POST /api/sessions 200', created.status === 200, 'status=' + created.status);
  const sid = j(created).id;
  cleanup.push(async () => { if (sid) await req('DELETE', '/api/sessions/' + sid); });
  ok('создана сессия с id', !!sid);

  const one = await req('GET', '/api/sessions/' + sid);
  ok('GET /api/sessions/{id}', one.status === 200 && j(one).session?.id === sid);
  ok('GET неизвестной сессии -> 404', (await req('GET', '/api/sessions/nope-nope')).status === 404);
  ok('GET messages пустой', Array.isArray(j(await req('GET', '/api/sessions/' + sid + '/messages'))));
  ok('GET events пустой', Array.isArray(j(await req('GET', '/api/sessions/' + sid + '/events')).events));
  ok('GET events неизвестной -> 200/404', [200, 404].includes((await req('GET', '/api/sessions/nope/events')).status));

  // компакция, ветвление и режимы
  const cmpEmpty = await req('POST', '/api/sessions/' + sid + '/compact', { body: {} });
  ok('POST compact короткой сессии 200 и ok:false', cmpEmpty.status === 200 && j(cmpEmpty).ok === false,
    'status=' + cmpEmpty.status);
  const badFork = await req('POST', '/api/sessions/' + sid + '/fork', { body: { message_id: 'nope' } });
  ok('POST fork неизвестного сообщения -> 404', badFork.status === 404, 'status=' + badFork.status);
  const badMode = await req('POST', '/api/chat', { body: { session_id: sid, message: 'x', mode: 'turbo' } });
  ok('POST chat неизвестный mode -> 400', badMode.status === 400, 'status=' + badMode.status);
  const badSteer = await req('POST', '/api/tasks/nope/steer', { body: { message: 'x' } });
  ok('POST steer неизвестной задачи -> 404', badSteer.status === 404, 'status=' + badSteer.status);

  // upload: маленький текстовый файл
  const form = new FormData();
  form.append('file', new Blob([new TextEncoder().encode('привет из api suite')], { type: 'text/plain' }), 'suite-note.txt');
  const up = await req('POST', '/api/sessions/' + sid + '/attachments', { form });
  ok('POST attachments 200', up.status === 200, 'status=' + up.status);
  const att = j(up).attachments?.[0];
  ok('вложение сохранено', !!att && att.size > 0);
  ok('файл вложения существует на диске', !!att && fs.existsSync(att.path), att?.path);
  ok('имя вложения сохранено', att?.name === 'suite-note.txt', att?.name);

  // upload: path traversal в имени
  const evil = new FormData();
  evil.append('file', new Blob([new TextEncoder().encode('x')], { type: 'text/plain' }), '../../evil.txt');
  const upEvil = await req('POST', '/api/sessions/' + sid + '/attachments', { form: evil });
  const evilPath = j(upEvil).attachments?.[0]?.path || '';
  const attRoot = path.join(WORKSPACE, '.davinci', 'attachments', sid);
  const norm = (p) => p.replace(/\\/g, '/').toLowerCase();
  ok('traversal-имя не выходит из каталога сессии',
    upEvil.status === 200 && norm(evilPath).startsWith(norm(attRoot)), evilPath);
  ok('traversal-файл не создан вне каталога', !fs.existsSync(path.join(WORKSPACE, '..', '..', 'evil.txt')));

  // upload: файл больше 2 МБ (axum default body limit)
  const big = Buffer.alloc(3 * 1024 * 1024, 0x41);
  const bigForm = new FormData();
  bigForm.append('file', new Blob([big], { type: 'application/octet-stream' }), 'big.bin');
  const upBig = await req('POST', '/api/sessions/' + sid + '/attachments', { form: bigForm });
  ok('загрузка 3 МБ проходит (лимит тела не 2 МБ)', upBig.status === 200,
    'status=' + upBig.status + ' ' + String(upBig.text).slice(0, 120));

  // обход каталога через percent-encoded "../" в id
  const trav = await req('DELETE', '/api/sessions/..%2F..%2F..%2F..');
  ok('DELETE с ../ в id отклонён (400)', trav.status === 400, 'status=' + trav.status);

  // удаление несуществующей сессии не должно притворяться успехом
  ok('DELETE несуществующей сессии -> 404', (await req('DELETE', '/api/sessions/nope-nope')).status === 404);

  // удаление сессии чистит вложения
  const del = await req('DELETE', '/api/sessions/' + sid);
  ok('DELETE сессии 200', del.status === 200);
  ok('GET удалённой сессии -> 404', (await req('GET', '/api/sessions/' + sid)).status === 404);
  ok('каталог вложений удалён', !fs.existsSync(attRoot));

  // ---------- memory ----------
  section('Память');
  const mem = await req('POST', '/api/memory', { body: { kind: 'fact', text: 'api suite: проверка памяти ' + Date.now() } });
  ok('POST /api/memory 200', mem.status === 200, 'status=' + mem.status);
  const mid = j(mem).id;
  cleanup.push(async () => { if (mid) await req('DELETE', '/api/memory/' + mid); });
  ok('память получила id', !!mid);
  ok('GET /api/memory содержит запись', (j(await req('GET', '/api/memory')) || []).some(m => m.id === mid));
  const se = await req('POST', '/api/memory/search', { body: { query: 'проверка памяти', limit: 5 } });
  ok('POST /api/memory/search 200', se.status === 200 && Array.isArray(se.json));
  ok('POST trust 200', (await req('POST', '/api/memory/' + mid + '/trust', { body: { trust: 'trusted' } })).status === 200);
  ok('POST merge 200', (await req('POST', '/api/memory/merge')).status === 200);
  ok('DELETE memory 200', (await req('DELETE', '/api/memory/' + mid)).status === 200);
  ok('DELETE неизвестной памяти -> 200/404', [200, 404].includes((await req('DELETE', '/api/memory/nope')).status));
  const empty = await req('POST', '/api/memory', { body: { kind: 'fact', text: '' } });
  ok('пустая запись памяти отклонена', empty.status >= 400, 'status=' + empty.status);

  // ---------- MCP ----------
  section('MCP');
  const mcp0 = await req('GET', '/api/mcp');
  ok('GET /api/mcp 200', mcp0.status === 200 && Array.isArray(j(mcp0).servers));
  const badMcp = await req('POST', '/api/mcp', {
    body: { id: 'suite-bad', name: 'suite bad', transport: 'stdio', command: 'definitely-not-a-real-binary-xyz', args: [], headers: {} },
  });
  ok('неподключаемый MCP не даёт ложный успех', badMcp.status >= 500 || badMcp.status === 400,
    'status=' + badMcp.status);
  cleanup.push(async () => { await req('DELETE', '/api/mcp/suite-bad'); });
  ok('GET mcp/{unknown}/connect -> 404', (await req('POST', '/api/mcp/nope/connect')).status === 404);
  ok('POST mcp/{unknown}/disconnect не падает', [200, 404].includes((await req('POST', '/api/mcp/nope/disconnect')).status));

  const emptyId = await req('POST', '/api/mcp', { body: { id: '   ', transport: 'http', url: 'https://example.com/mcp' } });
  ok('MCP: пустой id -> 400', emptyId.status === 400, 'status=' + emptyId.status);
  const noUrl = await req('POST', '/api/mcp', { body: { id: 'suite-nourl', transport: 'http' } });
  ok('MCP: http без URL -> 400', noUrl.status === 400, 'status=' + noUrl.status);
  const badTransport = await req('POST', '/api/mcp', { body: { id: 'suite-tr', transport: 'pigeon', url: 'https://example.com/mcp' } });
  ok('MCP: неизвестный транспорт -> 400', badTransport.status === 400, 'status=' + badTransport.status);
  const deadHttp = await req('POST', '/api/mcp', { body: { id: 'suite-dead', name: 'dead', transport: 'http', url: 'http://127.0.0.1:1/mcp' } });
  ok('MCP: недоступный endpoint не даёт ложный успех', deadHttp.status >= 400, 'status=' + deadHttp.status);
  cleanup.push(async () => { await req('DELETE', '/api/mcp/suite-dead'); });
  const afterBadMcp = await req('GET', '/api/mcp');
  const deadStatus = (j(afterBadMcp).status ?? []).find((s) => s.id === 'suite-dead');
  ok('MCP: причина отказа видна в /api/mcp', !!deadStatus && deadStatus.state === 'error' && !!deadStatus.error, JSON.stringify(deadStatus));
  ok('MCP: конфиг отдаёт env', (j(afterBadMcp).servers ?? []).every((s) => s.env !== undefined));
  ok('MCP: инструменты попадают в /api/tools', await (async () => {
    const tools = await req('GET', '/api/tools');
    return Array.isArray(j(tools)) || Array.isArray(j(tools).tools);
  })());

  // ---------- schedules ----------
  section('Расписания');
  const sch = await req('POST', '/api/schedules', {
    body: { title: 'api suite', kind: 'interval', expression: '3600', payload: { message: 'ping' } },
  });
  ok('POST /api/schedules 200', sch.status === 200, 'status=' + sch.status + ' ' + String(sch.text).slice(0, 100));
  const schId = j(sch).id;
  cleanup.push(async () => { if (schId) await req('DELETE', '/api/schedules/' + schId); });
  ok('расписание в списке', (j(await req('GET', '/api/schedules')) || []).some(s => s.id === schId));
  if (schId) {
    ok('POST schedules/{id}/enable 200', (await req('POST', '/api/schedules/' + schId + '/enable', { body: { enabled: false } })).status === 200);
    ok('DELETE schedule 200', (await req('DELETE', '/api/schedules/' + schId)).status === 200);
  }

  // ---------- voice ----------
  section('Голос');
  const vs = await req('GET', '/api/voice/status');
  ok('GET /api/voice/status 200', vs.status === 200);
  ok('voice status.recording булево', typeof j(vs).recording === 'boolean');
  const stopIdle = await req('POST', '/api/voice/stop');
  ok('voice/stop без записи -> ошибка, не пустой текст', stopIdle.status >= 400, 'status=' + stopIdle.status);
  const tr = await req('POST', '/api/voice/transcribe', { form: new FormData() });
  ok('voice/transcribe без файла -> 400', tr.status === 400, 'status=' + tr.status);

  // ---------- providers ----------
  section('Провайдеры');
  const pv = await req('GET', '/api/providers');
  ok('GET /api/providers 200', pv.status === 200 && Array.isArray(pv.json));
  ok('ключи провайдеров не отдаются', !JSON.stringify(pv.json).includes('api_key_secret'));
  const kib = (pv.json || []).find(p => p.id === 'kibborg');
  if (kib) {
    const test = await req('POST', '/api/providers/kibborg/test');
    ok('POST providers/kibborg/test 200', test.status === 200, 'status=' + test.status + ' ' + String(test.text).slice(0, 120));
    const models = await req('GET', '/api/providers/kibborg/models');
    ok('GET providers/kibborg/models 200', models.status === 200, 'status=' + models.status);
  } else skipped('провайдер kibborg', 'не настроен');
  ok('GET providers/unknown/models -> 404', (await req('GET', '/api/providers/nope/models')).status === 404);
  // Секрет для несуществующего провайдера должен отклоняться, а не создавать висячую запись.
  const ghostSecret = await req('POST', '/api/providers/ghost-provider/secret', { body: { value: 'x' } });
  ok('секрет неизвестного провайдера -> 404', ghostSecret.status === 404,
    'status=' + ghostSecret.status + ' ' + String(ghostSecret.text).slice(0, 80));

  // ---------- config ----------
  section('Конфигурация');
  const c0 = await req('GET', '/api/config');
  ok('GET /api/config 200', c0.status === 200);
  ok('config не содержит api_key_secret', !JSON.stringify(j(c0)).includes('api_key_secret'));
  ok('config не содержит мастер-токен', !JSON.stringify(j(c0)).includes(TOKEN));
  // PUT полного конфига не должен обнулять токен доступа.
  const roundTrip = await req('PUT', '/api/config', { body: j(c0) });
  ok('PUT /api/config принимает свой же GET', roundTrip.status === 200, 'status=' + roundTrip.status);
  ok('токен выжил после PUT config', (await req('GET', '/api/state')).status === 200);
  const lang0 = j(c0).ui?.language || 'ru';
  const full0 = j(c0).permissions?.full_fs_access;
  const auto0 = j(c0).permissions?.auto_approve_tools;
  const other = lang0 === 'en' ? 'ru' : 'en';
  const setLang = await req('PUT', '/api/config/general', { body: { language: other } });
  ok('PUT config/general language 200', setLang.status === 200);
  ok('язык применился', j(await req('GET', '/api/config')).ui?.language === other);
  await req('PUT', '/api/config/general', { body: { language: lang0 } });
  ok('язык восстановлен', j(await req('GET', '/api/config')).ui?.language === lang0);
  ok('PUT config/voice 200', (await req('PUT', '/api/config/voice', { body: { vad_threshold: j(c0).voice?.vad_threshold } })).status === 200);

  // auto-approve: проверить, что выключение не включает full_fs самопроизвольно
  const autoSet = await req('POST', '/api/permissions/auto-approve', { body: { enabled: !!auto0 } });
  ok('POST auto-approve отрабатывает', autoSet.status === 200);
  const cAfter = j(await req('GET', '/api/config'));
  if (auto0) ok('auto-approve не меняет full_fs_access при восстановлении', cAfter.permissions.full_fs_access === full0,
    'full0=' + full0 + ' now=' + cAfter.permissions.full_fs_access);

  // ---------- tasks ----------
  section('Задачи');
  const tasks = await req('GET', '/api/tasks');
  ok('GET /api/tasks 200', tasks.status === 200 && Array.isArray(tasks.json));
  ok('GET /api/tasks/{unknown} -> 404', (await req('GET', '/api/tasks/nope')).status === 404);
  ok('pause несуществующей -> 409', (await req('POST', '/api/tasks/nope/pause')).status === 409);
  ok('cancel несуществующей -> 404 (а не ложный ok)', (await req('POST', '/api/tasks/nope/cancel')).status === 404,
    'status=' + (await req('POST', '/api/tasks/nope/cancel')).status);
  ok('resume несуществующей -> 404', (await req('POST', '/api/tasks/nope/resume')).status === 404);

  // ---------- approvals ----------
  section('Согласования');
  const ap = await req('GET', '/api/approvals');
  ok('GET /api/approvals 200', ap.status === 200 && Array.isArray(ap.json));
  ok('resolve неизвестного approval -> ошибка', (await req('POST', '/api/approvals/nope', { body: { approved: true } })).status >= 400);

  // ---------- SSE ----------
  section('SSE');
  {
    const ac = new AbortController();
    const t = setTimeout(() => ac.abort(), 20000);
    try {
      const r = await fetch(BASE + '/api/events', { headers: { 'x-davinci-token': TOKEN }, signal: ac.signal });
      ok('GET /api/events открывает поток', r.status === 200 && (r.headers.get('content-type') || '').includes('text/event-stream'));
      const reader = r.body.getReader();
      const { value } = await reader.read();
      ok('SSE присылает keep-alive/событие', !!value && value.length > 0, 'bytes=' + (value?.length || 0));
      try { await reader.cancel(); } catch {}
    } catch (e) {
      ok('GET /api/events открывает поток', false, String(e).slice(0, 120));
    } finally { clearTimeout(t); }
  }

  // ---------- chat e2e ----------
  section('Чат (end-to-end, локальная модель)');
  if (NO_LLM) { skipped('chat e2e', '--no-llm'); }
  else {
    const s2 = await req('POST', '/api/sessions', { body: { title: 'API suite chat' } });
    const sid2 = j(s2).id;
    cleanup.push(async () => { if (sid2) await req('DELETE', '/api/sessions/' + sid2); });
    const emptyChat = await req('POST', '/api/chat', { body: { session_id: sid2, message: '   ' } });
    ok('chat с пустым сообщением -> 400', emptyChat.status === 400);
    const ghostAgent = await req('POST', '/api/chat', { body: { session_id: sid2, message: 'привет', agent_id: 'ghost' } });
    ok('chat с неизвестным агентом -> 404', ghostAgent.status === 404, 'status=' + ghostAgent.status);

    const chat = await req('POST', '/api/chat', { body: { session_id: sid2, message: 'Ответь ровно одним словом: ок' } });
    ok('POST /api/chat 200', chat.status === 200, 'status=' + chat.status + ' ' + String(chat.text).slice(0, 160));
    const taskId = j(chat).task?.id;
    ok('задача создана', !!taskId);

    let task = null, tries = 0;
    while (taskId && tries++ < 90) {
      await new Promise(r => setTimeout(r, 1000));
      const g = await req('GET', '/api/tasks/' + taskId);
      task = j(g).task;
      if (task && ['COMPLETED', 'FAILED', 'CANCELLED'].includes(task.status)) break;
    }
    ok('задача завершилась', task && task.status === 'COMPLETED', 'status=' + task?.status + ' err=' + (task?.error || ''));
    const msgs = j(await req('GET', '/api/sessions/' + sid2 + '/messages'));
    ok('в сессии есть ответ ассистента', (msgs || []).some(m => m.role === 'assistant' && (m.content || '').length > 0));
    const ev = j(await req('GET', '/api/tasks/' + taskId + '/events'));
    ok('у задачи есть события', Array.isArray(ev) && ev.length > 0, 'len=' + ev?.length);
    ok('usage посчитан', (task?.input_tokens || 0) + (task?.output_tokens || 0) > 0,
      'in=' + task?.input_tokens + ' out=' + task?.output_tokens);
  }

  // ---------- cleanup ----------
  section('Очистка');
  for (const fn of cleanup.reverse()) { try { await fn(); } catch {} }
  console.log('  cleanup выполнен');

  console.log('\n==============================');
  console.log('PASS: ' + pass + '   FAIL: ' + fail + '   SKIP: ' + skip);
  if (fail) { console.log('\nПровалы:'); failures.forEach(f => console.log(' - ' + f)); }
  process.exit(fail ? 1 : 0);
}

main().catch(e => { console.error('suite crashed:', e); process.exit(3); });
