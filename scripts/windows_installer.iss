; PulsePad Studio — Per-User Windows x64 Installer (Inno Setup 6)
; Compiled by scripts/package_windows_release.ps1 (local & GitHub Actions Release CI).
; Zero Admin UAC prompt required; preserves %LOCALAPPDATA%\PulsePadStudio profiles across upgrades/uninstalls.

#ifndef AppVersion
  #define AppVersion "2.2.0"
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
AppCopyright=Copyright (C) 2026 Siddhesh Sinha. All rights reserved.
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

[InstallDelete]
; Clear stale Flutter asset bundles on in-place upgrades (user profiles in %LOCALAPPDATA%\PulsePadStudio are untouched)
Type: filesandordirs; Name: "{app}\data\flutter_assets"

[Files]
Source: "{#StageDir}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{autoprograms}\PulsePad Studio"; Filename: "{app}\pulsepad_studio.exe"; WorkingDir: "{app}"
Name: "{autodesktop}\PulsePad Studio"; Filename: "{app}\pulsepad_studio.exe"; WorkingDir: "{app}"; Tasks: desktopicon

[Run]
Filename: "{app}\pulsepad_studio.exe"; Description: "{cm:LaunchProgram,PulsePad Studio}"; Flags: nowait postinstall skipifsilent
