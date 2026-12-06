# Tests

```mermaid
flowchart LR
    U["cargo test -p davinci-core --lib"] --> A["Agent loop tests"]
    A --> M["MCP stdio/http"]
    M --> S["tests/api_suite.mjs"]
    S --> L["scripts/smoke.ps1"]
```

| Команда | Что проверяет |
|---|---|
| `cargo test -p davinci-core --lib` | контекст, память, права, store, voice, DPAPI, junction |
| `cargo test -p davinci-core --test agent_loop` | tool call, verify, approval, cancel |
| `cargo test -p davinci-core --test mcp_stdio` | STDIO MCP |
| `cargo test -p davinci-core --test mcp_http` | Streamable HTTP MCP |
| `node tests/api_suite.mjs` | весь HTTP-контракт: авторизация, сессии, вложения, память, MCP, расписания, голос, провайдеры, конфиг, задачи, согласования, SSE, чат end-to-end |
| `scripts/smoke.ps1` | живой backend + Kibborg |

## api_suite.mjs

Прогоняет 100+ проверок против запущенного runtime, включая негативные сценарии:
401 без токена, 404 на неизвестные id, отказ в обходе каталога через `../`
в id сессии, лимит тела при загрузке вложений, редактирование секретов,
отсутствие мастер-токена в `/api/config`.

```powershell
node tests/api_suite.mjs                       # против локального backend
node tests/api_suite.mjs --no-llm              # без вызовов модели
node tests/api_suite.mjs --base http://127.0.0.1:8499 --token suitetoken
```

Suite создаёт и удаляет собственные сессии, память, MCP-серверы и расписания;
настройки (язык, авто-подтверждение) восстанавливает. Для изолированного
прогона удобно поднять второй инстанс на отдельном порту и временном
`data_dir`:

```powershell
.\target\debug\davinci.exe --config .\target\suite\config.json serve
```

Результаты: `docs/TEST_REPORT.md`.
