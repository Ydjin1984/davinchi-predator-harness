# Полное код-ревью DaVinchi Dictator

> Дата: 2026-12-06. Ревизия: `28dc2cf` + локальные исправления.
> Объём: 28 Rust-файлов (~8 048 строк), 6 C#-файлов (~1 771 строка), 516 строк AXAML.
> Метод: построчное чтение модулей, трассировка вызовов, `cargo test`, `cargo clippy`, `dotnet build`, UI Automation, `dotnet-stack` для зависшего процесса.

## 1. Итоговый вердикт

Архитектура проекта целостная: есть явный агентный цикл, провайдеры, инструменты, approvals, память, MCP, локальный API и GUI. Это не набор заглушек — основные сценарии действительно работают.

Но в текущем виде **проект ещё нельзя считать безопасным доверенным harness**. Главные риски сосредоточены не в модели или UI, а на границах:

- исполнение PowerShell через конкатенацию аргументов;
- разрушение истории tool-call при approval;
- неверная выборка сообщений из SQLite;
- обход политики путей и сетевого allowlist;
- утечка секретов в audit/events;
- жизненный цикл задач и approvals (отмена, восстановление, дочерние задачи).

Три дефекта, о которых сообщил пользователь, исправлены и проверены. Остальные находки ниже — план работ, а не «мелкие придирки»: часть из них блокирует реальные сценарии.

```mermaid
flowchart TD
    U["Avalonia GUI"] -->|"HTTP + SSE"| A["Loopback API"]
    A --> R["Agent Runtime"]
    R --> P["LLM providers"]
    R --> T["Tools"]
    T --> F["Files / shell"]
    T --> W["Windows / PowerShell"]
    R --> M["MCP"]
    M --> X["External processes"]
    R --> S["SQLite: tasks, messages, memory"]
    R --> Q["Approvals / audit"]
```

## 2. Исправленные дефекты

### 2.1 Зависание GUI при переключении вкладок

**Симптом.** При кликах между «Память», «MCP», «Инструменты» окно переставало отвечать; процесс доходил до ~4 ГБ working set.

**Причина.** `SelectionChanged` в Avalonia — маршрутизируемое (bubbling) событие. Обработчик `OnSectionTabChanged`, подписанный на `SectionTabs`, получал также выбор элементов внутри `TaskList`, `MemoryList` и других списков. Внутри он вызывал `OnSectionShownAsync`, которая снова вызывала `LoadTasksAsync`, а та снова устанавливала `TaskList.SelectedIndex = 0`. Возникала рекурсия:

```text
TaskList.SelectedIndex
  -> SelectionChanged (bubbles to SectionTabs)
  -> OnSectionTabChanged
  -> OnSectionShownAsync
  -> LoadTasksAsync
  -> TaskList.SelectedIndex ...
```

Это подтверждено стеком зависшего процесса: UI-поток находился в `LoadTasksAsync` → `SelectingItemsControl.set_SelectedIndex` → `RaiseSelectionChanged` → `OnSectionTabChanged` → `OnSectionShownAsync` → снова `LoadTasksAsync`.

**Исправление.**
- В `OnSectionTabChanged` добавлена проверка источника: `if (!ReferenceEquals(e.Source, SectionTabs)) return;` — дочерние списки больше не перезапускают загрузку раздела.
- Убрана двойная загрузка: `ShowSection` теперь полагается на `SelectionChanged`, а прямой вызов делает только при повторном клике по уже выбранной вкладке.
- Добавлена отмена предыдущей загрузки раздела (`CancellationTokenSource`, версия загрузки), чтобы быстрые переключения не наслаивались.
- Список памяти ограничен 200 видимыми записями с подсказкой «показано N из M»; текст записи обрезается в списке.
- Исправлен повреждённый fallback-путь к `davinci.exe` в `BackendManager`.

**Проверка.** 20 быстрых переключений подряд: `Responding=True`, working set ~317 МБ вместо 4 ГБ; выбор задачи в списке больше не вызывает рекурсию; прямые клики по `TabItem` работают.

Файлы: `desktop/DaVinchi.Desktop/MainWindow.axaml.cs:709`, `:751`, `Services/BackendManager.cs:150`.

