; Inno Setup 6 script for the Windows installer. Build it with scripts/package-windows.ps1, which
; stages nzbsweeper.exe, the bundled tools and their licenses and passes the defines below.
; Installs per user by default (no admin prompt); the first page offers "for all users" instead.

#ifndef AppVersion
  #error Pass /DAppVersion=x.y.z
#endif
#ifndef SourceDir
  #error Pass /DSourceDir=<staging folder with nzbsweeper.exe, tools\ and licenses\>
#endif
#ifndef OutputDir
  #define OutputDir "..\..\dist"
#endif

[Setup]
AppId={{988F4CC3-F8E9-4B2B-B2BA-46F2B2869C13}
AppName=NZBsweeper
AppVersion={#AppVersion}
AppVerName=NZBsweeper {#AppVersion}
AppPublisher=ceofraud
AppPublisherURL=https://github.com/ceofraud/NZBsweeper
AppSupportURL=https://github.com/ceofraud/NZBsweeper/issues
VersionInfoVersion={#AppVersion}
DefaultDirName={autopf}\NZBsweeper
DefaultGroupName=NZBsweeper
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog commandline
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
ChangesAssociations=yes
CloseApplications=yes
RestartApplications=no
SetupIconFile=..\icons\nzbsweeper.ico
UninstallDisplayIcon={app}\nzbsweeper.exe
UninstallDisplayName=NZBsweeper
WizardStyle=modern
Compression=lzma2/max
SolidCompression=yes
OutputDir={#OutputDir}
OutputBaseFilename=NZBsweeper-{#AppVersion}-windows-x64-setup

[Tasks]
Name: "associate"; Description: "Open .nzb files with NZBsweeper"; GroupDescription: "File types:"
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#SourceDir}\nzbsweeper.exe"; DestDir: "{app}"; Flags: ignoreversion
; par2.exe, 7z.exe and 7z.dll: the engine looks in tools\ next to the executable first.
Source: "{#SourceDir}\tools\*"; DestDir: "{app}\tools"; Flags: ignoreversion recursesubdirs
Source: "{#SourceDir}\licenses\*"; DestDir: "{app}\licenses"; Flags: ignoreversion recursesubdirs

[Icons]
Name: "{autoprograms}\NZBsweeper"; Filename: "{app}\nzbsweeper.exe"
Name: "{autodesktop}\NZBsweeper"; Filename: "{app}\nzbsweeper.exe"; Tasks: desktopicon

[Registry]
; Always listed under "Open with"; the default handler only when the task is ticked. HKA is HKCU for
; a per-user install and HKLM for an all-users one.
Root: HKA; Subkey: "Software\Classes\.nzb\OpenWithProgids"; ValueType: string; ValueName: "NZBsweeper.nzb"; ValueData: ""; Flags: uninsdeletevalue
Root: HKA; Subkey: "Software\Classes\.nzb"; ValueType: string; ValueName: ""; ValueData: "NZBsweeper.nzb"; Flags: uninsdeletevalue; Tasks: associate
Root: HKA; Subkey: "Software\Classes\NZBsweeper.nzb"; ValueType: string; ValueName: ""; ValueData: "NZB File"; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\NZBsweeper.nzb\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\nzbsweeper.exe,0"
Root: HKA; Subkey: "Software\Classes\NZBsweeper.nzb\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\nzbsweeper.exe"" ""%1"""
Root: HKA; Subkey: "Software\Classes\Applications\nzbsweeper.exe"; ValueType: string; ValueName: "FriendlyAppName"; ValueData: "NZBsweeper"; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\Applications\nzbsweeper.exe\SupportedTypes"; ValueType: string; ValueName: ".nzb"; ValueData: ""

[Run]
Filename: "{app}\nzbsweeper.exe"; Description: "{cm:LaunchProgram,NZBsweeper}"; Flags: nowait postinstall skipifsilent

; Settings, the queue and downloads are left alone on uninstall (%APPDATA%\NZBsweeper).
