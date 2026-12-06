# Tests

```mermaid
flowchart LR
    U["cargo test -p davinci-core --lib"] --> A["Agent loop tests"]
    A --> M["MCP stdio/http"]
    M --> S["scripts/smoke.ps1"]
```

| Команда | Что проверяет |
|---|---|
| `cargo test -p davinci-core --lib` | контекст, память, права, store, voice, DPAPI |
| `cargo test -p davinci-core --test agent_loop` | tool call, verify, approval, cancel |
| `cargo test -p davinci-core --test mcp_stdio` | STDIO MCP |
| `cargo test -p davinci-core --test mcp_http` | Streamable HTTP MCP |
| `scripts/smoke.ps1` | живой backend + Kibborg |

Результаты: `docs/TEST_REPORT.md`.
