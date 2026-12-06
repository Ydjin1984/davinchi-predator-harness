# Changelog

Все существенные изменения проекта. Формат — Keep a Changelog, версии — SemVer.

```mermaid
flowchart LR
    A["Аудит"] --> B["Core"]
    B --> C["MCP/память"]
    C --> D["GUI"]
    D --> E["Голос"]
    E --> F["Release 0.1.0"]
```

## [0.1.0] — 2026-12-06

### Added

- Аудит `TelegramMessenger/Dictator` (коммит `9ba3396`): архитектура, лицензии, Hermes VM, память Hindsight, голос, MCP, лимиты.
- Rust workspace: `davinci-core`, `davinci-api`, `davinci-cli`.
- Agent Runtime: plan → tools → verify, статусы, лимиты, отмена, пауза, approvals, восстановление.
- LLM providers: OpenAI-compatible (Kibborg/Ollama/llama.cpp/LM Studio), Anthropic, DeepSeek, custom; streaming и tool calling.
- Context Manager: оценка токенов, компактизация, защита целей.
- Memory Manager: SQLite FTS5, embeddings, trust lifecycle, redaction, дедупликация.
- Tool Registry: файлы, shell, HTTP, memory, clipboard, screenshot, окна, UIA, app_open, notify, system_info, delegate.
- Permission Manager: READ_ONLY / WORKSPACE_WRITE / APPROVAL_REQUIRED / DENIED, allowlist, audit.
- MCP: STDIO, Streamable HTTP, SSE, tools/resources/prompts.
- Scheduler: interval/daily/once.
- Windows: clipboard, EnumWindows, screenshots, UI Automation через PowerShell, GPU/RAM.
- Voice: cpal WASAPI, VAD, resample, whisper.cpp HTTP/CLI, SAPI TTS.
- Local API: Axum, SSE, токен, 30+ endpoints.
- Avalonia GUI: чат, задачи, память, MCP, инструменты, агенты, провайдеры, голос, мониторинг, журнал, настройки; Markdown, tray, PTT.
- 16 unit + 7 integration тестов.
- Документация: UPSTREAM_ANALYSIS, ARCHITECTURE, PORTING_MAP, IMPLEMENTATION_STATUS, BUILD, TEST_REPORT, BENCHMARKS.
- Portable zip 77.3 MB и установщик Inno Setup 53.3 MB; silent install/uninstall проверены.

### Changed

- Kibborg по умолчанию `8091` вместо `8083`: 8083 требует ключ и возвращает 401.
- Контекст Kibborg — 262144.

### Known limitations

- Нет подписи кода и собранного installer.
- Частичная RU/EN-локализация.
- MCP SSE не покрыт автотестом.
- Anthropic не проверен без ключа.