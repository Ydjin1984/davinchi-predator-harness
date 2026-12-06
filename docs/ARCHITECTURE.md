# Архитектура DaVinchi Predator Harness

> DaVinchi Predator Harness — самостоятельный нативный AI Harness для Windows 10/11 x64. Ядро — Rust, интерфейс — Avalonia UI, транспорт между ними — локальный HTTP API на loopback. Telegram и macOS не используются.

## 1. Обзор

```mermaid
flowchart LR
    GUI["Avalonia GUI<br/>чат, задачи, агенты"] -->|"HTTP + SSE<br/>127.0.0.1:8477"| API["Axum Local API"]
    CLI["davinci CLI"] --> API
    API --> RT["Agent Runtime<br/>plan / act / verify"]
    RT --> ORCH["Orchestrator<br/>делегирование"]
    RT --> CTX["Context Manager"]
    RT --> MEM["Memory Manager"]
    RT --> TOOLS["Tool Registry"]
    TOOLS --> WIN["Windows Integration"]
    TOOLS --> MCP["MCP Manager"]
    RT --> LLM["LLM Provider Manager"]
    LLM --> KB["Kibborg 8091"]
    LLM --> CLOUD["DeepSeek / OpenAI / Anthropic"]
    LLM --> LOCAL["Ollama / llama.cpp / LM Studio"]
    MEM --> DB[("SQLite<br/>FTS5 + embeddings")]
    API --> SCH["Scheduler"]
    API --> VOICE["Voice Engine<br/>WASAPI + Whisper"]
    RT --> EV["Event Bus<br/>broadcast + task_events"]
    EV --> GUI
```

### 1.1 Процессная модель

| Процесс | Назначение | Время жизни |
|---|---|---|
| `davinci.exe serve` | runtime, API, scheduler, MCP, голос | работает в фоне, переживает закрытие GUI |
| `DaVinchi.Desktop.exe` | Avalonia UI | можно свернуть в трей; при выходе из трея останавливает только запущенный им backend |
| `whisper-server.exe` | локальный STT | отдельный процесс, запускается пользователем/скриптом |
| MCP STDIO | дочерние процессы серверов | управляются MCP Manager |

GUI не содержит бизнес-логики агента: он вызывает `/api/chat`, `/api/tasks/*`, `/api/approvals/*` и подписывается на `/api/events`. Тот же runtime доступен из CLI.

## 2. Модули ядра

| Модуль | Файл | Ответственность |
|---|---|---|
| Agent Runtime | `core/agent-runtime` (модуль `agent_runtime.rs`) | цикл, лимиты, отмена, approvals, верификация |
| Orchestrator | `orchestrator.rs` | каталог агентов, активные задачи |
| LLM Providers | `llm/` | OpenAI-compatible и Anthropic, streaming, tools, embeddings |
| Context | `context.rs` | оценка токенов, компактизация, сохранение целей |
| Memory | `memory.rs` | FTS5, embeddings, trust lifecycle, redaction |
| Tools | `tools/` | реестр, JSON-схемы, встроенные инструменты |
| MCP | `mcp/` | STDIO, Streamable HTTP, SSE, tools/resources/prompts |
| Permissions | `permissions.rs` | режимы, allowlist путей/хостов, approvals |
| Scheduler | `scheduler.rs` | interval/daily/once, persisted next_run |
| Windows | `windows/` | clipboard, окна, screenshot, UIA, GPU/RAM |
| Voice | `voice.rs` | cpal capture, VAD, resample, WAV, whisper HTTP/CLI |
| Events | `events.rs` | broadcast + персистентные события задач |
| Store | `store.rs` | SQLite-схема и все репозитории |

## 3. Агентный цикл

```mermaid
stateDiagram-v2
    [*] --> CREATED
    CREATED --> PLANNING: spawn
    PLANNING --> RUNNING: план и первый запрос
    RUNNING --> RUNNING: tool call + результат
    RUNNING --> WAITING_APPROVAL: политика Ask
    WAITING_APPROVAL --> RUNNING: approval approved/denied
    RUNNING --> VERIFYING: финальный ответ
    VERIFYING --> RUNNING: проверка нашла пробелы
    VERIFYING --> COMPLETED: complete=true
    RUNNING --> PAUSED: pause
    PAUSED --> RUNNING: resume
    RUNNING --> BLOCKED: лимит/нет прогресса/проверка
    RUNNING --> FAILED: ошибка runtime/provider
    RUNNING --> CANCELLED: cancel
    COMPLETED --> [*]
    BLOCKED --> [*]
    FAILED --> [*]
    CANCELLED --> [*]
```

```mermaid
sequenceDiagram
    participant U as Пользователь
    participant G as GUI
    participant A as API
    participant R as Runtime
    participant P as LLM Provider
    participant T as Tool
    U->>G: сообщение
    G->>A: POST /api/chat
    A->>R: start_task
    R->>P: system + history + tools (stream)
    P-->>R: text deltas / tool_calls
    R->>T: permission check + execute
    T-->>R: ToolOutput
    R->>P: tool result, следующий шаг
    P-->>R: финальный ответ
    R->>P: verification JSON
    P-->>R: {"complete":true}
    R-->>A: task.completed
    A-->>G: SSE task.completed
    G-->>U: Markdown-ответ и метрики
```

### 3.1 Лимиты и защита от зацикливания

