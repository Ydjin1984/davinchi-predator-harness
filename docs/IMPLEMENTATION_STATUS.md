# Статус реализации

> Срез на 2026-12-06. Статус отражает только проверенные факты; «частично» означает, что код есть, но нет полного покрытия тестами или UI.

## 1. Сводка

```mermaid
flowchart LR
    A["Аудит"] --> B["Core Runtime"]
    B --> C["Контекст и память"]
    C --> D["MCP и инструменты"]
    D --> E["Local API и CLI"]
    E --> F["Avalonia GUI"]
    F --> G["Голос"]
    G --> H["Фон и tray"]
    H --> I["Release / installer"]
    I -.-> J["Осталось: подпись, полная локализация, SSE-тест"]
```

| Блок | Готовность | Комментарий |
|---|---|---|
| Аудит | 100% | `docs/UPSTREAM_ANALYSIS.md` |
| Rust core | 95% | цикл, провайдеры, контекст, память, tools, MCP, scheduler |
| API | 95% | 30+ endpoint, SSE, токен |
| GUI | 85% | 11 разделов, чат, задачи, approvals, метрики |
| Голос | 90% | запись/VAD/whisper; TTS опционален |
| Windows | 75% | clipboard/окна/скриншот/UIA через PowerShell |
| Документация | 90% | BUILD/TEST/BENCH в этом каталоге |
| Installer | 100% | `dist/DaVinchi-Predator-Harness-Setup.exe` 53.3 MB, silent install/uninstall проверены |

## 2. Критерии приёмки ТЗ

| # | Критерий | Статус | Доказательство |
|---|---|---|---|
| 1 | Запуск на Windows без Telegram/macOS | ✅ | GUI и `davinci.exe serve` запущены на Windows |
| 2 | Runtime без WSL2/Docker | ✅ | нативные процессы, SQLite, Rust |
| 3 | Локальная OpenAI-compatible LLM | ✅ | Kibborg 8091, `/v1/models` 200 |
| 4 | Потоковая генерация | ✅ | SSE-события и реальный ответ Kibborg |
| 5 | Полный агентный цикл | ✅ | tool call + verify, 3 интеграционных теста |
| 6 | MCP Client | ✅ | STDIO и HTTP тесты; SSE реализован |
| 7 | Сохранение/восстановление сессий | ✅ | SQLite, `recover()`, GUI загружает историю |
| 8 | Долговременная память | ✅ | FTS5 + embeddings + trust, тесты |
| 9 | Компактизация контекста | ✅ | тест `compaction_preserves_goal` |
| 10 | Отмена задач | ✅ | `cancel_stops_task`, кнопка «Стоп» |
| 11 | Лимиты и подтверждения | ✅ | `write_requires_approval_and_resumes` |
| 12 | Русское распознавание | ✅ | «Проверка распознавания русской речи» |
| 13 | Модели для отдельных агентов | ✅ | `AgentProfile.model`, 7 профилей |
| 14 | GUI отражает runtime | ✅ | UI Automation: статус, план, TTFT, токены |
| 15 | Рабочий Windows EXE | ✅ | `dist/DaVinchi-Dictator/DaVinchi.Desktop.exe` + `davinci.exe`, release проверен |
| 16 | Нет закрытых Telegram-зависимостей | ✅ | в зависимостях нет Telegram |
| 17 | Автотесты | ✅ | 20 unit + 7 integration |
| 18 | Документация сборки/эксплуатации | ✅ | `BUILD.md`, `TEST_REPORT.md`, `BENCHMARKS.md`, `CODE_REVIEW.md` |
| 19 | Авто-подтверждение (нон-стоп) | ✅ | чекбокс + `POST /api/permissions/auto-approve`; hard deny сохраняются |
| 20 | Debug-режим и журналы | ✅ | кнопка Debug, `POST /api/debug`, `GET /api/logs`, файловые логи backend/UI |
| 21 | Метрики контекста и скорости | ✅ | used/left, system/history/tools, TTFT, prompt/gen tok/s, отправлено/получено |

## 3. Что реально работает

- `davinci.exe serve` поднимает loopback API, scheduler, MCP, голос.
- GUI автоматически запускает backend, если его нет, и читает токен из `config.json`.
- Чат: SSE-дельты, Markdown, tool cards, план, usage, TTFT, контекст.
- Задачи: список, детали, pause/resume/cancel.
- Approvals: запрос в правой панели, approve/deny, продолжение задачи.
- Память: поиск, добавление, удаление, trust, merge.
- MCP: add/connect/restart/disconnect/delete, tools list.
- Провайдеры: base URL/model/context, DPAPI-ключ, test models; сохранение из GUI требует исправления (REV-06 в CODE_REVIEW).
- Голос: запись, VAD, whisper.cpp, вставка текста; PTT Ctrl+Alt+Space.
- Tray: закрытие окна скрывает в трей, backend продолжает работу; выход из трея останавливает.
- Мониторинг: RAM, GPU, usage, counts.

## 4. Частично / ограничения

| Область | Ограничение | План |
|---|---|---|
| MCP SSE | код есть, нет автотеста | добавить mock SSE |
| Anthropic | адаптер есть, нет ключа для проверки | интеграционный тест при ключе |
| Markdown | заголовки, таблицы, код, базовая подсветка; не CommonMark | при необходимости подключить полноценный renderer |
| Локализация | русский по умолчанию; EN переключает навигацию/основные кнопки | вынести все строки в ресурсы |
| Windows UIA | через PowerShell, не прямой COM | при необходимости прямой IUIAutomation |
| Installer | Inno Setup собран; нет MSI/подписи | signtool + при необходимости MSI |
| Scheduler | нет автотеста тика | тест с коротким интервалом |
| TTS | SAPI, зависит от голоса | опционально Piper/ElevenLabs |

## 5. Технические блокеры

1. **Kibborg 8083** требует ключ; используется 8091. Сервер не изменялся.
2. **Нет llama-server.exe** в окружении; отдельный локальный сервер не запускался.
3. **Нет CMake/MSVC cl в PATH**; whisper.cpp используется как готовый бинарник, не собирается из исходников.
4. **GUI UIA Invoke** иногда блокирует Avalonia; автоматизация ведётся мышью/клавиатурой, продукт не затронут.

## 6. Следующие шаги

- [x] Release publish GUI + backend в `dist/`, проверить запуск.
- [ ] Проверить на чистом профиле Windows без .NET SDK.
- [x] Inno Setup installer + portable zip.
- [ ] Полная локализация RU/EN через ресурсы.
- [ ] SSE MCP mock test.
- [ ] Benchmark scheduler и MCP latency.
- [ ] Code signing (опционально).