### 2.2 «Непонятные шрифты» / нечитаемый текст

Причин было две, обе — не шрифты:

1. В списке сессий дата выводилась как `System.Linq.Enumerable+IEnumerableSkipTakeIterator`1[System.Char]`: `string.Take(16).ToString()` возвращает имя типа, а не строку. Исправлено на `Shorten(..., 19)`.
2. JSON задачи и монитор сериализовались с кодировщиком по умолчанию, который экранировал кириллицу в `\u041f...`. Исправлено общим `JsonSerializerOptions` с `JavaScriptEncoder.UnsafeRelaxedJsonEscaping`.

Файлы: `MainWindow.axaml.cs:307`, `:48`, `:810`, `:1224`.

**Проверка.** UI Automation: в тексте задачи присутствует «Достигнут лимит токенов задачи», подстрок `\u0` нет; в списке сессий нет `IEnumerableSkipTakeIterator`.

### 2.3 Кнопка «разрешить всё» для нон-стоп работы

Добавлено глобальное авто-подтверждение:

- `PermissionsConfig.auto_approve_tools` (по умолчанию `false`, `serde(default)` для старых конфигов).
- `PermissionManager::check` превращает `Ask` в `Allow`, но **не отменяет** жёсткие `Deny`: выход за `allowed_roots`, отключённый инструмент, `deny_commands`, сетевой allowlist.
- `POST /api/permissions/auto-approve` c `{ "enabled": true|false }`; изменение пишется в audit. При включении уже ожидающие approvals разрешаются, чтобы задача не осталась в `WAITING_APPROVAL` без диалога.
- В правой панели GUI — чекбокс «Разрешать всё без подтверждений (нон-стоп)» с отдельным подтверждающим диалогом и предупреждением. Состояние читается из `/api/config` и сохраняется в конфиге.
- Добавлен unit-тест: авто-подтверждение разрешает запись и сеть, но путь вне корня и запрещённая команда остаются `Deny`.

Файлы: `core/davinci-core/src/config.rs:49`, `core/davinci-core/src/permissions.rs:100`, `core/davinci-api/src/lib.rs:267`, `MainWindow.axaml.cs:1309`.

### 2.4 Debug-режим и журналы

Добавлена кнопка **Debug** в шапке. Она открывает окно с живым журналом и переключателем «Подробный режим».

- Backend пишет daily-файл `data/logs/davinci.log.YYYY-MM-DD` и stdout через `tracing-appender`; уровень можно переключить на `debug` без перезапуска через `POST /api/debug`.
- `GET /api/logs?lines=500` отдаёт ограниченный хвост файла (последние 512 КиБ), не загружая весь журнал.
- GUI пишет `ui.log` (API-запросы, SSE-события, открытие разделов, approvals, ошибки). В debug-режиме дополнительно логируются payload событий.
- Секреты маскируются в `DebugLog`: заголовки Authorization, `x-davinci-token`, `api_key`, `password`, `secret`, Bearer- и `sk-`-строки.
- В окне есть «Обновить», «Копировать», «Открыть папку логов», «Очистить UI-лог».

Проверка: debug включается/выключается из окна, backend переходит в `level=debug`; в журнале появляются `api.request`, `agent`, `llm`, `mcp` записи; после выключения — снова `info`.

Файлы: `core/davinci-core/src/logging.rs`, `core/davinci-api/src/lib.rs`, `desktop/DaVinchi.Desktop/DebugWindow.cs`, `Services/DebugLog.cs`, `Services/ApiClient.cs`, `Services/BackendManager.cs`.

### 2.5 Кириллица в выводе shell_run

В tool-выводе `Get-Service`/CLIXML вместо русских имён служб были символы `U+FFFD` (`����`): Windows PowerShell писал redirected stdout/stderr в OEM-кодировке, а `String::from_utf8_lossy` декодировал как UTF-8.

Исправлено:

- перед командой выставляются `chcp 65001`, `[Console]::OutputEncoding` и `$OutputEncoding` в UTF-8;
- `-OutputFormat Text` и `$ProgressPreference='SilentlyContinue'` убирают CLIXML-прогресс из stderr;
- BOM срезается с stdout/stderr;
- CLIXML-ошибки из stderr декодируются в читаемый текст (`Ошибка...`), а не показываются как XML;
- то же самое сделано для `windows::run_powershell` (UI Automation, окна, screenshot);
- добавлен regression-тест `tools::builtins::tests::shell_run_returns_utf8_cyrillic` для PowerShell и `cmd /c echo Привет`.

Файлы: `core/davinci-core/src/tools/builtins.rs`, `core/davinci-core/src/windows/mod.rs`.

## 3. Вертикальный разрез

### 3.1 Storage

| Наблюдение | Оценка |
|---|---|
| SQL везде параметризован; инъекций нет | хорошо |
| WAL, `busy_timeout`, транзакции для memory | хорошо |
| `list_messages` берёт **первые** N сообщений (`ORDER BY ASC LIMIT ?2`), а не последние | **P0**: после 500 сообщений модель перестаёт видеть свежую историю, GUI — новые сообщения |
| Нет миграций/версии схемы; `CREATE TABLE IF NOT EXISTS` не добавит новые колонки | P2: обновление существующей БД ломается молча |
| `delete_session` не удаляет approvals; `resolve_approval` потом ищет несуществующую задачу | P2: сироты и ошибки |
| `dt()` при ошибке парсинга возвращает `now()` | P3: повреждённые данные маскируются |
| `task_events` и `audit_log` растут без retention | P2: БД растёт неограниченно |

### 3.2 Config / permissions

| Наблюдение | Оценка |
|---|---|
| `normalize()` принудительно возвращает API на loopback | хорошо |
| `allowed_roots` проверяются лексически; junction/symlink внутри workspace обходит allowlist | **P1** |
| `extract_path` понимает только `path/file/cwd`; инструменты с `target`, `paths`, `source/destination` проверяются не полностью | P1/P2 |
| `shell_run` проверяет только `cwd`; сама команда может выйти за workspace | P1, смягчается approval |
| `default_tool_mode`, `require_approval_for_shell`, `require_approval_for_system` фактически не управляют решением: declared permission у инструментов уже `ApprovalRequired` | P2: настройки создают ложное ощущение контроля |
| `allowed_hosts` не перепроверяется на редиректах `http_fetch` | **P1** SSRF/обход allowlist |
| `max_delegations`, `vad_silence_ms`, `push_to_talk_hotkey`, `gpu_index`, `device` не используются | P2: мёртвая конфигурация |

### 3.3 Agent runtime

Сильные стороны: явные лимиты итераций/токенов/времени, отмена, пауза, no-progress, duplicate-call guard, streaming, события, persisted state.

Проблемы:

- **P0. Approval ломает tool-call.** При `Decision::Ask` сохраняется approval без исходного `call.id`; после одобрения создаётся `ToolCall { id: "approved_<approval_id>" }`. В истории уже лежит assistant-сообщение с исходным `call_1`, а результат инструмента получает другой id. Стандартные OpenAI/Anthropic отвергают такую историю; модель не видит результат.
- **P0. Потеря результатов батча.** Если модель вернула несколько tool calls и один требует approval, `handle_tool_calls` возвращает `Waiting` до записи результатов уже выполненных вызовов. Побочные эффекты произошли, но модель о них не узнает; после resume остальные вызовы не выполняются.
- **P1. Отмена WaitingApproval невозможна.** `run_loop` выходит, `execute_task` удаляет control; `cancel_task` не находит control и не меняет статус. Кнопка «Стоп» на экране approval не работает.
- **P1. Восстановление после рестарта.** `recover` пропускает `WaitingApproval`. Если approval был resolved, но задача не успела возобновиться, она навсегда остаётся в `WAITING_APPROVAL`.
- **P1. Глобальный лимит параллельных задач не enforced.** `child_sem` ограничивает только делегирование; `start_task` из API/шедулера может запустить неограниченное число задач.
- **P2. `complete` помечает все Pending шаги Completed** и не фиксирует, что верификация недоступна; `verify_and_finish` при ошибке Reviewer завершает задачу как успешную.
- **P2. `<untrusted_tool_result>` не экранирует `</untrusted_tool_result>`** — tool output может закрыть обёртку.
- **P2. Аудит пишет полные аргументы инструментов**, включая заголовки Authorization и команды с токенами; то же в task_events.
- **P2. `max_delegations` игнорируется**, жёстко 5 детей и глубина 4.

### 3.4 Tools

- `fs_read` читает файл до 50 МБ целиком, затем проверяет бинарность; `max_bytes` применяется после чтения и измеряется в символах, а не байтах.
- `fs_search` читает до 2 000 файлов по 2 МБ, `to_lowercase()` на каждой строке — дорого.
- `shell_run` использует `-ExecutionPolicy Bypass` и `-EncodedCommand`; это защищает от quoting, но не от содержания команды. `deny_commands` — подстроки, обходится тривиально.
- `http_fetch` вызывает `resp.bytes()` без лимита; размер проверяется после загрузки. Редиректы идут с `Policy::limited(5)`, но allowlist проверен только для исходного URL.
- `memory_save` объявлен `WorkspaceWrite`, поэтому при `require_approval_for_writes=true` **каждое** сохранение памяти требует approval — неожиданно и замедляет работу.
- `memory_save` принимает `trust=validated` от агента; API `save_memory` принимает `trusted`. Это обходит модель доверия и позволяет внедрить доверенную запись в системный промпт.
- `clipboard_read`, `windows_list` — ReadOnly без approval; буфер обмена и заголовки окон могут содержать секреты.
- `delegate` перехватывается runtime до `permissions.check` и не пишется в audit.

### 3.5 Providers

- OpenAI-compatible streaming: при ошибке JSON-строки чанк молча пропускается; отсутствие `[DONE]` только логируется. Обрыв на середине tool-call может привести к неполным аргументам.
- `embed()` всегда использует `text-embedding-3-small` для любого OpenAI-compatible провайдера; для Kibborg/Ollama это может быть неверная модель, а ошибка молча проглатывается в `MemoryManager::embed_async`.
- Anthropic: tool_result-блоки добавляются в конец user-сообщения; при чередовании может получиться два user подряд или tool_result после текста, что Anthropic отвергает.
- `ProviderRegistry::reload` молча превращает ошибку DPAPI/ключа в `None` — провайдер остаётся без ключа без диагностики.
- Retry без jitter; таймаут 600 с на весь streaming-запрос.

### 3.6 MCP

- `initialize` жёстко просит `2025-06-18`; нет fallback на более старые версии.
- `refresh_server_tools`/`refresh_resources` крутят `nextCursor` без ограничения числа страниц — сервер с повторяющимся cursor вешает загрузку.
- `connect` вставляет сервер в map до `refresh_server_tools`; при ошибке сервер остаётся наполовину подключённым.
- `disconnect` не очищает `resources`/`prompts`; `/api/mcp` продолжает отдавать старые данные.
- `StdioTransport::close` и `SseTransport::close` не дренируют pending oneshot-каналы; запросы висят до 120-секундного таймаута.
- `SseTransport::connect` при таймауте возвращает ошибку, но reader-задача остаётся жить.
- MCP headers хранятся в SQLite в открытом виде и отдаются в `/api/mcp` — Bearer-токены видны API-клиенту и лежат в БД.
- `defs_for` разрешает все `mcp__*` инструменты любому агенту независимо от `allowed_tools`.

### 3.7 API

- Health и `/` без токена; `/api/health` раскрывает путь workspace.
- Токен принимается и в query; для SSE это удобно, но токен попадает в URL/логи. Сравнение строк не constant-time.
- `put_config` принимает полный `AppConfig`, включая `allowed_roots` и токен;владелец токена может расширить права.
- `voice_transcribe` читает multipart без лимита размера.
- `list_tools` берёт первого агента, а не orchestrator; список инструментов может быть неполным.
- `cancel_task` возвращает `ok` даже если control не найден и статус не изменён.
- `/api/state` вызывает `nvidia-smi` при каждом запросе; GUI делает это дважды за обновление.
- `get_config` маскирует ключ через `{id}_api_key`, но `mask_secret` для 9–12-символьного секрета показывает 8 символов.

### 3.8 GUI

- `SelectionChanged` bubbling — исправлено; это был корень зависания.
- `OnProviderSaveClick` отправляет неполный объект провайдера: `/api/providers` возвращает только id/name/kind/base_url/model/context_window/max_output_tokens/stream/tool_calling, а `PUT /api/providers/{id}` ждёт полный `ProviderConfig` с `temperature`, `top_p`, `timeout_secs`, `max_retries`, `retry_base_ms`. Сохранение провайдера из GUI стабильно получает 422; ключ тоже не сохраняется, потому что PUT идёт первым.
- `HandleEvent` фильтрует события по `_taskId`; при `_taskId == null` пропускает события всех задач, а при установленном родительском id **скрывает approval дочерней задачи**.
- Один `_approvalId` на всё окно: второе approval перезаписывает первое.
- `OnNewChatClick` во время streaming не сбрасывает `_streaming` и `_taskId`; новые события могут попасть в пустой чат.
- `OnSessionSelected` игнорирует выбор во время streaming, но визуально список уже переключён — состояние UI расходится с `_sessionId`.
- SSE-поток не переподключается после обрыва/перезапуска backend.
- `OnMcpAddClick` делит команду по пробелам, ломая пути с пробелами.
- Кнопка «Доверять» в памяти одним кликом ставит `trusted` без подтверждения.
- `UpdateModelBadge` — заглушка: показывает id агента, а не модель.
- `MarkdownRenderer.Table` не ограничивает число строк/колонок; большой ответ модели может подвесить layout.

### 3.9 Voice / Windows

- **Критично:** `open_app`, `notify`, `speak` строят PowerShell-скрипт конкатенацией JSON-строк. JSON-экранирование `\"` не является экранированием PowerShell (там backtick), поэтому аргумент с `"` исполняет произвольный PowerShell. Проверено отдельным парсер-тестом: строка `calc.exe"; Write-Output INJECTION_MARKER; "` действительно выполнила `Write-Output`.
- Approval-панель показывает только первые 500 символов аргументов; payload можно спрятать дальше.
- `/api/voice/speak` не требует approval — это наиболее прямой путь инъекции.
- `vad_silence_ms` не используется: VAD обрезает только по threshold, без паузы.
- `transcribe_cli` оставляет `.out.txt` во временном каталоге.
- `VoiceSession.sample_rate` не используется.

### 3.10 Scheduler / CLI

- `Scheduler::tick` запускает задачу, затем `mark_schedule_run`; при падении/зависании `start_task` следующий tick снова запустит тот же слот.
- `daily` использует `Local.from_local_datetime(...).single()`; в DST-переходе `None` — расписание молча отключается.
- `davinci task cancel` создаёт новый `Runtime` в отдельном процессе; `cancel_task` смотрит в пустую map control'ов и ничего не отменяет.
- `davinci task resume` спавнит задачу в процессе, который сразу завершается; задача остаётся `RUNNING` и при следующем старте уходит в `PAUSED`.
- `davinci chat` не умеет одобрять approvals: любой fs_write/shell ждёт до часового таймаута.

## 4. Горизонтальный разрез

### 4.1 Безопасность

Главный вывод: граница «модель → инструмент» защищена approvals, но граница «инструмент → PowerShell/файловая система» имеет несколько обходов. Приоритет:

1. PowerShell injection (P0).
2. Tool-call/approval corruption (P0).
3. Symlink/junction + shell path escape (P1).
4. HTTP redirect allowlist bypass + unbounded body (P1).
5. Secrets в audit/events/MCP headers (P1).
6. Trusted-memory injection (P1).

### 4.2 Корректность и конкурентность

- Один `Mutex<Connection>` на SQLite — просто, но все запросы сериализованы; долгие транзакции блокируют UI-запросы.
- `ConfigStore::update` сохраняет файл вне lock: два конкурентных update могут перезаписать друг друга.
- `Runtime::execute_task` не ловит panic; при панике control остаётся в map, задача навсегда «running».
- `run_child` держит permit, пока дочерняя задача ждёт approval; родитель не отменяет ребёнка.
- `EventBus` broadcast 2048; медленный SSE-клиент получает `lagged`, но не переподключается.

### 4.3 Ресурсы

- `http_fetch` и MCP HTTP читают тело ответа без лимита.
- `fs_read` читает до 50 МБ; `fs_search` — до 2 000 файлов.
- `MemoryManager::search` каждый раз загружает до 2 000 эмбеддингов и считает cosine в памяти.
- GUI создаёт до 500 элементов списка (теперь память ограничена 200).
- `nvidia-smi` запускается на каждый `/api/state`/`/api/system`.

### 4.4 Ошибки и наблюдаемость

- Многие ошибки проглатываются: MCP cursor, embeddings, DPAPI при reload, JSON parse в streaming, `dt()`.
- Audit фиксирует действие, но не redacts аргументы.
- Нет correlation id между задачей, tool call и записью audit; `call_id` есть только в событиях.
- Нет метрик по отказам инструментов, latency провайдера по моделям, размеру контекста.

### 4.5 Данные

- История сообщений и tool-call пар может стать несогласованной после approval/trim/compaction.
- `ContextManager::summarize` теряет tool_call_id и имена; при жёстком trim удаляет первого User (исходную цель), а не старое assistant/tool-сообщение.
- `MemoryManager::search` увеличивает `uses` только в памяти и не сохраняет; метрика использования недостоверна.
- `merge_duplicates` сохраняет самую старую запись, а не самую доверенную.

### 4.6 Производительность

- `estimate_tokens` считает только буквы; цифры, пунктуация и код не учитываются — контекст может переполниться.
- `reserve_output` фиксирован 4 096, хотя `max_output_tokens` агента может быть 8 192.
- `FsRead` `text.chars().take(max)` при `max` в байтах — для кириллицы фактический лимит может быть вдвое больше.
- `MarkdownRenderer` создаёт визуальное дерево на каждое сообщение; таблица без лимита.
- GUI делает два запроса `/api/state` + `/api/system` и два `nvidia-smi` на обновление.

### 4.7 UX

- Нет единого списка approvals; при нескольких задачах виден только последний запрос.
- Нет кнопки «разрешить всё» — добавлена.
- Нет восстановления SSE после падения backend.
- Нет подтверждения для «Доверять» в памяти и для MCP-команд.
- Частичная RU/EN-локализация: переключаются навигация и основные кнопки, остальное остаётся на русском (заявлено в README).

### 4.8 Тесты и качество

- 27 тестов (20 unit + 7 integration) проходят, но integration использует mock-провайдера, который не проверяет корректность tool_call_id и не воспроизводит реальные ошибки OpenAI/Anthropic.
- Нет тестов на: API auth/маршруты, GUI, scheduler, symlink/junction, redirect allowlist, recovery, multi-tool approval, CLI cancel/resume.
- `cancel_stops_task` допускает `Completed` — тест может пройти, даже если отмена не сработала.
- `cargo clippy` — 19 предупреждений в core + 1 в api; `cargo fmt --check` не чистый; CI/rustfmt/clippy конфигурации нет.
- `dotnet build` — 8 предупреждений `TextBox.Watermark` (obsolete).

## 5. Реестр находок

| ID | Severity | Компонент | Где | Находка | Статус |
|---|---|---|---|---|---|
| REV-01 | P0 | GUI | `MainWindow.axaml.cs:709` | Рекурсия routed `SelectionChanged` → зависание и 4 ГБ | исправлено |
| REV-02 | P0 | GUI | `MainWindow.axaml.cs:307`, `:48` | `Take().ToString()` и `\u`-экранирование | исправлено |
| REV-03 | P0 | Windows | `windows/mod.rs:205`, `voice.rs:244` | PowerShell command injection через JSON-конкатенацию | открыто |
| REV-04 | P0 | Runtime | `agent_runtime.rs:932`, `:598` | Approval меняет tool_call_id и теряет результаты батча | открыто |
| REV-05 | P0 | Storage | `store.rs:266`, `agent_runtime.rs:371` | `list_messages` возвращает первые 500, не последние | открыто |
| REV-06 | P0 | GUI/API | `MainWindow.axaml.cs:1081` | Сохранение провайдера из GUI всегда 422 | открыто |
| REV-07 | P0 | Runtime | `agent_runtime.rs:102` | `max_parallel_tasks` не ограничивает пользовательские задачи | открыто |
| REV-08 | P1 | Runtime | `agent_runtime.rs:253`, `:872` | Нельзя отменить/поставить на паузу задачу в WaitingApproval | открыто |
| REV-09 | P1 | Runtime | `agent_runtime.rs:112` | Recovery пропускает WaitingApproval; resolved approval может зависнуть | открыто |
| REV-10 | P1 | GUI/Runtime | `MainWindow.axaml.cs:208` | Approval дочерней задачи скрыт фильтром; один слот на все approvals | открыто |
| REV-11 | P1 | Tools | `tools/mod.rs:99` | MCP-инструменты доступны всем агентам в обход `allowed_tools` | открыто |
| REV-12 | P1 | Audit | `agent_runtime.rs:654`, `:707` | Секреты в audit/task_events/tool_calls | открыто |
| REV-13 | P1 | HTTP | `builtins.rs:330` | Redirect обходит `allowed_hosts`; тело читается без лимита | открыто |
| REV-14 | P1 | MCP | `store.rs:571`, `api/lib.rs:582` | MCP headers в открытом виде в БД и API | открыто |
| REV-15 | P1 | Memory | `builtins.rs:394`, `api/lib.rs:538` | Агент/API может создать trusted-запись в обход trust-модели | открыто |
| REV-16 | P1 | CLI | `cli/main.rs:182` | `task cancel/resume` работают в одноразовом процессе | открыто |
| REV-17 | P1 | Permissions | `permissions.rs:201` | Лексическая проверка путей; junction/symlink обходит workspace | открыто |
| REV-18 | P1 | Config | `config.rs` | Мёртвые настройки: `default_tool_mode`, `max_delegations`, `vad_silence_ms`, hotkey, GPU/device | открыто |
| REV-19 | P1 | Context | `context.rs:135` | Жёсткий trim удаляет первого User и рвёт пары tool_call/tool_result | открыто |
| REV-20 | P1 | Runtime | `agent_runtime.rs:822` | Задача завершается Completed без верификации; план помечается выполненным | открыто |
| REV-21 | P1 | Runtime | `agent_runtime.rs:707` | `<untrusted_tool_result>` можно закрыть из tool output | открыто |
| REV-22 | P1 | GUI | `MainWindow.axaml.cs:184` | Нет reconnect SSE; new chat/streaming и selection рассинхронизированы | открыто |
| REV-23 | P1 | MCP | `mcp/mod.rs:220` | Бесконечный cursor, pending не дренируются, stale resources | открыто |
| REV-24 | P1 | Memory | `memory.rs:168` | `uses` не сохраняется; embeddings молча падают и хардкодят модель | открыто |
| REV-25 | P2 | Scheduler | `scheduler.rs:100` | Дубли при зависании start_task; DST отключает daily | открыто |
| REV-26 | P2 | GUI | `MainWindow.axaml.cs:930` | MCP-команда делится по пробелам; пути с пробелами ломаются | открыто |
| REV-27 | P2 | Secrets | `secrets.rs:42` | Маска короткого секрета раскрывает 8 из 9 символов | открыто |
| REV-28 | P2 | Tests/CI | `Cargo.toml`, `desktop` | Нет CI, fmt/clippy gates; 27 тестов без negative/API/GUI/recovery | открыто |
| REV-29 | P3 | Docs | `README.md`, `TEST_REPORT.md` | Устаревшие числа/статус installer; документация отстаёт | открыто |
| REV-30 | P1 | Tools | `builtins.rs`, `windows/mod.rs` | OEM/CLIXML вывод PowerShell превращал кириллицу в `U+FFFD` | исправлено |

## 6. План исправлений

### Немедленно (P0)

1. Убрать конкатенацию в PowerShell. Для `open_app` использовать `ProcessStartInfo`/Win32 `ShellExecute`; для TTS — SAPI через .NET API или передавать текст в base64 и декодировать внутри скрипта; для notify — XML-экранирование/WinRT API. Добавить regression-тест на кавычки и `;`.
2. Переделать approval: хранить исходный `call.id` в `ApprovalRequest`; записывать результаты всех уже выполненных вызовов до `Waiting`; для пропущенных вызовов добавлять явный `tool_result` («не выполнен, ожидает подтверждения»); после resume использовать исходный id.
3. Исправить `list_messages`: `ORDER BY created_at DESC LIMIT ?` + reverse, либо subquery с сохранением ASC.
4. Починить сохранение провайдера: PATCH-DTO с optional-полями или merge на сервере; сохранять ключ независимо от PUT.
5. Ввести глобальный семафор/очередь в `start_task`; `max_parallel_tasks` должен ограничивать все задачи, а не только делегирование.

### Ближайший спринт (P1)

6. Отмена/пауза WaitingApproval: менять статус в БД и переводить approval в `Expired`, не полагаясь на control map.
7. Recovery: при старте согласовывать `approvals` и задачи; resolved+WaitingApproval — возобновлять или помечать `Blocked`.
8. Единый реестр approvals в GUI по task_id/session_id; не фильтровать дочерние approvals.
9. Явный allowlist MCP на агента; не разрешать `mcp__*` всем.
10. Redaction аргументов в audit/events; хранить MCP headers в `SecretVault`.
11. Валидировать каждый redirect в `http_fetch`; читать тело с лимитом.
12. Запретить `trust=validated/trusted` из tool/API; только отдельное административное действие с подтверждением.
13. Canonicalize пути и проверять reparse points; для shell — либо честно документировать, что approval даёт полный доступ, либо ограничивать команды.
14. Исправить контекст: сохранять первый User, удалять целыми turn'ами, учитывать `max_output_tokens`, считать цифры/пунктуацию.
15. Добавить признак `verified: bool` в Task; не помечать Pending-шаги Completed автоматически.
16. Экранировать `<`/`>` в tool output или использовать JSON-обёртку с random boundary.
17. Починить CLI: `task cancel/resume` через API, а не через новый Runtime.
18. Починить SSE reconnect и фильтрацию событий; запретить New Chat во время streaming.

### Backlog (P2/P3)

- MCP cursor limits, drain pending, очистка resources/prompts.
- Scheduler idempotency и DST.
- Persist `uses`, настроить embedding-модель, логировать ошибки.
- Ограничить `fs_read`/`fs_search`/`MarkdownRenderer`/`voice_transcribe`.
- Маска секретов: не раскрывать больше 2+2 символов.
- CI: `cargo fmt --check`, `cargo clippy -D warnings`, `cargo test`, `dotnet build`, smoke UIA.
- Обновить README/TEST_REPORT, убрать устаревшие утверждения.

## 7. Что сделано хорошо

- Чёткое разделение модулей: `agent_runtime`, `llm`, `tools`, `mcp`, `permissions`, `store`, `voice`, `windows`.
- Параметризованный SQL и транзакции для памяти.
- DPAPI для секретов; loopback-only API; токен.
- Явные лимиты итераций/токенов/времени, отмена, пауза, no-progress.
- Streaming SSE и единый `StreamEvent` для провайдеров.
- Approvals и audit как отдельные сущности.
- MCP STDIO/HTTP/SSE с реальными тестами.
- 27 автоматических тестов и рабочее GUI; сборка воспроизводится.

## 8. Ограничения ревью

- Это статический аудит + точечные динамические проверки, не формальный пентест.
- Anthropic и MCP SSE не проверялись с реальными серверами.
- GUI-тесты выполнялись через UI Automation, не через полноценный E2E-фреймворк.
- Не проводился fuzzing, нагрузочное тестирование и анализ зависимостей (`cargo audit`/`cargo deny` не установлены).
- Оценки severity учитывают локальный характер приложения, но не отменяют P0/P1.

## 9. Команды проверки

```powershell
cargo test --workspace
cargo clippy --workspace --all-targets --all-features
cargo fmt --all -- --check
dotnet build desktop/DaVinchi.Desktop/DaVinchi.Desktop.csproj -c Release
.scriptsuild.ps1
& 'C:\Program Files (x86)\Inno Setup 6\ISCC.exe' installer\DaVinchiDictator.iss
```

Фактический прогон на этой машине: 27 тестов passed; `dotnet build` — 0 errors, 8 obsolete warnings; release-сборка и установщик собраны; GUI прошёл 20 быстрых переключений без зависания.
