# Выпуск версии

Релиз собирается на GitHub Actions: пуш тега `v*` запускает `.github/workflows/release.yml`, который собирает все артефакты и сам публикует их в раздел Releases. Локальная машина для этого не нужна.

## 1. Как это устроено

```mermaid
flowchart TD
    T["git tag v0.5.0<br/>git push origin v0.5.0"] --> W["workflow: Release"]
    W --> WIN["job windows-latest"]
    W --> LNX["job ubuntu-24.04"]
    WIN --> W1["cargo build --release"]
    WIN --> W2["dotnet publish -r win-x64"]
    WIN --> W3["Inno Setup + portable zip"]
    LNX --> L1["cargo build --release"]
    LNX --> L2["dotnet publish -r linux-x64"]
    LNX --> L3["dpkg-deb → .deb"]
    W1 --> PUB
    W2 --> PUB
    W3 --> PUB
    L1 --> PUB
    L2 --> PUB
    L3 --> PUB["job publish<br/>SHA256SUMS.txt + тело из CHANGELOG"]
    PUB --> R["GitHub Release v0.5.0"]
```

| Job | Что делает | Результат |
|---|---|---|
| `windows` | Rust MSVC, Avalonia `win-x64`, Inno Setup 6 | `DaVinchi-Predator-Harness-Setup.exe`, `DaVinchi-Predator-Harness-portable.zip` |
| `linux` | Rust GNU, Avalonia `linux-x64`, `scripts/package-linux.sh` | `DaVinchi-Predator-Harness-linux-x64.deb` |
| `publish` | скачивает оба набора, считает суммы, берёт текст из `CHANGELOG.md` | релиз и `SHA256SUMS.txt` |

Имена файлов стабильны и не содержат версии: на них смотрят README и ссылка `releases/latest/download/...`.

## 2. Где живёт номер версии

Номер записан в четырёх местах, поэтому меняется только скриптом.

| Файл | Поле | Кто использует |
|---|---|---|
| `Cargo.toml` | `[workspace.package] version` | Rust-крейты, `davinci --version`, имя версии в `cargo test` |
| `Cargo.lock` | версии трёх workspace-крейтов | пересобирается скриптом |
| `desktop/DaVinchi.Desktop/DaVinchi.Desktop.csproj` | `Version`, `AssemblyVersion`, `FileVersion` | свойства EXE, панель «О программе» |
| `installer/DaVinchiDictator.iss` | `#define AppVersion` | только ручная сборка: CI передаёт `/DAppVersion` |

```powershell
.\scripts\bump-version.ps1 0.5.0
```

Скрипт правит все четыре места, обновляет `Cargo.lock`, предупреждает, если в `CHANGELOG.md` нет раздела для новой версии, и печатает команды для коммита и тега. Он ничего не коммитит и не пушит.

## 3. Порядок выпуска

```powershell
# 1. Номер во всех файлах
.\scripts\bump-version.ps1 0.5.0

# 2. Раздел в CHANGELOG.md (заголовок строго "## [0.5.0] — ГГГГ-ММ-ДД")
#    Именно этот текст попадёт в описание релиза, поэтому пишите его для людей.

# 3. Проверки
cargo test --workspace
dotnet build desktop/DaVinchi.Desktop/DaVinchi.Desktop.csproj -c Release

# 4. Коммит и тег
git add -A
git commit -m "release: 0.5.0"
git tag -a v0.5.0 -m "DaVinchi Predator Harness 0.5.0"
git push origin master --follow-tags
```

Пуш тега — единственное, что нужно для релиза. Дальше:

```powershell
# прогресс (публичный репозиторий — токен не нужен)
Invoke-RestMethod "https://api.github.com/repos/Ydjin1984/davinchi-predator-harness/actions/runs?per_page=3" |
  Select-Object -ExpandProperty workflow_runs |
  Select-Object name, head_branch, status, conclusion
```

## 4. Проверка релиза

```powershell
$r = Invoke-RestMethod "https://api.github.com/repos/Ydjin1984/davinchi-predator-harness/releases/latest"
$r.tag_name
$r.assets | Select-Object name, size
```

Ожидаемый набор: три артефакта и `SHA256SUMS.txt`. Для проверки скачанного файла:

```powershell
(Get-FileHash .\DaVinchi-Predator-Harness-Setup.exe -Algorithm SHA256).Hash.ToLower()
```

```bash
sha256sum -c SHA256SUMS.txt    # Linux/macOS
```

## 5. Пересборка без переноса тега

Если артефакты нужно пересобрать (например, обновился раннер), запустите workflow вручную и передайте тег:

```powershell
# вариант через веб-интерфейс: Actions → Release → Run workflow → tag: v0.5.0
```

`workflow_dispatch` принимает `tag`; существующий релиз обновляется, старые ассеты заменяются. Если поле оставить пустым, работу получит текущая ветка и job `publish` остановится на проверке «`TAGNAME` не является тегом версии» — так случайно не создаётся релиз с именем ветки.

## 6. Если что-то упало

| Симптом | Причина | Что делать |
|---|---|---|
| `dpkg-deb: not found` | сборка не на Debian-раннере | Linux-job обязан идти на `ubuntu-*`; локально нужен `dpkg` |
| `missing GUI payload` | `dotnet publish` ушёл в другой `-o` | путь по умолчанию — `dist/DaVinchi-Dictator`, либо передайте `--gui` |
| `Inno Setup 6 (ISCC.exe) not found` | установщик не стоит на машине | CI ставит его через `choco`; локально ставьте Inno Setup 6 или `-NoInstaller` |
| Linux-тесты падают на `alsa` | нет заголовков ALSA | `sudo apt-get install libasound2-dev pkg-config` |
| В релизе пустое описание | в `CHANGELOG.md` нет раздела `## [X.Y.Z]` | добавьте раздел и пересоберите релиз |

## 7. Что делать не нужно

- Не собирайте артефакты руками и не загружайте их в релиз: CI делает это из тега, а ручная загрузка расходится с кодом.
- Не поднимайте версию в одном файле из четырёх: `bump-version.ps1` существует именно для этого.
- Не переименовывайте артефакты: ссылки `releases/latest/download/<имя>` перестанут работать.
