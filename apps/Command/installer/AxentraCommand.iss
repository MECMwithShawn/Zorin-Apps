; Axentra Command installer (Inno Setup 6). Installs under Program Files\Axentra; administrator rights required.
; build.ps1 passes /DAppVersion=<version from Cargo.toml>.
#define AppName "Axentra Command"
#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#define AppExe "AxentraCommand.exe"

[Setup]
AppId={{6F3B2C1D-8A4E-4F7B-9C2D-1E5A7B3C9D20}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
AppPublisher=Axentra
AppPublisherURL=https://github.com/MECMwithShawn/Axentra-Software
VersionInfoVersion={#AppVersion}
VersionInfoProductName={#AppName}
VersionInfoDescription={#AppName} Setup
UsePreviousAppDir=no
DefaultDirName={autopf}\Axentra\Command
DisableProgramGroupPage=yes
DisableDirPage=yes
PrivilegesRequired=admin
OutputDir=..\dist
OutputBaseFilename=AxentraCommand-{#AppVersion}-Setup
SetupIconFile=..\assets\command.ico
UninstallDisplayIcon={app}\icons\command-glass-precision-v1.ico
UninstallDisplayName={#AppName}
Compression=lzma2/ultra64
SolidCompression=yes
WizardStyle=modern
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.17763
CloseApplications=yes
RestartApplications=no

[Tasks]
Name: "desktopicon"; Description: "Create a &desktop shortcut"; GroupDescription: "Shortcuts:"
Name: "startup"; Description: "Start Axentra Command in the tray when I sign in"; GroupDescription: "Startup:"

[Files]
Source: "..\target\release\{#AppExe}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\assets\command.ico"; DestDir: "{app}\icons"; DestName: "command-glass-precision-v1.ico"; Flags: ignoreversion
Source: "..\docs\CHANGELOG.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\docs\ADDING-APPS.md"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\{#AppExe}"; IconFilename: "{app}\icons\command-glass-precision-v1.ico"; AppUserModelID: "Axentra.Command"; Flags: runmaximized
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExe}"; IconFilename: "{app}\icons\command-glass-precision-v1.ico"; Tasks: desktopicon; Flags: runmaximized

[Registry]
; Same entry as the app's Settings > Start with Windows switch.
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "{#AppName}"; ValueData: """{app}\{#AppExe}"" --background"; Tasks: startup; Flags: uninsdeletevalue

[Run]
Filename: "{app}\{#AppExe}"; Description: "Open {#AppName} now"; Flags: nowait postinstall skipifsilent runmaximized

[UninstallRun]
Filename: "{sys}\taskkill.exe"; Parameters: "/F /IM {#AppExe}"; Flags: runhidden; RunOnceId: "StopApp"

[UninstallDelete]
Type: filesandordirs; Name: "{localappdata}\Axentra\Command\WebView2"
