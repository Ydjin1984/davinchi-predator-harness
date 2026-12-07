# Local API

> База: `http://127.0.0.1:8477`. Токен: `api.token` из `%LOCALAPPDATA%\davinchi\DaVinchiDictator\data\config.json`. Заголовок `x-davinci-token` обязателен для всех маршрутов, кроме `/api/health` и `/`.

```mermaid
sequenceDiagram
    participant C as Client
    participant A as API
    C->>A: GET /api/health (без токена)
    C->>A: GET /api/sessions (x-davinci-token)
    C->>A: POST /api/chat
    A-->>C: {task}
    C->>A: GET /api/events (SSE)
    A-->>C: message.delta / tool.started / task.completed
```

## 1. Основные маршруты

| Метод | Путь | Назначение |
|---|---|---|
| GET | `/api/health` | версия, uptime, workspace |
| GET | `/api/state` | counts, usage, GPU, RAM, активные задачи |
| GET/PUT | `/api/config` | конфигурация (секреты не отдаются) |
| PUT | `/api/config/general` | workspace, язык |
| PUT | `/api/config/voice` | whisper URL, язык, PTT |
| GET/POST | `/api/sessions` | список/создание сессий |
| GET/DELETE | `/api/sessions/{id}` | сессия + сообщения / удаление |
| GET | `/api/sessions/{id}/messages` | история |
| POST | `/api/chat` | запуск задачи |
| POST | `/api/structured` | JSON-schema ответ |
| GET | `/api/tasks` | список задач |
| GET | `/api/tasks/{id}` | задача + сообщения + события |
| POST | `/api/tasks/{id}/cancel` | отмена |
| POST | `/api/tasks/{id}/pause` | пауза |
| POST | `/api/tasks/{id}/resume` | продолжение |
| GET | `/api/tasks/{id}/events` | журнал событий |
| GET | `/api/approvals` | ожидающие подтверждения |
| POST | `/api/approvals/{id}` | `{approved, remember}` |
| GET | `/api/events` | SSE-поток |
| GET | `/api/agents` | профили агентов |
| PUT | `/api/agents/{id}` | обновление профиля |
| GET/POST | `/api/providers` | список/добавление |
| PUT | `/api/providers/{id}` | обновление |
| POST | `/api/providers/{id}/secret` | DPAPI-ключ |
| POST | `/api/providers/{id}/test` | список моделей |
| GET | `/api/tools` | JSON-схемы и permissions |
| GET/POST | `/api/memory` | список/добавление |
| POST | `/api/memory/search` | FTS+vector |
| POST | `/api/memory/merge` | дедупликация |
| DELETE | `/api/memory/{id}` | удаление |
| POST | `/api/memory/{id}/trust` | trust level |
| GET/POST | `/api/mcp` | серверы/добавление |
| POST | `/api/mcp/{id}/connect` | подключение |
| POST | `/api/mcp/{id}/disconnect` | отключение |
| POST | `/api/mcp/{id}/restart` | перезапуск |
| DELETE | `/api/mcp/{id}` | удаление |
| GET/POST | `/api/schedules` | расписания |
| POST | `/api/voice/start` | старт записи |
| POST | `/api/voice/stop` | стоп + STT |
| POST | `/api/voice/transcribe` | multipart WAV |
| POST | `/api/voice/speak` | SAPI TTS |
| GET | `/api/audit` | аудит |

### MCP

`GET /api/mcp` отдаёт конфигурации (`servers`, включая `env`), состояние
каждого сервера (`status`: `connected` / `error` / `connecting` /
`disconnected`, число инструментов и текст ошибки), `connected`, `tools`,
`resources` и `prompts`. `POST /api/mcp` валидирует конфигурацию (id,
транспорт, команда для stdio, http(s)-URL для http/sse) и возвращает
`400` с объяснением. Недоступный сервер даёт `502` и запись `error` в
`status` — ложного успеха нет. Устаревший адрес Context7
(`context7.com/api/mcp`) автоматически заменяется на `https://mcp.context7.com/mcp`.
MCP-инструменты доступны агенту как `mcp__<server>__<tool>` и видны в `/api/tools`.

## 2. Пример

```powershell
$cfg = Get-Content "$env:LOCALAPPDATA\davinchi\DaVinchiDictator\data\config.json" -Raw | ConvertFrom-Json
$h = @{ 'x-davinci-token' = $cfg.api.token; 'content-type' = 'application/json' }
$body = @{ agent_id='orchestrator'; message='Проверь систему' } | ConvertTo-Json
Invoke-RestMethod -Uri 'http://127.0.0.1:8477/api/chat' -Method POST -Headers $h -Body $body
```

## 3. SSE-события

| kind | data |
|---|---|
| `message.delta` | `{delta, kind:"text"|"reasoning"}` |
| `message.completed` | `{message_id, content, tool_calls}` |
| `tool.started` | `{tool, arguments, call_id}` |
| `tool.finished` | `{tool, output, is_error, latency_ms, call_id}` |
| `task.plan` | `{plan, current_step}` |
| `task.usage` | `{input_tokens, output_tokens, ttft_ms, tokens_per_sec}` |
| `context.usage` | `{report}` |
| `approval.requested` | `{approval_id, tool, arguments, reason}` |
| `task.completed/failed/blocked/cancelled` | итог/причина |

## 4. Безопасность

- Только loopback.
- Токен не логируется.
- MCP и shell по умолчанию approval.
- Секреты в ответах маскируются.
