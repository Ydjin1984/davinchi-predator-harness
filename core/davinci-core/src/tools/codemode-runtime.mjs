import fs from 'node:fs';

const scriptPath = process.argv[2];
const script = fs.readFileSync(scriptPath, 'utf8');

const output = [];
const consoleLines = [];
const store = new Map();
let seq = 0;

function readLine() {
  const byte = Buffer.alloc(1);
  let line = '';
  for (;;) {
    let read;
    try {
      read = fs.readSync(0, byte, 0, 1, null);
    } catch (error) {
      if (error && error.code === 'EAGAIN') continue;
      throw error;
    }
    if (read === 0) return null;
    const ch = byte.toString('utf8');
    if (ch === '\n') return line;
    line += ch;
  }
}

function callTool(name, args) {
  const id = ++seq;
  process.stdout.write(JSON.stringify({ id, call: name, args: args ?? {} }) + '\n');
  const line = readLine();
  if (line === null) throw new Error('harness closed the channel');
  const reply = JSON.parse(line);
  if (!reply.ok) throw new Error(reply.content || ('tool ' + name + ' failed'));
  return reply.content;
}

const tools = new Proxy({}, {
  get: (_target, name) => (args) => callTool(String(name), args ?? {}),
});

const text = (value) => {
  output.push(typeof value === 'string' ? value : JSON.stringify(value));
};

const makeConsole = (level) => (...args) => {
  consoleLines.push(level + ': ' + args.map((a) => (typeof a === 'string' ? a : JSON.stringify(a))).join(' '));
};
const consoleProxy = {
  log: makeConsole('log'),
  info: makeConsole('info'),
  warn: makeConsole('warn'),
  error: makeConsole('error'),
  debug: makeConsole('debug'),
};

const storeSet = (key, value) => { store.set(String(key), value); };
const storeGet = (key) => store.get(String(key));

(async () => {
  try {
    const wrapped = 'return (async () => {\n' + script + '\n})();';
    const fn = new Function('tools', 'text', 'console', 'store', 'load', wrapped);
    const result = await fn(tools, text, consoleProxy, storeSet, storeGet);
    if (result !== undefined) text(result);
    process.stdout.write(JSON.stringify({ done: true, output, console: consoleLines }) + '\n');
  } catch (error) {
    process.stdout.write(JSON.stringify({
      done: true,
      error: String(error && error.stack ? error.stack : error),
      output,
      console: consoleLines,
    }) + '\n');
  }
})();
