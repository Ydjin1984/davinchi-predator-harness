# DaVinchi Predator Harness

**Native Windows AI Harness** — самостоятельный агентный runtime с чатом, инструментами, памятью, MCP, голосом и локальным API. Rust core + Avalonia UI. Без Telegram и macOS.

![Главное окно](docs/screenshots/main-window.png)

## Что это

```mermaid
flowchart LR
    UI["Avalonia GUI"] --> API["Loopback API"]
    API --> RT["Rust Agent Runtime"]
    RT --> LLM["Kibborg / Ollama /<br/>DeepSeek / OpenAI / Anthropic"]
    RT --> TOOLS["Tools + Windows API"]
    RT --> MCP["MCP servers"]
    RT --> MEM["SQLite memory"]
    RT --> VOICE["Whisper STT"]
```

Это не оболочка чата: задача живёт как состояние (`CREATED → PLANNING → RUNNING → VERIFYING → COMPLETED`), имеет план, лимиты, журнал, approvals, отмену, паузу и восстановление после перезапуска.

## Возможности

| Блок | Реализация |
|---|---|
| Агентный цикл | plan → tool call → observation → verify, лимиты итераций/токенов/времени |
| LLM | OpenAI-compatible, Anthropic, DeepSeek, Ollama, llama.cpp, LM Studio, custom |
| Контекст | оценка токенов, компактизация, сохранение целей |
| Память | SQLite FTS5 + embeddings, candidate/validated/trusted |
| MCP | STDIO, Streamable HTTP, SSE, tools/resources/prompts |
| Инструменты | файлы, shell, HTTP, clipboard, screenshot, окна, UIA, уведомления |
| Безопасность | allowlist путей, approvals, DPAPI, loopback-only API, audit, опциональное авто-подтверждение |
| Голос | WASAPI capture, VAD, whisper.cpp, RU/EN, PTT Ctrl+Alt+Space |
| GUI | 11 разделов, Markdown, таблицы, код, метрики, tray |
| Диагностика | кнопка Debug, live-журнал, файловые логи, переключение debug/trace |
| Метрики | контекст used/left, prompt/generation tok/s, TTFT, отправлено/получено |
| API | Axum + SSE, токен, CLI |

## Быстрый старт

```powershell
cd E:\Dictator\DaVinchi-Dictator
cargo build --release -p davinci-cli
dotnet publish desktop/DaVinchi.Desktop/DaVinchi.Desktop.csproj -c Release -r win-x64 --self-contained true -o dist/DaVinchi-Dictator
Copy-Item target/release/davinci.exe dist/DaVinchi-Dictator/
.\dist\DaVinchi-Dictator\DaVinchi.Desktop.exe
# или установщик:
.\dist\DaVinchi-Predator-Harness-Setup.exe
```

GUI сам поднимет runtime. Конфигурация: `%LOCALAPPDATA%\davinchi\DaVinchiDictator\data\config.json`. Подробности — [docs/BUILD.md](docs/BUILD.md).

## Linux

Собран Debian-пакет для x86-64 (Ubuntu/Debian, X11):

```bash
sudo dpkg -i DaVinchi-Predator-Harness-linux-x64.deb
davinchi-predator
```

В Linux-сборке работают чат, провайдеры, память, MCP, задачи, метрики и Debug. Windows-специфичные инструменты (PowerShell, UI Automation, screenshot, clipboard) возвращают ошибку; push-to-talk отключён. Данные лежат в `~/.local/share/davinchi/DaVinchiDictator`.

## Локальная модель

По умолчанию: `http://127.0.0.1:8091/v1`, модель `Kibborg_Flash_v5.7`, окно 262144. Порт 8083 — keyed proxy (401 без ключа), 8091 — локальный ingress. Сервер Kibborg не изменяется.

## Диагностика

Кнопка **Debug** в шапке открывает живой журнал backend и UI. Там же включается подробный режим: backend переходит на `debug`, UI пишет payload событий. Логи лежат в `%LOCALAPPDATA%\davinchi\DaVinchiDictator\data\logs` (`davinci.log.*` и `ui.log`); секреты маскируются. Подробнее — [docs/CODE_REVIEW.md](docs/CODE_REVIEW.md).

## Проверки

```powershell
cargo test -p davinci-core
```

20 unit + 7 integration тестов. Реальный чат с Kibborg, русский Whisper и GUI проверены вручную. См. [docs/TEST_REPORT.md](docs/TEST_REPORT.md) и [docs/BENCHMARKS.md](docs/BENCHMARKS.md).

## Статус

- [x] Core runtime, streaming, tools, memory, MCP, approvals
- [x] GUI, tray, PTT, мониторинг
- [x] Глобальное авто-подтверждение (нон-стоп) с жёсткими deny-правилами
- [x] Debug-кнопка, live-журнал и файловые логи backend/UI
- [x] Локальный Kibborg, русский STT
- [ ] Release installer + подпись
- [ ] Полная RU/EN-локализация всех строк
- [ ] Автотест MCP SSE

Подробно: [docs/IMPLEMENTATION_STATUS.md](docs/IMPLEMENTATION_STATUS.md).

## Документация

| Документ | Содержание |
|---|---|
| [UPSTREAM_ANALYSIS](docs/UPSTREAM_ANALYSIS.md) | аудит Telegram Dictator, лицензии, Kibborg |
| [ARCHITECTURE](docs/ARCHITECTURE.md) | модули, цикл, безопасность |
| [PORTING_MAP](docs/PORTING_MAP.md) | соответствие функций |
| [BUILD](docs/BUILD.md) | сборка и запуск |
| [TEST_REPORT](docs/TEST_REPORT.md) | фактические тесты |
| [CODE_REVIEW](docs/CODE_REVIEW.md) | полное вертикальное и горизонтальное ревью, реестр находок |
| [BENCHMARKS](docs/BENCHMARKS.md) | замеры |
| [CHANGELOG](CHANGELOG.md) | этапы |

## Лицензия

Код этого проекта — MIT (см. [LICENSE](LICENSE)). Оригинальный Telegram Dictator не имеет корневой лицензии; его код не копировался, использован только аудит архитектуры.
