; Inno Setup script — build with:  iscc packaging\windows\axentra.iss
#define AppVersion GetEnv("AXENTRA_VERSION")
#if AppVersion == ""
  #define AppVersion "0.3.8"
#endif

[Setup]
AppId={{AA236E81-0A76-49D9-82D7-FAA09CAA0DB1}
AppName=Axentra PDF
AppVersion={#AppVersion}
AppPublisher=Axentra
UsePreviousAppDir=no
DefaultDirName={autopf}\Axentra\PDF
DefaultGroupName=Axentra PDF
UninstallDisplayIcon={app}\axentra.exe
OutputDir=..\..\dist
OutputBaseFilename=AxentraPDF-{#AppVersion}-Setup
SetupIconFile=..\icons\axentra.ico
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
; Always for all users: the default-PDF-app policy and Settings > Default apps need a machine-wide install
PrivilegesRequired=admin
ChangesAssociations=yes
; Upgrades: close a running Axentra (it saves open work for recovery first), install over the old version
; in place, reuse its folder, Start menu group and options, and reopen Axentra afterwards.
CloseApplications=force
RestartApplications=yes
DisableDirPage=auto
DisableProgramGroupPage=auto
UsePreviousTasks=yes
LicenseFile=..\..\LICENSE

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked
Name: "pdfassoc"; Description: "Open PDF files with Axentra PDF"; GroupDescription: "File associations:"
Name: "forcedefault"; Description: "Force Axentra PDF as the default PDF app for every user (Windows default-apps policy, applied at next sign-in)"; GroupDescription: "File associations:"

[Files]
Source: "..\..\dist\axentra\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs
Source: "default-associations.xml"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\icons\pdf-file-*.ico"; DestDir: "{app}\icons"; Flags: ignoreversion
Source: "preview-*.bmp"; Flags: dontcopy

[Icons]
Name: "{group}\Axentra PDF"; Filename: "{app}\axentra.exe"
Name: "{group}\Uninstall Axentra PDF"; Filename: "{uninstallexe}"
Name: "{autodesktop}\Axentra PDF"; Filename: "{app}\axentra.exe"; Tasks: desktopicon

[Registry]
Root: HKA; Subkey: "Software\Classes\.pdf\OpenWithProgids"; ValueType: string; ValueName: "AxentraPDF.Document"; ValueData: ""; Flags: uninsdeletevalue; Tasks: pdfassoc
Root: HKA; Subkey: "Software\Classes\AxentraPDF.Document"; ValueType: string; ValueName: ""; ValueData: "PDF Document"; Flags: uninsdeletekey; Tasks: pdfassoc
; PDF documents get their own file icon (the app keeps the Axentra icon); without one, the app's icon
Root: HKA; Subkey: "Software\Classes\AxentraPDF.Document\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\icons\pdf-file-flat.ico"; Tasks: pdfassoc; Check: PdfIcon('flat')
Root: HKA; Subkey: "Software\Classes\AxentraPDF.Document\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\icons\pdf-file-glossy.ico"; Tasks: pdfassoc; Check: PdfIcon('glossy')
Root: HKA; Subkey: "Software\Classes\AxentraPDF.Document\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\axentra.exe,0"; Tasks: pdfassoc; Check: PdfIcon('app')
Root: HKA; Subkey: "Software\Classes\AxentraPDF.Document\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\axentra.exe"" ""%1"""; Tasks: pdfassoc
Root: HKA; Subkey: "Software\Classes\Applications\axentra.exe\SupportedTypes"; ValueType: string; ValueName: ".pdf"; ValueData: ""; Tasks: pdfassoc
Root: HKA; Subkey: "Software\Classes\AxentraPDF.Document"; ValueType: string; ValueName: "FriendlyTypeName"; ValueData: "PDF Document"; Tasks: pdfassoc
; Capabilities + RegisteredApplications: what lists Axentra under Open with and Settings > Default apps
Root: HKA; Subkey: "Software\Axentra\Axentra PDF\Capabilities"; ValueType: string; ValueName: "ApplicationName"; ValueData: "Axentra PDF"; Flags: uninsdeletekey; Tasks: pdfassoc
Root: HKA; Subkey: "Software\Axentra\Axentra PDF\Capabilities"; ValueType: string; ValueName: "ApplicationDescription"; ValueData: "View, edit, convert, compress, sign and protect PDFs"; Tasks: pdfassoc
Root: HKA; Subkey: "Software\Axentra\Axentra PDF\Capabilities"; ValueType: string; ValueName: "ApplicationIcon"; ValueData: "{app}\axentra.exe,0"; Tasks: pdfassoc
Root: HKA; Subkey: "Software\Axentra\Axentra PDF\Capabilities\FileAssociations"; ValueType: string; ValueName: ".pdf"; ValueData: "AxentraPDF.Document"; Tasks: pdfassoc
Root: HKA; Subkey: "Software\RegisteredApplications"; ValueType: string; ValueName: "Axentra PDF"; ValueData: "Software\Axentra\Axentra PDF\Capabilities"; Flags: uninsdeletevalue; Tasks: pdfassoc
; Optional: Windows' default-associations policy makes Axentra the .pdf default for every user at sign-in
Root: HKLM; Subkey: "Software\Policies\Microsoft\Windows\System"; ValueType: string; ValueName: "DefaultAssociationsConfiguration"; ValueData: "{app}\default-associations.xml"; Flags: uninsdeletevalue; Tasks: forcedefault

[Run]
; Windows lets only the user choose the default app: this opens Settings at Axentra's "Set default" button
Filename: "{app}\axentra.exe"; Parameters: "--make-default"; Description: "Make Axentra PDF my default PDF app"; Flags: postinstall nowait skipifsilent runasoriginaluser; Tasks: pdfassoc and not forcedefault
Filename: "{app}\axentra.exe"; Description: "{cm:LaunchProgram,Axentra PDF}"; Flags: nowait postinstall skipifsilent

[Code]
const
  AppKey = 'Software\Microsoft\Windows\CurrentVersion\Uninstall\{AA236E81-0A76-49D9-82D7-FAA09CAA0DB1}_is1';
  UninstallRoot = 'Software\Microsoft\Windows\CurrentVersion\Uninstall';

var
  IconPage: TWizardPage;
  IconRadios: array[0..2] of TNewRadioButton;

function IconStyle(I: Integer): String;
begin
  case I of
    0: Result := 'flat';
    1: Result := 'glossy';
  else
    Result := 'app';
  end;
end;

function SelectedIconStyle: String;
var
  I: Integer;
begin
  Result := 'glossy';
  for I := 0 to 2 do
    if IconRadios[I].Checked then
      Result := IconStyle(I);
end;

function PdfIcon(Style: String): Boolean;
begin
  Result := SelectedIconStyle = Style;
end;

procedure IconImageClick(Sender: TObject);
begin
  IconRadios[TBitmapImage(Sender).Tag].Checked := True;
end;

// A page with a preview of each PDF file icon; the previous choice is preselected on upgrades.
procedure InitializeWizard;
var
  I: Integer;
  Img: TBitmapImage;
  Previous: String;
begin
  IconPage := CreateCustomPage(wpSelectTasks, 'PDF file icon',
    'Choose how PDF files look in File Explorer. You can change it later in Axentra PDF under ' +
    'File > Preferences > Windows.');
  Previous := GetPreviousData('PdfIcon', 'glossy');
  for I := 0 to 2 do
  begin
    ExtractTemporaryFile('preview-' + IconStyle(I) + '.bmp');
    Img := TBitmapImage.Create(IconPage);
    Img.Parent := IconPage.Surface;
    Img.Left := ScaleX(I * 130);
    Img.Top := ScaleY(8);
    Img.Width := ScaleX(96);
    Img.Height := ScaleY(96);
    Img.Stretch := True;
    Img.Bitmap.LoadFromFile(ExpandConstant('{tmp}\preview-' + IconStyle(I) + '.bmp'));
    Img.Tag := I;
    Img.Cursor := crHand;
    Img.OnClick := @IconImageClick;
    IconRadios[I] := TNewRadioButton.Create(IconPage);
    IconRadios[I].Parent := IconPage.Surface;
    IconRadios[I].Left := ScaleX(I * 130);
    IconRadios[I].Top := ScaleY(114);
    IconRadios[I].Width := ScaleX(120);
    case I of
      0: IconRadios[I].Caption := 'Flat';
      1: IconRadios[I].Caption := 'Glossy';
    else
      IconRadios[I].Caption := 'Axentra app icon';
    end;
    IconRadios[I].Checked := IconStyle(I) = Previous;
  end;
end;

procedure RegisterPreviousData(PreviousDataKey: Integer);
begin
  SetPreviousData(PreviousDataKey, 'PdfIcon', SelectedIconStyle);
end;

// An upgrade skips the licence page: it was accepted when Axentra was first installed. The icon page only
// matters when Axentra opens PDFs.
function ShouldSkipPage(PageID: Integer): Boolean;
begin
  Result := ((PageID = wpLicense) and (WizardForm.PrevAppDir <> '')) or
            ((IconPage <> nil) and (PageID = IconPage.ID) and not WizardIsTaskSelected('pdfassoc'));
end;

// Other copies of Axentra this installer can't upgrade: a "just for me" copy left by an earlier installer,
// and an MSI install. Only removed when the user agrees, and visibly (with the uninstallers' own progress).
procedure RemoveOtherInstalls;
var
  Keys, MsiProducts: TArrayOfString;
  I, Code: Integer;
  UserUninstaller, Name, Found: String;
begin
  Found := '';
  if RegQueryStringValue(HKCU, AppKey, 'UninstallString', UserUninstaller) then
    Found := Found + #13#10 + '  - Axentra PDF installed just for you';
  if RegGetSubkeyNames(HKLM64, UninstallRoot, Keys) then
    for I := 0 to GetArrayLength(Keys) - 1 do
      if (Copy(Keys[I], 1, 1) = '{') and
         RegQueryStringValue(HKLM64, UninstallRoot + '\' + Keys[I], 'DisplayName', Name) and
         (Name = 'Axentra PDF') then
      begin
        SetArrayLength(MsiProducts, GetArrayLength(MsiProducts) + 1);
        MsiProducts[GetArrayLength(MsiProducts) - 1] := Keys[I];
        Found := Found + #13#10 + '  - Axentra PDF installed from the MSI package';
      end;
  if Found = '' then
    exit;
  // Unattended installs never remove other software on their own.
  if WizardSilent then
    exit;
  if MsgBox('Another copy of Axentra PDF is installed:' + Found + #13#10#13#10 +
            'Having two copies can make PDFs open in the wrong one. Remove the other copy now? (Recommended)',
            mbConfirmation, MB_YESNO) <> IDYES then
    exit;
  if UserUninstaller <> '' then
    Exec(RemoveQuotes(UserUninstaller), '/SILENT /NORESTART', '', SW_SHOW, ewWaitUntilTerminated, Code);
  for I := 0 to GetArrayLength(MsiProducts) - 1 do
    Exec(ExpandConstant('{sys}\msiexec.exe'), '/x ' + MsiProducts[I] + ' /passive /norestart', '', SW_SHOW,
         ewWaitUntilTerminated, Code);
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  RemoveOtherInstalls;
  Result := '';
end;

// The default-apps policy applies when Windows next signs in.
procedure CurPageChanged(CurPageID: Integer);
begin
  if (CurPageID = wpFinished) and WizardIsTaskSelected('forcedefault') then
    WizardForm.FinishedLabel.Caption := WizardForm.FinishedLabel.Caption + #13#10#13#10 +
      'Sign out of Windows and back in to finish making Axentra PDF your default PDF app.';
end;
