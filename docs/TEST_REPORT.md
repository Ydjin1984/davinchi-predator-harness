# Отчёт о тестировании

> Дата: 2026-12-06, дополнено 2026-12-07 (аудит 0.4.1), дополнено 2026-12-07 (0.5.0). Все результаты ниже получены запуском команд на этой машине; фиктивных прогонов нет.

## 0. Версия 0.5.0 (CLI-управление задачами и CI)

| Проверка | Результат |
|---|---|
| `cargo test --workspace` (Windows) | 50 тестов: 31 модульный + 13 интеграционных + 6 CLI, 0 падений |
| Новые тесты CLI | локальная отмена задачи с дочерними и висящим согласованием, отказ `resume`/`pause` без runtime, кодирование id в маршруте |
| Сквозная проверка CLI на живом runtime | `task resume/pause` без runtime → ошибка с подсказкой; с запущенным `serve` → ответ API (`task not found`, `is not running`) |
| `scripts/package.ps1 -NoInstaller` | portable zip 225 файлов + `SHA256SUMS.txt` |
| `scripts/package.ps1 -SkipBuild` | `Setup.exe` 56,4 МБ, ProductVersion 0.5.0, ProductName «DaVinchi Predator Harness» |
| `scripts/bump-version.ps1 0.5.0` | версия обновлена в `Cargo.toml`, `Cargo.lock`, `.csproj`, `.iss`; повторный запуск идемпотентен |
| `dotnet build` / `dotnet publish` | 0 ошибок |

Набор тестов на Linux меньше: Windows-специфичные случаи (NTFS junction, `.cmd`-шим, UI Automation, PowerShell) помечены `cfg(windows)`. Первый прогон CI на Linux выявил, что `windows_paths_are_case_insensitive` проверял регистронезависимость путей без такой пометки; тест разделён на Windows- и Unix-вариант.

## 0a. Аудит 0.4.1 (полное ревью и прогон)

| Проверка | Результат |
|---|---|
| `cargo test --workspace` | 31 модульный + 7 интеграционных, 0 падений |
| `node tests/api_suite.mjs` | 106 / 106 (изолированный инстанс, порт 8499) |
| `dotnet build` / `dotnet publish` | 0 ошибок |
| E2E GUI | новый чат, отправка, живой стриминг (4 промежуточных состояния текста), копирование без дублей, все 10 разделов навигации, сворачивание сайдбара, смена языка |
| E2E API | согласование `fs_write` (WAITING_APPROVAL → approve → RUNNING → VERIFYING → COMPLETED), отмена (CANCELLED за 0.5 с), SSE, чат |
| Release smoke | `/api/health` = 0.4.1, загрузка 3 МБ, отказ `../` в id, 404 на неизвестную задачу |

Найдено и исправлено в 0.4.1: 14 дефектов уровня critical/high и 12 medium/low.
Полный список — в `CHANGELOG.md` (раздел 0.4.1).


## 1. Пирамида тестов

```mermaid
flowchart TD
    U["Unit: 20<br/>context, memory, permissions, store, voice, DPAPI, logging, shell"] --> I["Integration: 7<br/>agent loop, approvals, cancel, delegate, MCP stdio/http"]
    I --> M["Manual E2E: GUI + Kibborg 8091"]
    M --> V["Manual voice: русский WAV -> Whisper"]
    V --> R["Release build / smoke"]
```

## 2. Автоматические тесты

### 2.1 Unit

```text
cargo test -p davinci-core --lib
running 20 tests ... 20 passed; 0 failed
```

Покрыто:

| Тест | Что проверяет |
|---|---|
| `context::russian_estimate_is_reasonable` | оценка токенов кириллицы |
| `context::compaction_preserves_goal` | цель не теряется при сжатии |
| `memory::redacts_keys` | redaction секретов |
| `memory::save_search_and_dedupe` | FTS/дедупликация |
| `memory::refuses_secret_only_record` | запрет записи секрета |
| `permissions::denies_path_escape` | path traversal |
| `permissions::asks_for_write` | approval на запись |
| `permissions::denies_network_by_default` | сетевая политика |
| `permissions::auto_approve_skips_ask_but_keeps_hard_denials` | авто-подтверждение не отменяет жёсткие запреты |
| `logging::redacts_nested_secrets` | redaction вложенных секретов в debug-логах |
| `tools::builtins::shell_run_returns_utf8_cyrillic` | UTF-8 вывод PowerShell и cmd, CLIXML-ошибки |
| `tools::builtins::clixml_error_is_decoded` | декодирование CLIXML в текст |
| `store::session_task_roundtrip` | сессии/задачи |
| `store::memory_search_works` | FTS |
| `store::approvals_roundtrip` | approvals |
| `voice::resampling_changes_length` | ресемплинг |
| `voice::vad_trims_silence` | VAD |
| `voice::silent_clip_is_rejected` | тишина |
| `secrets::dpapi_roundtrip` | DPAPI |

