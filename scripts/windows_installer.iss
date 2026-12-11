; PulsePad Studio — Per-User Windows x64 Installer (Inno Setup 6)
; Compiled by scripts/package_windows_release.ps1 (local & GitHub Actions Release CI).
; Zero Admin UAC prompt required; preserves %LOCALAPPDATA%\PulsePadStudio profiles across upgrades/uninstalls.

#ifndef AppVersion
  #define AppVersion "2.3.2"
#endif
#ifndef StageDir
  #error "StageDir must be provided via /DStageDir=<path>"
#endif
#ifndef OutputDir
  #define OutputDir "."
#endif
#ifndef OutputBaseName
  #define OutputBaseName "PulsePad-Studio-Windows-x64-Setup"
#endif

[Setup]
AppId={{8C9E5B2A-7A4D-4F21-9D8C-4A7B1C6E2F90}
AppName=PulsePad Studio
AppVersion={#AppVersion}
VersionInfoVersion={#AppVersion}
AppVerName=PulsePad Studio {#AppVersion}
AppPublisher=Siddhesh Sinha
AppPublisherURL=https://github.com/siddhesh-sinha-ug-official1/pulsepad-studio
AppSupportURL=https://github.com/siddhesh-sinha-ug-official1/pulsepad-studio/issues
AppUpdatesURL=https://github.com/siddhesh-sinha-ug-official1/pulsepad-studio/releases
AppCopyright=Copyright (C) 2026 Siddhesh Sinha — GNU AGPL-3.0 / Commercial
DefaultDirName={localappdata}\Programs\PulsePad Studio
DefaultGroupName=PulsePad Studio
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
AppMutex=Local\PulsePadStudio_SingleInstance_v2
CloseApplications=yes
CloseApplicationsFilter=*.exe,*.dll
RestartApplications=no
LicenseFile=..\LICENSE
SetupIconFile=..\windows\runner\resources\app_icon.ico
UninstallDisplayIcon={app}\pulsepad_studio.exe
UninstallDisplayName=PulsePad Studio
OutputDir={#OutputDir}
OutputBaseFilename={#OutputBaseName}
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked
Name: "opencomponents"; Description: "Open Component & Driver Manager on first launch (ViGEmBus, HidHide, Updates)"; GroupDescription: "First-launch options:"; Flags: unchecked dontinheritcheck

[InstallDelete]
; Clear stale Flutter asset bundles on in-place upgrades (user profiles in %LOCALAPPDATA%\PulsePadStudio are untouched)
Type: filesandordirs; Name: "{app}\data\flutter_assets"

[Files]
Source: "{#StageDir}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{autoprograms}\PulsePad Studio"; Filename: "{app}\pulsepad_studio.exe"; WorkingDir: "{app}"
Name: "{autodesktop}\PulsePad Studio"; Filename: "{app}\pulsepad_studio.exe"; WorkingDir: "{app}"; Tasks: desktopicon

[Run]
Filename: "{app}\pulsepad_studio.exe"; Parameters: "{code:GetInteractiveLaunchParams}"; Description: "{cm:LaunchProgram,PulsePad Studio}"; Flags: nowait postinstall skipifsilent
Filename: "{app}\pulsepad_studio.exe"; Description: "{cm:LaunchProgram,PulsePad Studio}"; Flags: nowait skipifnotsilent; Check: ShouldLaunchAfterSilent

[Code]
const
  PulsePadAppMutex = 'Local\PulsePadStudio_SingleInstance_v2';

function WaitForAppMutexRelease(MaxWaitMs: Integer): Boolean;
var
  ElapsedMs: Integer;
begin
  ElapsedMs := 0;
  while CheckForMutexes(PulsePadAppMutex) and (ElapsedMs < MaxWaitMs) do
  begin
    Sleep(200);
    ElapsedMs := ElapsedMs + 200;
  end;
  Result := not CheckForMutexes(PulsePadAppMutex);
end;

function InitializeSetup(): Boolean;
var
  VcInstalled64: Cardinal;
  VcInstalled32: Cardinal;
  HasVcRuntime: Boolean;
begin
  if WizardSilent or (ExpandConstant('{param:LAUNCHAFTER|0}') = '1') then
    WaitForAppMutexRelease(15000);

  if not WizardSilent then
  begin
    VcInstalled64 := 0;
    VcInstalled32 := 0;
    HasVcRuntime :=
      (RegQueryDWordValue(HKLM64, 'SOFTWARE\Microsoft\VisualStudio\14.0\VC\Runtimes\x64', 'Installed', VcInstalled64) and (VcInstalled64 = 1)) or
      (RegQueryDWordValue(HKLM32, 'SOFTWARE\Microsoft\VisualStudio\14.0\VC\Runtimes\x64', 'Installed', VcInstalled32) and (VcInstalled32 = 1));
    if not HasVcRuntime then
    begin
      if MsgBox(
        'Microsoft Visual C++ Redistributable (x64) was not detected on this PC.' + #13#10 + #13#10 +
        'PulsePad Studio requires this free Microsoft runtime to start. You can install it from https://aka.ms/vs/17/release/vc_redist.x64.exe before launching.' + #13#10 + #13#10 +
        'Continue installing PulsePad Studio now?',
        mbConfirmation, MB_YESNO) = IDNO then
      begin
        Result := False;
        Exit;
      end;
    end;
  end;
  Result := True;
end;

function InitializeUninstall(): Boolean;
begin
  if UninstallSilent or (ExpandConstant('{param:WAITMUTEX|0}') = '1') then
    WaitForAppMutexRelease(15000);
  Result := True;
end;

function ShouldLaunchAfterSilent(): Boolean;
begin
  Result := ExpandConstant('{param:LAUNCHAFTER|0}') = '1';
end;

function GetInteractiveLaunchParams(Param: String): String;
begin
  if WizardIsTaskSelected('opencomponents') then
    Result := '--open-components'
  else
    Result := '';
end;
