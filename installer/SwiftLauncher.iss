#define AppName "Swift Launcher"
#ifndef AppVersion
  #error AppVersion must be supplied by the build workflow.
#endif

[Setup]
AppId={{7D1C3A82-7B7D-4F3C-8E4D-7C2B9D4F1A61}
AppName={#AppName}
AppVersion={#AppVersion}
AppPublisher=xannn0
DefaultDirName={localappdata}\Programs\Swift Launcher
DefaultGroupName=Swift Launcher
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64
ArchitecturesInstallIn64BitMode=x64
OutputDir=..\dist
OutputBaseFilename=Swift-Launcher-Setup-{#AppVersion}
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
UninstallDisplayIcon={app}\swift-launcher.exe
CloseApplications=yes
RestartApplications=no

[Files]
Source: "..\dist\swift-launcher-windows-x64.exe"; DestDir: "{app}"; DestName: "swift-launcher.exe"; Flags: ignoreversion
Source: "..\dist\swift-launcher-cli-windows-x64.exe"; DestDir: "{app}"; DestName: "swift-launcher-cli.exe"; Flags: ignoreversion

[Tasks]
Name: "desktopicon"; Description: "Create a desktop shortcut"; GroupDescription: "Additional shortcuts:"; Flags: unchecked

[Icons]
Name: "{group}\Swift Launcher"; Filename: "{app}\swift-launcher.exe"
Name: "{autodesktop}\Swift Launcher"; Filename: "{app}\swift-launcher.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\swift-launcher.exe"; Description: "Launch Swift Launcher"; Flags: postinstall nowait skipifsilent