### 2.2 Интеграционные

```text
cargo test -p davinci-core --test agent_loop
5 passed
```

| Тест | Сценарий | Результат |
|---|---|---|
| `agent_loop_executes_tool_and_verifies` | mock OpenAI SSE → tool call `system_info` → verify JSON → COMPLETED | pass |
| `write_requires_approval_and_resumes` | `fs_write` → WAITING_APPROVAL → approve → файл записан → COMPLETED | pass |
| `cancel_stops_task` | отмена во время выполнения | pass |
| `orchestrator_delegates_to_worker` | delegate → child task → parent completed | pass |
| `structured_output_roundtrip` | JSON-schema ответ | pass |

```text
cargo test -p davinci-core --test mcp_stdio
1 passed
cargo test -p davinci-core --test mcp_http
1 passed
```

MCP STDIO: initialize, tools/list, tools/call, resources/list, prompts/list, disconnect.
MCP HTTP: initialize, tools/list, tools/call (uppercase), read_only permission.

## 3. E2E с реальной моделью

| Шаг | Команда/действие | Результат |
|---|---|---|
| Модели | `GET http://127.0.0.1:8091/v1/models` | 200, `Kibborg_Flash_v5.7`, 262144 |
| Чат API | `POST /api/chat` | COMPLETED, 2386/21 токенов, ~2.7 s |
| GUI | ввод через UI Automation, кнопка Send | ответ «ОК2», статус COMPLETED, TTFT 922 ms |
| GUI история | клик по сессии | оба сообщения и агентский ответ отрисованы |
| Markdown | запрос таблицы + кода | UIA видит ячейки «Параметр/Значение» и блок `fn main()` |
| Release | `dist\DaVinchi-Dictator\DaVinchi.Desktop.exe` | self-contained запуск, backend 12.8 MB WS, чат COMPLETED |
| Voice API | `POST /api/voice/transcribe` | 293 ms, русский текст |
| PTT | Ctrl+Alt+Space down/up | `recording:true` → `false`, запись остановлена |
| Tray | WM_CLOSE | окно скрыто, процесс жив, tray-иконка найдена через UIA |
| Tray restore | Invoke tray icon | окно восстановлено |

## 4. Голос

```text
SAPI: Microsoft Irina Desktop (ru-RU)
WAV: 308 240 bytes
curl POST /inference (ru)
-> "Проверка распознавания русской речи
    Довинчи диктатор готов к работе"
HTTP latency: 283 ms
CLI transcribe: 597 ms
```

Модель: `ggml-large-v3-turbo-q5_0.bin`, whisper.cpp server, CUDA, GPU.

## 5. GUI smoke

- Запуск без backend: GUI поднял `davinci.exe serve`, дождался health.
- Ошибка NullReference при первом запуске (событие TabControl до инициализации полей) — исправлена guard-проверкой; повторный запуск чистый.
- SSE payload: исправлено извлечение `data.data`; после этого ответ и метрики отображаются.
- Скриншот: `docs/screenshots/main-window.png` (1968×1272).

## 6. Что не покрыто автоматизацией

| Область | Причина |
|---|---|
| Anthropic API | нет ключа |
| MCP SSE | нет mock SSE-сервера в тестах |
| Реальный микрофон | требуется пользователь; проверен WAV-путь |
| TTS | зависит от SAPI-голоса |
| Installer | не собран |
| Scheduler tick | нет короткого теста |

## 7. Финальная release-проверка (2026-12-06 11:16 UTC)

| Проверка | Результат |
|---|---|
| `cargo build --release` | успешно, `davinci.exe` 10.75 MB |
| `dotnet publish -r win-x64 --self-contained` | успешно, dist 216 MB |
| Release GUI | окно открылось, health OK |
| Release backend | 12.8 MB working set |
| Чат «ФИНАЛ» | COMPLETED за 1.55 s, 2373/4 токена |
| `task_events` | 6 событий, объекты с seq/kind |
| Voice endpoint | 293 ms |
| Markdown table/code | отрисованы |
| Installer | silent install в `E:\Temp`, GUI запустилась, uninstall удалил каталог |

## 8. Итог

- 27 автоматических тестов: 20 unit + 7 integration, все pass.
- Реальный локальный LLM, GUI, approvals, память, MCP, русский STT — проверены.
- Release-сборка запускается и работает.
- Продукт не объявляется полностью готовым по пунктам «installer/signing/полная локализация».
