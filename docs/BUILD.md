# Сборка и эксплуатация

> Проверено на Windows 11 x64, Rust 1.98.1 (MSVC), .NET SDK 10.0.401, Avalonia 12.2.1, NVIDIA RTX 3090 + RTX 3060.

## 1. Схема сборки

```mermaid
flowchart LR
    SRC["Rust workspace<br/>core/*"] -->|"cargo build --release"| EXE["target/release/davinci.exe"]
    UI["desktop/DaVinchi.Desktop"] -->|"dotnet publish -r win-x64"| GUI["DaVinchi.Desktop.exe<br/>self-contained"]
    EXE --> DIST["dist/DaVinchi-Dictator"]
    GUI --> DIST
    DIST -->|"scripts/package.ps1"| ZIP["portable zip"]
    ZIP -.->|"Inno Setup"| SETUP["installer (план)"]
```

## 2. Требования

| Компонент | Версия | Обязателен |
|---|---|---|
| Windows | 10/11 x64 | да |
| Rust | 1.85+ (проверено 1.98.1) | да, для сборки |
| MSVC linker | Visual Studio Build Tools | да, для Rust MSVC |
| .NET SDK | 10.0 | да, для GUI |
| Node.js | 20+ | только для mock-тестов |
| whisper.cpp server | готовый бинарник | для голоса |
| CUDA | драйвер NVIDIA | опционально, для GPU STT |

WSL2, Docker, Hyper-V не требуются.

## 3. Сборка core

```powershell
git clone https://github.com/Ydjin1984/davinchi-predator-harness
cd davinchi-predator-harness
cargo build --release -p davinci-cli
.\target\release\davinci.exe --version
```

Бинарник: `target/release/davinci.exe`.

## 4. Сборка GUI

```powershell
dotnet publish desktop/DaVinchi.Desktop/DaVinchi.Desktop.csproj ^
  -c Release -r win-x64 --self-contained true ^
  -p:PublishSingleFile=false -o dist/DaVinchi-Dictator
Copy-Item target/release/davinci.exe dist/DaVinchi-Dictator/davinci.exe
Copy-Item -Recurse desktop/DaVinchi.Desktop/Assets dist/DaVinchi-Dictator/Assets
```

GUI при старте ищет `davinci.exe` рядом с собой, затем в `target/release`, `target/debug`. Явный путь: переменная `DAVINCI_BIN`.

## 5. Первый запуск

```powershell
.\dist\DaVinchi-Dictator\DaVinchi.Desktop.exe
```

GUI запускает `davinci.exe serve` и ждёт `/api/health`. Конфигурация создаётся автоматически:

```text
%LOCALAPPDATA%\davinchi\DaVinchiDictator\data\config.json
```

Токен API находится в `config.json` (`api.token`). API слушает только `127.0.0.1:8477`.

### 5.1 Ручной запуск backend

```powershell
.\target\release\davinci.exe serve
```

### 5.2 CLI

```powershell
.\target\release\davinci.exe doctor
.\target\release\davinci.exe chat "Проверь систему" --agent orchestrator
.\target\release\davinci.exe task list
.\target\release\davinci.exe memory search "Rust"
```

## 6. Kibborg

| Порт | Поведение | Использование |
|---|---|---|
| 8091 | локальный ingress без ключа, `context_window=262144` | по умолчанию |
| 8083 | keyed proxy, без ключа HTTP 401 | только с ключом |

Конфигурация по умолчанию:

```json
{
  "id": "kibborg",
  "base_url": "http://127.0.0.1:8091/v1",
  "model": "Kibborg_Flash_v5.7",
  "context_window": 262144,
  "stream": true,
  "tool_calling": true
}
```

Сервер Kibborg не изменяется и не запускается этим приложением.

## 7. Whisper

```powershell
# Подставьте свой путь к сборке whisper.cpp (нужен whisper-server.exe из примеров).
$bin = "C:\tools\whisper.cpp\build\bin"
$model = "C:\tools\whisper.cpp\models\ggml-large-v3-turbo-q5_0.bin"
Start-Process "$bin\whisper-server.exe" -WorkingDirectory $bin -ArgumentList @(
  "-m", $model, "--host", "127.0.0.1", "--port", "8084", "-l", "ru"
)
```

Проверка:

```powershell
curl.exe -X POST http://127.0.0.1:8084/inference -F "file=@sample.wav" -F "language=ru" -F "response_format=json"
```

В настройках GUI/конфиге: `voice.whisper_server_url`, `voice.language`, `voice.push_to_talk_hotkey` (по умолчанию `Ctrl+Alt+Space`).

## 8. Тесты

```powershell
cargo test --workspace          # 50 тестов: 44 ядра + 6 CLI
cargo test -p davinci-core --test agent_loop
cargo test -p davinci-core --test mcp_stdio
cargo test -p davinci-core --test mcp_http
dotnet build desktop/DaVinchi.Desktop/DaVinchi.Desktop.csproj
```

Те же команды выполняет CI (`.github/workflows/ci.yml`) на Windows и Linux.

## 8a. Упаковка артефактов

```powershell
.\scripts\package.ps1           # portable zip + Setup.exe + SHA256SUMS.txt
.\scripts\package.ps1 -NoInstaller   # если Inno Setup не установлен
```

```bash
# Linux: нужны собранный runtime и опубликованный GUI под linux-x64
cargo build --release -p davinci-cli
dotnet publish desktop/DaVinchi.Desktop/DaVinchi.Desktop.csproj \
  -c Release -r linux-x64 --self-contained true -o dist/DaVinchi-Dictator
bash scripts/package-linux.sh --out dist
```

Обе команды читают версию из `Cargo.toml`, поэтому номер в пакете не расходится с номером в коде. Полный цикл выпуска — [RELEASING.md](RELEASING.md).

## 9. Переменные окружения

| Переменная | Значение |
|---|---|
| `DAVINCI_BIN` | путь к `davinci.exe` для GUI |
| `RUST_LOG` | `info`, `debug` |
| `DAVINCI_API_TOKEN` | не используется; токен в конфиге |

## 10. Обновление и удаление

- Portable: заменить каталог `dist/DaVinchi-Dictator`; данные остаются в `%LOCALAPPDATA%\davinchi\DaVinchiDictator`.
- Полное удаление: закрыть трей, удалить каталог приложения и каталог данных.
- Секреты удаляются вместе с SQLite; DPAPI-шифртекст без пользователя не читается.
