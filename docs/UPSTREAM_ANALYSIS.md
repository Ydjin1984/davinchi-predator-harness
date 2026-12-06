# Аудит Telegram Dictator и карта переноса

> Дата аудита: 2026-12-06. Локальный клон: `E:\Dictator\Dictator`, коммит `9ba3396`.
> Главный вывод: Dictator — это macOS-хост вокруг **Hermes Agent в Linux VM**, а не самостоятельный агентный runtime на Swift. Поэтому корректный перенос — не компиляция Swift под Windows, а новая реализация runtime с сохранением проверенных архитектурных решений: изоляция модели, прокси, политики, tool calling, фоновые задачи и память.

## 1. Что именно было изучено

| Артефакт | Факт |
|---|---|
| Репозиторий | `https://github.com/TelegramMessenger/Dictator` |
| Коммит | `9ba3396` (2026-12-06) |
| Язык | Swift 5.10, 359 файлов в `Sources/`, 228 файлов тестов |
| Платформа | macOS 14+, `Virtualization.framework`, AppKit/TGUIKit |
| Пакеты | `TGUIKit`, `ColorPalette`, `NeuralActivityUI`, `Loom`, `LoomWidgets`, `LoomCompilerXPC` — локальные пакеты telegrammacos, в этом репозитории отсутствуют |
| Документация | `docs/architecture.md`, `docs/usage.md`, `docs/setup.md`, `docs/building-ui.md` |
| Лицензия | В корне коммита **нет LICENSE**. Есть `App/Licenses/hex-LICENSE` и `third-party/agent-desktop` (Apache-2.0). Это режим «все права защищены»; код не копировался. |

## 2. Фактическая архитектура оригинала

```mermaid
flowchart LR
    TG["Telegram for macOS<br/>AI Assistant UI"] -->|"agent.sock + подпись кода"| HOST["AgentHarness<br/>macOS host"]
    HOST -->|"Virtualization.framework"| VM["Debian VM"]
    VM --> HERMES["Hermes Agent<br/>Python runtime"]
    HERMES -->|"vsock 8080<br/>/llm/v1/chat/completions"| PROXY["LLM proxy<br/>ключ на хосте"]
    PROXY --> CLOUD["OpenRouter / провайдер"]
    HOST -->|"vsock 8642"| AGENTAPI["Hermes API"]
    HOST -->|"stdio JSON-RPC"| MACMCP["Mac MCP<br/>Xcode, macOS tools"]
    HERMES -->|"MCP"| TOOLS["Telegram tools<br/>каталог действий"]
    HOST --> JOURNAL["journal.log<br/>политики, approvals"]
    VM --> HINDSIGHT["Hindsight 1.1.0<br/>порт 8888"]
```

Ключевой факт: **агентный цикл находится в Hermes Agent внутри VM**. Swift-код `HarnessCore` управляет виртуальной машиной, прокси, сокетами, очередью действий, политиками, approvals, журналом и мостом к памяти. `AgentHarnessApp` — тонкий UI, который вызывает контроллер, а контроллер — `HarnessCore`.

### 2.1 Компоненты и их роль

| Компонент | Роль в оригинале | Привязка |
|---|---|---|
| `AgentHarnessApp` | окно, menu bar, настройки, Connect, провайдер/ключ, permissions, activity log | macOS AppKit |
| `HarnessCore` | VM lifecycle, proxy, сокеты, очередь действий, политики, Mac scripts, journal | macOS Virtualization |
| `AgentLink` | потоковые ответы, run ID, отмена, tool I/O, восстановление | macOS + VM |
| `ProxyServer` | единственный выход к LLM; allowlist `chat/completions`, `models`, `generation`, `key`; подмена модели, лимит `max_tokens`, дневной лимит | macOS |
| `BackgroundTasks` | фоновые задачи, делегирование, доставка отчётов | macOS + VM |
| `DeepMemory` / `UserMemory` / `MemoryIndex` | Hindsight и локальная память, embeddings | VM + macOS |
| `MacMCP` / `MCPRemote` | stdio JSON-RPC MCP-клиент, импорт конфигураций | macOS |
| `Dictation` / `WhisperVMRecognizer` | захват микрофона, VAD, Whisper в VM, вставка текста | macOS |
| `packages/LocalAgent` | Telegram-транспорт и действия | Telegram/macOS |

### 2.2 Агентный цикл и лимиты (факты из кода)

- `BackgroundTasks.maxRunning = 3`, `maxDelegations = 5`, `maxDelegationDepth = 4`, `maxAttempts = 3`, `timeout = 3600` секунд.
- Задача имеет статусы `running/finished/failed/stopped`, хранит `attempts`, `transcript`, `session`, `agent`, `result`.
- Поток ответа идёт через SSE-подобный канал; `AgentLink` умеет останавливать run по ID, хранит run ID и токены отмены.
- Восстановление после рестарта: незавершённые внешние задачи помечаются failed с причиной, состояние сохраняется до уведомления.
- Прокси режет `max_tokens`, переписывает неразрешённые модели на `model`, считает дневные запросы.

### 2.3 Память

