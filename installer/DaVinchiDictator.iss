; Inno Setup 6 script. Build dist first: scripts\build.ps1
; Compile: iscc installer\DaVinchiDictator.iss
;   or   : iscc /DAppVersion=0.5.0 installer\DaVinchiDictator.iss
; CI passes /DAppVersion from Cargo.toml so the installer version cannot drift
; from the crate version; the literal below is the fallback for a manual build.
#ifndef AppVersion
#define AppVersion "0.8.2"
#endif
#define AppName "DaVinchi Predator Harness"
#define AppPublisher "DaVinchi Predator Harness contributors"
#define AppExe "DaVinchi.Desktop.exe"

[Setup]
AppId={{C4A9E2B1-7F3D-4A6C-9B52-1E8D0F7A3C64}
AppName={#AppName}
AppVersion={#AppVersion}
AppPublisher={#AppPublisher}
DefaultDirName={localappdata}\Programs\{#AppName}
DefaultGroupName={#AppName}
OutputDir=..\dist
OutputBaseFilename=DaVinchi-Predator-Harness-Setup
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
SetupIconFile=..\desktop\DaVinchi.Desktop\Assets\app.ico
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog

[Files]
Source: "..\dist\DaVinchi-Dictator\*"; DestDir: "{app}"; Flags: recursesubdirs createallsubdirs

[Icons]
Name: "{group}\{#AppName}"; Filename: "{app}\{#AppExe}"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExe}"; Tasks: desktopicon

[Tasks]
Name: "desktopicon"; Description: "Создать ярлык на рабочем столе"; GroupDescription: "Дополнительно:"

[Run]
Filename: "{app}\{#AppExe}"; Description: "Запустить {#AppName}"; Flags: nowait postinstall skipifsilent