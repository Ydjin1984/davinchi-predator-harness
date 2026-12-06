; Inno Setup 6 script. Build dist first: scripts\build.ps1
; Compile: iscc installer\DaVinchiDictator.iss
#define AppName "DaVinchi Dictator"
#define AppVersion "0.1.0"
#define AppPublisher "DaVinchi Dictator contributors"
#define AppExe "DaVinchi.Desktop.exe"

[Setup]
AppId={{7A8E5C1B-2F4D-4D9A-9C3E-DAVINCHI0001}
AppName={#AppName}
AppVersion={#AppVersion}
AppPublisher={#AppPublisher}
DefaultDirName={autopf}\{#AppName}
DefaultGroupName={#AppName}
OutputDir=..\dist
OutputBaseFilename=DaVinchi-Dictator-Setup
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
PrivilegesRequired=lowest

[Files]
Source: "..\dist\DaVinchi-Dictator\*"; DestDir: "{app}"; Flags: recursesubdirs createallsubdirs

[Icons]
Name: "{group}\{#AppName}"; Filename: "{app}\{#AppExe}"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExe}"; Tasks: desktopicon

[Tasks]
Name: "desktopicon"; Description: "Создать ярлык на рабочем столе"; GroupDescription: "Дополнительно:"

[Run]
Filename: "{app}\{#AppExe}"; Description: "Запустить {#AppName}"; Flags: nowait postinstall skipifsilent
