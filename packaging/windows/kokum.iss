; The installer, made with Inno Setup by build.sh. For the current user only, so it needs no administrator.
#define Version GetEnv("KOKUM_VERSION")
#define Files GetEnv("KOKUM_FILES")
#define Page "https://github.com/ninjakasav/Kokum-Music-Player"

[Setup]
; Never change it: an update finds the older version by it.
AppId={{6E0B7C58-3A0D-4C0B-9C52-7D1B6B0E5F2A}
AppName=Kokum
AppVersion={#Version}
AppVerName=Kokum {#Version}
AppPublisher=ninjakasav
AppPublisherURL={#Page}
AppSupportURL={#Page}/issues
AppUpdatesURL={#Page}/releases
VersionInfoVersion={#Version}
DefaultDirName={autopf}\Kokum
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
; Windows 10 of 2018, the oldest one with everything that Kokum uses.
MinVersion=10.0.17763
; Kokum may be in the tray, where it doesn't end when it is asked to close its window.
CloseApplications=force
RestartApplications=no
SetupIconFile=kokum.ico
UninstallDisplayIcon={app}\kokum.exe
WizardStyle=modern
Compression=lzma2
SolidCompression=yes
OutputDir=..\..\dist
OutputBaseFilename=kokum-{#Version}-windows-x86_64-setup

[Tasks]
Name: desktop; Description: "{cm:CreateDesktopIcon}"; Flags: unchecked

[InstallDelete]
; Libraries that the new version doesn't have anymore.
Type: files; Name: "{app}\*.dll"
Type: filesandordirs; Name: "{app}\licenses"

[Files]
Source: "{#Files}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs

[Icons]
; The id is the one in identity.rs. Windows takes the name in its media controls from here.
Name: "{autoprograms}\Kokum"; Filename: "{app}\kokum.exe"; AppUserModelID: "ninjakasav.Kokum"
Name: "{autodesktop}\Kokum"; Filename: "{app}\kokum.exe"; AppUserModelID: "ninjakasav.Kokum"; Tasks: desktop

[Run]
Filename: "{app}\kokum.exe"; Description: "{cm:LaunchProgram,Kokum}"; Flags: nowait postinstall skipifsilent

[UninstallRun]
; Its files can't be removed while it runs.
Filename: "{sys}\taskkill.exe"; Parameters: "/F /IM kokum.exe"; Flags: runhidden; RunOnceId: "Quit"
