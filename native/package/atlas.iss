; the installer for atlas: one file, one button, no administrator. it only puts the program in place; atlas asks for the
; rest itself. built by build.ps1, which passes Source and Version
#ifndef Version
  #error run build.ps1 instead of compiling this file directly
#endif

[Setup]
AppId={{6E0C6E5B-6C2B-4C0E-9B0B-2F5C0A6E21D4}
AppName=Atlas
AppVersion={#Version}
AppPublisher=Atlas
AppPublisherURL=https://github.com/phonehseng/atlas
VersionInfoVersion={#Version}
DefaultDirName={localappdata}\Programs\Atlas
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
; the oldest windows with everything atlas draws with
MinVersion=10.0.17763
OutputDir={#Out}
OutputBaseFilename=Atlas-Setup
SetupIconFile=..\assets\atlas.ico
UninstallDisplayIcon={app}\Atlas.exe
UninstallDisplayName=Atlas
WizardStyle=modern dark
Compression=lzma2/ultra64
SolidCompression=yes
LZMAUseSeparateProcess=yes
; nothing to decide, so nothing is asked
DisableWelcomePage=yes
DisableDirPage=yes
DisableProgramGroupPage=yes
DisableReadyPage=no
CloseApplications=yes
RestartApplications=no

[Messages]
ReadyLabel1=Atlas is ready to be installed.
ReadyLabel2b=Click Install. It takes a few seconds.

[Files]
Source: "{#Source}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs

[Icons]
Name: "{autoprograms}\Atlas"; Filename: "{app}\Atlas.exe"
Name: "{autodesktop}\Atlas"; Filename: "{app}\Atlas.exe"

[Run]
Filename: "{app}\Atlas.exe"; Description: "Open Atlas"; Flags: nowait postinstall skipifsilent
