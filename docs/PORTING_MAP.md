# Карта портирования

> Сопоставление фактических механизмов Telegram Dictator и реализации DaVinchi Predator Harness. «Портировано» означает реально работающий код и проверку, а не наличие файла.

## 1. Общая карта

```mermaid
flowchart LR
    subgraph Origin["Telegram Dictator"]
        O1["Swift host"]
        O2["Hermes VM"]
        O3["Telegram transport"]
        O4["Hindsight 8888"]
        O5["Whisper VM"]
        O6["Mac MCP"]
    end
    subgraph Windows["DaVinchi Predator Harness"]
        W1["Rust runtime"]
        W2["Avalonia GUI"]
        W3["Axum loopback API"]
        W4["SQLite FTS + embeddings"]
        W5["whisper.cpp server"]
        W6["MCP client"]
    end
    O1 -->|"переосмыслено"| W1
    O2 -->|"заменено"| W1
    O3 -->|"исключено"| W2
    O4 -->|"заменено"| W4
    O5 -->|"заменено"| W5
    O6 -->|"расширено"| W6
```

## 2. Функциональное соответствие

| Функция оригинала | Фактическая реализация оригинала | Реализация Windows | Статус |
|---|---|---|---|
| Агентный цикл | Hermes Agent в Debian VM | Rust `agent_runtime.rs`: plan → tool → observe → verify | Работает, интеграционные тесты |
| Планирование | Hermes + `plan` команды | `plan_update` tool + PlanStep | Работает |
| Streaming | SSE от Hermes через proxy | SSE OpenAI/Anthropic → broadcast → GUI | Работает на Kibborg 8091 |
| Tool calling | Hermes tools + MCP | Tool Registry, JSON Schema, OpenAI/Anthropic tools | Работает |
| Ограничения | Hermes/фоновые лимиты | iterations/time/tokens/no-progress/duplicate | Работает |
| Отмена | `AgentLink.stopRun` | CancellationToken + `/cancel` | Работает, тест |
| Пауза/продолжение | фоновые задачи/сессии | `PAUSED`, `/pause`, `/resume` | Работает |
| Восстановление после рестарта | сохранение task state | задачи `PAUSED` + `/resume` | Работает |
| Делегирование | max 5, depth 4 | `delegate` + `join_all`, те же лимиты | Работает |
| Approvals | Mac confirmation + Always | Permission Manager + approvals + approve/deny | Работает, тест |
| LLM провайдеры | OpenRouter + ChatGPT | OpenAI-compatible, Anthropic, Ollama, llama.cpp, LM Studio, custom | Работает; Anthropic не проверен без ключа |
| Модель на агента | выбор модели | `AgentProfile.provider_id/model` | Работает |
| Контекст | Hermes context | токен-оценка, компактизация, summary | Работает, тест |
| Память | Hindsight + UserMemory | SQLite FTS5 + embeddings + trust | Работает, тест |
| MCP STDIO | MacMCP строки JSON | `StdioTransport` | Работает, тест |
| MCP HTTP | MCPRemote | `StreamableHttpTransport` | Работает, тест |
| MCP SSE | совместимость | `SseTransport` | Реализовано, нет автотеста |
| MCP resources/prompts | частично | list/read/get | Работает |
| Голос | AVFoundation + Whisper VM | cpal WASAPI + VAD + whisper.cpp | Русский WAV распознан |
| Push-to-talk | глобальный shortcut | Ctrl+Alt+Space polling | Работает |
| TTS | нет в оригинале | SAPI, опционально | Опционально |
| GUI | AppKit/Telegram | Avalonia, 11 разделов | Работает |
| Фоновый режим | menu bar | tray + backend process | Работает |
| Windows tools | macOS accessibility/AppleScript | clipboard, windows, screenshot, UIA, app_open | Работает |
| Планировщик | automations/timers | interval/daily/once | Реализовано |
| Локальный API | agent API 8642 | Axum 8477 + token | Работает |
| Секреты | Keychain | DPAPI | Работает, тест |
| Аудит | journal.log | audit_log + task_events | Работает |
| Telegram | нативный транспорт | отсутствует | Исключено |
| macOS VM | Virtualization | отсутствует | Исключено |

## 3. Что не переносилось

| Компонент | Причина |
|---|---|
| Telegram actions/catalog | нет Telegram, иная модель угроз |
| Loom widgets | завязаны на Telegram UI |
| AppleScript/Xcode MCP | macOS-only |
| Keychain/vsock/code signing | заменены DPAPI/HTTP/loopback |
| Hermes Python package | заменён нативным runtime; зависимость не нужна |
| Hindsight Python | заменён SQLite-памятью; интеграция возможна позже |

## 4. Решения, которые сохранены

1. **Ключ модели не попадает в агентский контекст** — провайдерский слой подставляет его на границе HTTP.
2. **Инструменты — это политика, а не просто функции** — у каждого есть permission и approval.
3. **Задача — это состояние, а не один запрос** — persisted task, план, события, лимиты.
4. **Память не должна содержать секреты** — redaction и запрет записи.
5. **MCP — внешний код** — по умолчанию approval, отдельный процесс.
6. **Фоновое выполнение** — runtime живёт отдельно от GUI.

## 5. Отклонения от ТЗ

| Пункт ТЗ | Фактическое решение | Причина |
|---|---|---|
| Base URL 8083 | по умолчанию 8091 | 8083 требует ключ; 8091 — локальный ingress, проверен |
| C# Avalonia | Avalonia 12 / .NET 10 | актуальный стек; target `net10.0` |
| WSL2/Hyper-V | не обязательны | базовая функциональность нативная |
| faster-whisper | whisper.cpp | уже установленный GPU-сервер, меньше зависимостей |
| Полный sandbox | allowlist + approvals + отдельные процессы | VM-изоляция вне базовой поставки |
