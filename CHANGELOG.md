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

## [0.2.1] — 2026-12-06

### Fixed

- «Новый чат» больше не продолжает старую сессию. Причина была в авто-выборе первой сессии при любом обновлении списка, пока `session_id` пуст: завершение фоновой задачи или кнопка «Обновить» возвращали прошлый диалог, и следующее сообщение уходило в него. Теперь новый чат — это черновик: список не перехватывает выбор, а сессия создаётся при первом сообщении.
- События старой задачи (дельты, план, завершение) больше не попадают в новый чат: поток фильтруется по `task_id` и `session_id`.
- Если нажать «Новый чат» во время работы агента, текущая задача останавливается, кнопки и статус возвращаются в исходное состояние.
- Панель «Контекст» и метрики (TTFT, prompt/gen tok/s, отправлено/получено) обнуляются при новом чате и при переключении сессии; буфер «Копировать весь диалог» очищается.
- Кнопка «Обновить» и завершение задачи больше не снимают выделение с текущей сессии и не открывают чужую.

## [0.2.0] — 2026-12-06

### Added

- Самоулучшение: `self_status`, `config_set`, `provider_upsert`, `provider_test`, `mcp_upsert`, `mcp_control`, `agent_update`, `self_verify`. Агент по просьбе подключает MCP-серверы, добавляет провайдеров, меняет свой промпт и настройки; каждое изменение идёт по схеме: снимок → изменение → проверка → откат.
- Computer use через UI Automation, без скриншотов: `ui_find`, `ui_read`, `ui_click`, `ui_type`, `ui_keys`, `ui_wait`, `window_activate`, `window_close`. Поиск по `name`/`contains`, `automation_id`, `control_type`, `class_name`; действия через Invoke/Value/Toggle/Selection/Expand, клик по области как fallback.
- Встроенные скиллы `self-improvement` и `computer-use`, инструменты `skill_list`/`skill_read`; методики подмешиваются в системный промпт.

### Changed

- Системный промпт содержит блоки «САМОУЛУЧШЕНИЕ» и «УПРАВЛЕНИЕ КОМПЬЮТЕРОМ» и индекс скиллов.

## [0.1.1] — 2026-12-06

### Added

- Выбор рабочей папки: кнопка «📁 Папка» в шапке чата и «Обзор…» в настройках; путь сразу применяется к агенту и сохраняется.
- Режим «Доступ ко всей файловой системе» (`permissions.full_fs_access`): снимает ограничение `allowed_roots`, сохраняя deny-list команд, отключённые инструменты и сетевой allowlist.
- Галочка «Разрешать всё без подтверждений» теперь включает и полный доступ к диску; конфиги версии 1 мигрируют автоматически (version 2).
- Копирование: кнопка «⧉ Копировать» у каждого сообщения, контекстное меню, выделяемый текст в Markdown-блоках, копирование всего диалога кнопкой в шапке.
- Сворачивание панели сессий кликом по логотипу «D»: чат занимает всю ширину окна, логотип остаётся кнопкой возврата.

### Fixed

- Агент отвечал «политика безопасности запрещает» на любой путь вне workspace, даже когда пользователь разрешил все действия.
- Markdown-сообщения рендерились через `TextBlock` и не выделялись мышью.
- Тексты инструментов и промпт Developer больше не подразумевают доступ только к workspace.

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
- 20 unit + 7 integration тестов.
- Документация: UPSTREAM_ANALYSIS, ARCHITECTURE, PORTING_MAP, IMPLEMENTATION_STATUS, BUILD, TEST_REPORT, BENCHMARKS.
- Portable zip 77.3 MB и установщик Inno Setup 53.3 MB; silent install/uninstall проверены.

### Changed

- Kibborg по умолчанию `8091` вместо `8083`: 8083 требует ключ и возвращает 401.
- Контекст Kibborg — 262144.

### Fixed

- Зависание GUI при переключении разделов: routed `SelectionChanged` от дочерних списков рекурсивно перезапускал `LoadTasksAsync`; добавлен guard по источнику, отмена загрузки и лимит списка памяти.
- Нечитаемые подписи: `Take(16).ToString()` выводил имя LINQ-типа; JSON сериализовался с экранированием кириллицы.
- Повреждённый fallback-путь к `davinci.exe` в `BackendManager`.
- Кириллица в `shell_run` и Windows-интеграции: принудительный UTF-8, `-OutputFormat Text`, подавление CLIXML-прогресса и срез BOM.
- Approval сохраняет исходный `tool_call_id`; результаты остальных вызовов батча фиксируются synthetic-ошибками.
- Кнопка «Продолжить» активна только для PAUSED; русские названия агентов и статусов.
- Сохранение провайдера из GUI использует полный `ProviderConfig` и больше не получает 422.

### Added

- Глобальное авто-подтверждение (`permissions.auto_approve_tools`), API `POST /api/permissions/auto-approve`, чекбокс с подтверждающим диалогом; жёсткие deny-правила сохраняются.
- Debug-кнопка и окно с live-журналом, файловые логи backend/UI, `GET /api/logs`, `POST /api/debug`; redaction секретов.
- Метрики контекста: использовано/осталось, разбивка system/history/tools; TTFT, prompt tok/s, generation tok/s, отправлено/получено за ход и всего.

### Known limitations

- Нет подписи кода; installer собран, но не подписан.
- Частичная RU/EN-локализация.
- MCP SSE не покрыт автотестом.
- Anthropic не проверен без ключа.