| Факт | Значение |
|---|---|
| Пакет | `hindsight-api-slim[local-onnx]==1.1.0` |
| Порт | `8888` |
| Embedding | `intfloat/multilingual-e5-small`, ONNX qint8 |
| Reranker | `flashrank`, `ms-marco-MultiBERT-L-12` |
| Модели | `/var/lib/harness-hindsight/models` |
| Миссия | узнавать пользователя, людей, предпочтения, рутины, проекты; **не хранить пароли, коды, ключи, номера карт** |
| Локальная память | `UserMemory` (items/turns), `MemoryIndex` (векторы, SHA-256 ключи, e5 prefixes) |

### 2.4 Голос

- `WhisperVMRecognizer`: WAV в память, максимум `25 MiB`, минимальный таймаут `20 s`, языки из системных/клавиатурных настроек.
- Есть `DictationEngineKind.tinyasr` и Apple Speech; Whisper/tinyasr — не Apple.
- Захват микрофона, VAD, live text, вставка в поле, восстановление буфера обмена.

### 2.5 MCP

- `MacMCP` запускает локальные MCP-серверы, читает **по одному JSON-объекту на строку**, сохраняет частичные строки между чтениями, проверяет живость за `10 s`.
- `MCPRemote` поддерживает удалённые серверы; `MacMCPImport` импортирует конфигурации.
- `MacMCPTool` имеет схему, описание и безопасный паттерн имён для некоторых серверов.

## 3. Привязки к macOS и Telegram

| Слой | Привязка | Решение для Windows |
|---|---|---|
| UI | AppKit, TGUIKit, NeuralActivityUI, Loom | Avalonia UI, собственная тема |
| VM | Virtualization.framework, Debian arm64/amd64 | не нужна; нативный процесс Windows |
| Agent | Hermes Agent (Python) в VM | Rust runtime в `davinci-core` |
| Модель | ключ в Keychain, proxy через vsock | DPAPI + прямой HTTPS/локальный endpoint |
| Инструменты | Telegram actions, AppleScript, Xcode MCP, macOS accessibility | встроенные Windows tools + MCP |
| Голос | AVFoundation, Apple Speech, Whisper VM | WASAPI (cpal) + whisper.cpp server |
| Память | Hindsight в VM, JSON на хосте | SQLite FTS5 + embeddings, trust lifecycle |
| Транспорт | Telegram | локальный API + GUI, без Telegram |
| Подпись | code signing / team ID | DPAPI, loopback-only API, permission manager |

## 4. Лицензии и проверка зависимостей

| Проект | Лицензия | Использование |
|---|---|---|
| Telegram Dictator | нет корневой лицензии, all rights reserved | только изучение архитектуры; код не копируется |
| Hermes Agent | MIT | архитектурная идея агентного цикла; не встроен |
| Hindsight | MIT | идея памяти; не встроен |
| Avalonia | MIT | GUI-фреймворк |
| windows-rs | MIT/Apache-2.0 | Windows API |
| whisper.cpp | MIT | STT-сервер |
| faster-whisper | MIT | альтернативный STT, не обязателен |
| MCP | открытая спецификация | собственный клиент |

Проверка актуальности: репозитории существуют, лицензии подтверждены через GitHub API/страницы проектов на дату аудита. Версии зависимостей зафиксированы в `Cargo.toml`/`*.csproj`.

## 5. Проверка локального Kibborg

| Endpoint | Результат | Вывод |
|---|---|---|
| `http://127.0.0.1:8083/v1/models` | HTTP 401, текст: «нужен ключ доступа… Локальным агентам ключ не нужен — им следует ходить на хозяйский вход 127.0.0.1:8091» | 8083 — keyed proxy, не подходит без ключа |
| `http://127.0.0.1:8091/v1/models` | HTTP 200, модель `Kibborg_Flash_v5.7`, `context_window=262144` | рабочий локальный ingress |
| `POST 8091 /v1/chat/completions` | HTTP 200, ответ за ~3.3 s | интеграция подтверждена |

Сервер Kibborg **не изменялся**. В конфигурации по умолчанию используется `8091`; `8083` остаётся совместимым вариантом при наличии ключа.

## 6. Что переносится, что заменяется

| Функция оригинала | Решение |
|---|---|
| Hermes agent loop | новый Rust runtime: plan → act → observe → verify |
| SSE streaming | OpenAI/Anthropic SSE-парсеры |
| Tool calling | единый Tool Registry + JSON Schema |
| VM isolation | отдельные процессы + workspace allowlist; WSL/Hyper-V не обязательны |
| Mac MCP | собственный MCP client: STDIO, Streamable HTTP, SSE |
| Hindsight | SQLite + FTS5 + e5/провайдерские embeddings, trust lifecycle |
| Whisper VM | whisper.cpp server / CLI, WASAPI capture |
| Telegram UI | Avalonia GUI + loopback API |
| Background tasks | Task Scheduler + persisted tasks |
| Permissions/approvals | Permission Manager + approval queue |

## 7. Итог аудита

1. Оригинал нельзя «портировать» как набор Swift-файлов: его агентная сущность — Hermes в VM.
2. Ценные решения, которые сохранены: изоляция модели и ключа, ограничение инструментов, approvals, лимиты, фоновые задачи, память с запретом секретов, MCP.
3. Всё, что связано с Telegram и Apple, исключено.
4. Лицензия оригинала не разрешает копирование; проект создан как clean-room реализация architecture-compatible, а не fork.

