# DaVinchi Predator Harness

**Native Windows/Linux AI Harness** — самостоятельный агентный runtime с чатом, инструментами, памятью, MCP, голосом и локальным API. Rust core + Avalonia UI. Без Telegram и macOS.

[![CI](https://github.com/Ydjin1984/davinchi-predator-harness/actions/workflows/ci.yml/badge.svg)](https://github.com/Ydjin1984/davinchi-predator-harness/actions/workflows/ci.yml)
[![Release](https://github.com/Ydjin1984/davinchi-predator-harness/actions/workflows/release.yml/badge.svg)](https://github.com/Ydjin1984/davinchi-predator-harness/actions/workflows/release.yml)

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
| Контекст | оценка токенов, компакция сводкой модели с границей и fallback, сохранение целей |
| Правила проекта | AGENTS.md / DAVINCI.md / CLAUDE.md / AGENTS.override.md из рабочей папки и предков, до 12k токенов |
| Навыки | Agent Skills с диска: ~/.davinci/skills, .agents/skills, ~/.dsh/skills; каталог в промпте, skill_read/skill_search |
| Режимы | fast — прямой ответ без плана и проверки; deep — полный цикл с верификацией |
| Память | SQLite FTS5 + embeddings, candidate/validated/trusted |
| MCP | STDIO, Streamable HTTP, SSE, tools/resources/prompts, аргументы и env, статус и ошибка подключения в GUI, пресет Context7 |
| Инструменты | файлы, shell, HTTP, clipboard, screenshot, окна, UIA, уведомления, batch_tools (параллельные READ_ONLY-вызовы) |
| Расширения | скриптовые инструменты из .davinci/tools/<name>/tool.json: argv, JSON-схема, permission, таймаут |
| codemode | JS-скрипт в Node.js вызывает READ_ONLY-инструменты и возвращает только свой результат |
| Безопасность | рабочая папка или режим «весь диск», approvals, DPAPI, loopback-only API, audit, опциональное авто-подтверждение |
| Голос | WASAPI capture, VAD, whisper.cpp, RU/EN, PTT Ctrl+Alt+Space |
| GUI | чат с единой лентой действий, меню разделов, очередь задач сессии, Markdown, метрики, tray |
| Управление ходом | steering: сообщение во время выполнения доставляется перед следующей итерацией |
| Ветвление | форк сессии от любого сообщения; оригинал сохраняется |
| Самоулучшение | self_status, config_set, provider_upsert/test, mcp_upsert/control, agent_update, self_verify |
| Computer use | UI Automation: windows_list, window_activate, ui_find/read/click/type/keys/wait |
| Диагностика | кнопка Debug, live-журнал, файловые логи, переключение debug/trace |
| Метрики | контекст used/left, prompt/generation tok/s, TTFT, отправлено/получено |
| Лента действий | карточки инструментов в чате: аргументы, результат, время, токены, подтверждения; восстановление из истории |
| Компакция | кнопка «Сжать контекст», запись сводки в базе, оригиналы не удаляются |
| Служебная панель | контекст, скорость, токены, MCP-серверы, использованные скиллы |
| Вложения | drag-and-drop, 📎 любой файл, Ctrl+V из буфера (файлы и изображения), зрение модели по картинкам, до 10 × 64 МБ |
| API | Axum + SSE, токен, CLI |

## Скачать

Готовые сборки — в [Releases](https://github.com/Ydjin1984/davinchi-predator-harness/releases/latest):

| Платформа | Файл |
|---|---|
| Windows 10/11 x64 | `DaVinchi-Predator-Harness-Setup.exe` |
| Windows portable | `DaVinchi-Predator-Harness-portable.zip` |
| Ubuntu / Debian x86-64 | `DaVinchi-Predator-Harness-linux-x64.deb` |

Артефакты собираются на GitHub Actions при пуше тега `v*` и публикуются вместе с `SHA256SUMS.txt` — вручную ничего собирать и загружать не нужно. Как выпустить версию — [docs/RELEASING.md](docs/RELEASING.md).

## Быстрый старт

```powershell
git clone https://github.com/Ydjin1984/davinchi-predator-harness
cd davinchi-predator-harness
cargo build --release -p davinci-cli
dotnet publish desktop/DaVinchi.Desktop/DaVinchi.Desktop.csproj -c Release -r win-x64 --self-contained true -o dist/DaVinchi-Dictator
Copy-Item target/release/davinci.exe dist/DaVinchi-Dictator/
.\dist\DaVinchi-Dictator\DaVinchi.Desktop.exe
# или собрать всё сразу (zip, установщик, SHA256SUMS.txt):
.\scripts\package.ps1
```

GUI сам поднимет runtime. Конфигурация: `%LOCALAPPDATA%\davinchi\DaVinchiDictator\data\config.json`. Подробности — [docs/BUILD.md](docs/BUILD.md), выпуск версий — [docs/RELEASING.md](docs/RELEASING.md).

## Рабочая папка и доступ к диску

```mermaid
flowchart LR
    P["Кнопка Папка"] --> W["workspace_root + allowed_roots"]
    W --> C{"Режим доступа"}
    C -->|"папка"| R["только эта папка"]
    C -->|"весь диск"| F["любой путь"]
    A["Разрешать всё без подтверждений"] --> F
```

- **Папка** в шапке чата или **Настройки → Обзор…** выбирают рабочую папку проекта: агент сразу получает к ней доступ, путь сохраняется в конфиг.
- **Настройки → «Доступ ко всей файловой системе»** снимает ограничение каталогов: агент может читать и писать в любом месте диска (другие проекты, драйверы, инструменты, временные каталоги). Жёсткие запреты (deny-list команд, отключённые инструменты, сетевой allowlist) продолжают действовать.
- Галочка **«Разрешать всё без подтверждений»** включает оба режима сразу: агент работает без остановок и видит весь диск.
- Текущий режим показан под заголовком чата: `workspace: …` или `доступ: вся файловая система`.

Копирование переписки: у каждого сообщения есть кнопка **⧉ Копировать** и контекстное меню по правой кнопке; текст сообщений выделяется мышью, а кнопка **⧉** в шапке копирует весь диалог.

## Linux

Собран Debian-пакет для x86-64 (Ubuntu/Debian, X11):

```bash
sudo dpkg -i DaVinchi-Predator-Harness-linux-x64.deb
davinchi-predator
```

В Linux-сборке работают чат, провайдеры, память, MCP, задачи, метрики и Debug. Windows-специфичные инструменты (PowerShell, UI Automation, screenshot, clipboard) возвращают ошибку; push-to-talk отключён. Данные лежат в `~/.local/share/davinchi/DaVinchiDictator`.


## Самоулучшение и управление компьютером

```mermaid
flowchart LR
    U["Просьба пользователя"] --> S["self_status"]
    S --> C["provider_upsert / mcp_upsert / agent_update / config_set"]
    C --> V["self_verify + provider_test"]
    V -->|ok| R["memory_save + отчёт"]
    V -->|fail| B["откат к снимку"]
```

Агент умеет менять собственный runtime по просьбе: подключить MCP-сервер, добавить LLM-провайдера, сменить модель или системный промпт, изменить рабочую папку и разрешения. Каждое изменение проходит через снимок состояния, профильную проверку и откат при ошибке; методика лежит в скилле `self-improvement` и подмешивается в системный промпт.

Управление Windows идёт через дерево доступности, а не по скриншотам:

```powershell
windows_list                                  # найти окно
window_activate { "title": "Notepad" }         # вывести вперёд
ui_find { "title": "Notepad", "control_type": "edit" }
ui_type { "title": "Notepad", "control_type": "edit", "text": "привет" }
ui_keys { "title": "Notepad", "keys": "^s" }  # Ctrl+S
ui_find { "title": "Notepad", "name": "Сохранить" }  # проверить результат
```

Скиллы `self-improvement` и `computer-use` встроены в бинарь и доступны через `skill_list` / `skill_read`.

## Локальная модель

По умолчанию: `http://127.0.0.1:8091/v1`, модель `Kibborg_Flash_v5.7`, окно 262144. Порт 8083 — keyed proxy (401 без ключа), 8091 — локальный ingress. Сервер Kibborg не изменяется.

## Диагностика

Кнопка **Debug** в шапке открывает живой журнал backend и UI. Там же включается подробный режим: backend переходит на `debug`, UI пишет payload событий. Логи лежат в `%LOCALAPPDATA%\davinchi\DaVinchiDictator\data\logs` (`davinci.log.*` и `ui.log`); секреты маскируются. Подробнее — [docs/CODE_REVIEW.md](docs/CODE_REVIEW.md).

## Проверки

```powershell
cargo test --workspace
```

44 теста ядра (31 unit + 13 интеграционных: агентный цикл, MCP stdio, MCP HTTP/SSE) и 6 тестов CLI — всего 50. То же самое гоняет CI на Windows и Linux при каждом пуше. Реальный чат с Kibborg, русский Whisper и GUI проверены вручную. См. [docs/TEST_REPORT.md](docs/TEST_REPORT.md) и [docs/BENCHMARKS.md](docs/BENCHMARKS.md).

## Статус

- [x] Core runtime, streaming, tools, memory, MCP, approvals
- [x] GUI, tray, PTT, мониторинг
- [x] Глобальное авто-подтверждение (нон-стоп) с жёсткими deny-правилами
- [x] Выбор рабочей папки и режим доступа ко всему диску
- [x] Копирование сообщений и всего диалога
- [x] Debug-кнопка, live-журнал и файловые логи backend/UI
- [x] Локальный Kibborg, русский STT
- [x] Release installer, portable zip и Debian-пакет
- [x] Сборка релизов и публикация в GitHub Releases одной командой (`git push --follow-tags`)
- [x] Автотест MCP SSE
- [ ] Подпись кода и установщика
- [ ] Полная RU/EN-локализация всех строк

Подробно: [docs/IMPLEMENTATION_STATUS.md](docs/IMPLEMENTATION_STATUS.md).

## Документация

| Документ | Содержание |
|---|---|
| [UPSTREAM_ANALYSIS](docs/UPSTREAM_ANALYSIS.md) | аудит Telegram Dictator, лицензии, Kibborg |
| [ARCHITECTURE](docs/ARCHITECTURE.md) | модули, цикл, безопасность |
| [PORTING_MAP](docs/PORTING_MAP.md) | соответствие функций |
| [BUILD](docs/BUILD.md) | сборка и запуск |
| [RELEASING](docs/RELEASING.md) | выпуск версии: bump, тег, CI, ассеты релиза |
| [TEST_REPORT](docs/TEST_REPORT.md) | фактические тесты |
| [CODE_REVIEW](docs/CODE_REVIEW.md) | полное вертикальное и горизонтальное ревью, реестр находок |
| [BENCHMARKS](docs/BENCHMARKS.md) | замеры |
| [CHANGELOG](CHANGELOG.md) | этапы |

## Лицензия

Код этого проекта — MIT (см. [LICENSE](LICENSE)). Оригинальный Telegram Dictator не имеет корневой лицензии; его код не копировался, использован только аудит архитектуры.
