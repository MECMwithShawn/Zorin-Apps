#ifndef AppVersion
  #define AppVersion "0.1.4"
#endif
#ifdef TestRoot
  #ifndef TestRegistry
    #define TestRegistry "Software\AxentraZipInstallerTest"
  #endif
  #define AppIdentity "{{BC605DD8-2CBF-445E-8DD6-4851813C357B}"
  #define InstallDir TestRoot + "\Installed"
  #define ProgramLinks TestRoot + "\Shortcuts\Programs"
  #define DesktopLinks TestRoot + "\Shortcuts\Desktop"
  #define ClassesRoot TestRegistry
  #define OutputFolder TestRoot
  #define OutputName "AxentraZip-test-Setup"
#else
  #define AppIdentity "{{C6B1A84C-71F7-4E6F-A56B-0B08318FDC25}"
  #define InstallDir "{localappdata}\Programs\Axentra Zip"
  #define ProgramLinks "{autoprograms}"
  #define DesktopLinks "{autodesktop}"
  #define ClassesRoot "Software\Classes"
  #define OutputFolder "dist"
  #define OutputName "AxentraZip-" + AppVersion + "-Setup"
#endif
[Setup]
AppId={#AppIdentity}
AppName=Axentra Zip
AppVersion={#AppVersion}
AppPublisher=Axentra
VersionInfoVersion={#AppVersion}
VersionInfoDescription=Axentra Zip Setup
SourceDir=..
DefaultDirName={#InstallDir}
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.17763
OutputDir={#OutputFolder}
OutputBaseFilename={#OutputName}
SetupIconFile=assets\zip.ico
UninstallDisplayIcon={app}\icons\zip-glass-v1.ico
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
#ifdef TestRoot
CreateUninstallRegKey=no
CloseApplications=no
ChangesAssociations=no
#else
CloseApplications=yes
ChangesAssociations=yes
#endif
RestartApplications=no
SetupLogging=yes

[Tasks]
Name: "desktopicon"; Description: "Create a desktop shortcut"; Flags: unchecked
Name: "explorer"; Description: "Add Open in Axentra Zip to archive right-click menus"; Flags: unchecked

[Files]
Source: "dist\portable\AxentraZip.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "dist\portable\engine\*"; DestDir: "{app}\engine"; Flags: ignoreversion recursesubdirs createallsubdirs
Source: "assets\zip.ico"; DestDir: "{app}\icons"; DestName: "zip-glass-v1.ico"; Flags: ignoreversion
Source: "README.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "THIRD-PARTY-NOTICES.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "axentra.app.json"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{#ProgramLinks}\Axentra Zip"; Filename: "{app}\AxentraZip.exe"; IconFilename: "{app}\icons\zip-glass-v1.ico"; AppUserModelID: "Axentra.Zip"
Name: "{#DesktopLinks}\Axentra Zip"; Filename: "{app}\AxentraZip.exe"; IconFilename: "{app}\icons\zip-glass-v1.ico"; Tasks: desktopicon

[Registry]
; Register an Open With application without changing the user's default archive app.
Root: HKCU; Subkey: "{#ClassesRoot}\Applications\AxentraZip.exe"; ValueType: string; ValueName: "FriendlyAppName"; ValueData: "Axentra Zip"; Flags: uninsdeletekey
Root: HKCU; Subkey: "{#ClassesRoot}\Applications\AxentraZip.exe\shell\open\command"; ValueType: string; ValueData: """{app}\AxentraZip.exe"" ""%1"""
Root: HKCU; Subkey: "{#ClassesRoot}\Applications\AxentraZip.exe\SupportedTypes"; ValueType: string; ValueName: ".zip"; ValueData: ""
Root: HKCU; Subkey: "{#ClassesRoot}\Applications\AxentraZip.exe\SupportedTypes"; ValueType: string; ValueName: ".7z"; ValueData: ""
Root: HKCU; Subkey: "{#ClassesRoot}\Applications\AxentraZip.exe\SupportedTypes"; ValueType: string; ValueName: ".rar"; ValueData: ""
#ifdef TestRoot
Root: HKCU; Subkey: "{#ClassesRoot}"; Flags: uninsdeletekey
#endif
#sub ArchiveMenu
Root: HKCU; Subkey: "{#ClassesRoot}\SystemFileAssociations\.{#Ext}\shell\AxentraZip"; ValueType: string; ValueData: "Open in Axentra Zip"; Tasks: explorer; Flags: uninsdeletekey
Root: HKCU; Subkey: "{#ClassesRoot}\SystemFileAssociations\.{#Ext}\shell\AxentraZip"; ValueType: string; ValueName: "Icon"; ValueData: "{app}\icons\zip-glass-v1.ico"; Tasks: explorer
Root: HKCU; Subkey: "{#ClassesRoot}\SystemFileAssociations\.{#Ext}\shell\AxentraZip\command"; ValueType: string; ValueData: """{app}\AxentraZip.exe"" ""%1"""; Tasks: explorer
#endsub
#define Ext "zip"
#emit ArchiveMenu
#define Ext "7z"
#emit ArchiveMenu
#define Ext "rar"
#emit ArchiveMenu
#define Ext "tar"
#emit ArchiveMenu

[Run]
Filename: "{app}\AxentraZip.exe"; Description: "Open Axentra Zip"; Flags: nowait postinstall skipifsilent

[Code]
function InitializeSetup(): Boolean;
var
  RuntimeVersion: String;
begin
  Result := True;
  if not RegQueryStringValue(HKLM32, 'SOFTWARE\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}', 'pv', RuntimeVersion) and
     not RegQueryStringValue(HKCU, 'SOFTWARE\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}', 'pv', RuntimeVersion) then
  begin
    // Windows 10/11 normally includes WebView2. The app also reports missing runtime
    // clearly on startup. Setup can be used offline and never downloads runtimes.
    Log('WebView2 runtime was not found in the standard registry locations.');
  end;
end;
