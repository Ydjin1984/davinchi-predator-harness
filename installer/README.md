# Installer

```mermaid
flowchart LR
    B["scripts/build.ps1"] --> D["dist/DaVinchi-Dictator"]
    D --> I["iscc installer/DaVinchiDictator.iss"]
    I --> S["DaVinchi-Predator-Harness-Setup.exe"]
```

1. Соберите `scripts\build.ps1`.
2. Установите Inno Setup 6.
3. Выполните `iscc installer\DaVinchiDictator.iss`.
4. Готовый установщик: `dist\DaVinchi-Predator-Harness-Setup.exe`.

Подпись кода не настроена. Для распространения добавьте `signtool` и сертификат.