| Лимит | Значение по умолчанию | Поведение |
|---|---|---|
| Итерации | AgentProfile.max_iterations (24 у orchestrator) | `BLOCKED` |
| Время | AgentProfile.timeout_secs / deadline_at | `BLOCKED` |
| Токены | AgentProfile.max_tokens | `BLOCKED` |
| Повтор вызова | 3 одинаковых tool call | `BLOCKED` |
| Нет прогресса | 4 итерации | `BLOCKED` |
| Проверка | до 2 раундов | затем `BLOCKED` |
| Инструмент | 180 s | ошибка инструмента, не зависание |

## 4. Контекст

- Оценка токенов консервативная: кириллица ≈ 2.7 символа/токен, латиница ≈ 4, плюс слова и накладные расходы. Провайдерские `usage` всегда приоритетнее.
- При превышении 72% доступного окна старые сообщения сворачиваются в детерминированную сводку: цели пользователя, ключевые результаты, ошибки инструментов.
- Жёсткая обрезка сохраняет последнее сообщение пользователя; системный промпт и tool schemas учитываются отдельно.
- В API/SSE отдаётся `context.usage` с `total_tokens`, `budget`, `used_ratio`, `compacted`.
- 256K+ поддерживается через `ProviderConfig.context_window` (для Kibborg выставлено 262144).

## 5. Память

```mermaid
erDiagram
    MEMORY ||--o{ MEMORY_FTS : "индексируется"
    MEMORY {
        text id PK
        text kind
        text text
        text source
        text trust
        text created_at
        text updated_at
        int uses
        text embedding
    }
    MEMORY_FTS {
        text id
        text text
        text kind
    }
    TASKS ||--o{ MESSAGES : "содержит"
    SESSIONS ||--o{ TASKS : "объединяет"
    SESSIONS ||--o{ MESSAGES : "содержит"
    TASKS ||--o{ TASK_EVENTS : "журнал"
    TASKS ||--o{ APPROVALS : "запрашивает"
```

| Свойство | Реализация |
|---|---|
| Поиск | FTS5 (`unicode61`) + косинус по embeddings, RRF-слияние |
| Embeddings | OpenAI-compatible `/embeddings` через выбранного провайдера; при отсутствии — только FTS |
| Lifecycle | `candidate → validated → trusted` |
| Секреты | redaction `sk-`, `Bearer`, `password=`, hex-токены; запись только из секрета отклоняется |
| Источник | `source` у каждой записи |
| Дедупликация | нормализованный текст; `merge_duplicates` |
| Удаление | полное, вместе с FTS |

## 6. Инструменты и разрешения

| Режим | Смысл |
|---|---|
| `READ_ONLY` | чтение в allowlist |
| `WORKSPACE_WRITE` | запись в разрешённых корнях |
| `APPROVAL_REQUIRED` | действие ждёт подтверждения |
| `DENIED` | запрещено |

Проверка идёт до выполнения: путь нормализуется и должен лежать внутри `allowed_roots`; команды проверяются по deny-list; сеть — по `allowed_hosts`; системные действия всегда `Ask`. `ApprovalRequired` создаёт запись в `approvals` и переводит задачу в `WAITING_APPROVAL`. После решения API выполняет ровно отложенный вызов и продолжает цикл.

## 7. MCP

```mermaid
flowchart TD
    M["MCP Manager"] --> S["STDIO<br/>JSON-RPC по строкам"]
    M --> H["Streamable HTTP<br/>POST + JSON/SSE"]
    M --> E["Legacy SSE<br/>GET stream + POST endpoint"]
    S --> T["tools/list, tools/call"]
    H --> T
    E --> T
    M --> R["resources/list, resources/read"]
    M --> P["prompts/list, prompts/get"]
    T --> REG["Tool Registry<br/>mcp__server__tool"]
```

Каждый MCP-инструмент по умолчанию `APPROVAL_REQUIRED`; сервер можно перевести в `read_only`. При отключении/перезапуске прокси-инструменты удаляются из реестра.

## 8. Голос

```mermaid
sequenceDiagram
    participant K as Ctrl+Alt+Space
    participant G as GUI
    participant A as API
    participant V as VoiceSession
    participant W as Whisper server
    K->>G: key down
    G->>A: POST /api/voice/start
    A->>V: Recorder::start (WASAPI)
    K->>G: key up
    G->>A: POST /api/voice/stop
    A->>V: stop -> samples + rate
    V->>V: VAD + resample 16 kHz + WAV
    A->>W: POST /inference (multipart)
    W-->>A: {"text": "..."}
    A-->>G: текст, вставка в composer
```

## 9. Безопасность

- API слушает только `127.0.0.1`; токен в `config.json`, обязательный заголовок `x-davinci-token` (кроме `/api/health`).
- Секреты хранятся в SQLite только как DPAPI-шифртекст; в логах маскируются.
- Модель не получает ключи; ключ подставляет провайдерский слой.
- Внешние данные (файлы, веб, MCP) помечены как недоверенные в системном промпте; runtime не исполняет найденные инструкции.
- Опасные команды deny-list; shell и системные действия требуют approval.
- Аудит: `audit_log` + `task_events`.

## 10. Ограничения текущей реализации

- Полноценный sandbox уровня VM не воспроизводится: изоляция — allowlist путей, отдельные процессы, approvals; WSL2/Hyper-V опциональны.
- MCP SSE-транспорт реализован, но автоматический тест покрывает STDIO и Streamable HTTP.
- Markdown-рендерер GUI поддерживает заголовки, списки, таблицы, код и базовую подсветку; это не полноценный CommonMark.
- TTS опционален (SAPI), качество зависит от установленного голоса.
- Установщик/портативная сборка описаны в `docs/BUILD.md`; кодовая подпись не настроена.
