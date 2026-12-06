; Inno Setup 6 script. Build dist first: scripts\build.ps1
; Compile: iscc installer\DaVinchiDictator.iss
#define AppName "DaVinchi Dictator"
#define AppVersion "0.1.0"
#define AppPublisher "DaVinchi Dictator contributors"
#define AppExe "DaVinchi.Desktop.exe"

[Setup]
AppId={{8F1C2D3A-7B4E-4C9A-9E21-6D5A0B3C7E42}
AppName={#AppName}
AppVersion={#AppVersion}
AppPublisher={#AppPublisher}
DefaultDirName={localappdata}\Programs\{#AppName}
DefaultGroupName={#AppName}
OutputDir=..\dist
OutputBaseFilename=DaVinchi-Dictator-Setup
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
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