; Inno Setup 6 script for Brainstorm (Windows x64)
; Build via:
;   ISCC.exe /DMyAppVersion=0.1.0 /DBundleDir=..\dist\windows /DOutDir=..\dist /DOutBaseFilename=Brainstorm-0.1.0-windows-x64-setup scripts\brainstorm.iss

#ifndef MyAppVersion
  #define MyAppVersion "0.1.0"
#endif
#ifndef BundleDir
  #define BundleDir "..\dist\windows"
#endif
#ifndef OutDir
  #define OutDir "..\dist"
#endif
#ifndef OutBaseFilename
  #define OutBaseFilename "Brainstorm-" + MyAppVersion + "-windows-x64-setup"
#endif

[Setup]
AppId={{8C2F4E3B-6D1A-4F8B-9E2D-7B5A1C3E9F01}
AppName=Brainstorm
AppVersion={#MyAppVersion}
AppVerName=Brainstorm {#MyAppVersion}
AppPublisher=Philipp Hessberger
AppPublisherURL=https://github.com/PhilippHessberger/brainstorm
AppSupportURL=https://github.com/PhilippHessberger/brainstorm/issues
DefaultDirName={autopf}\Brainstorm
DefaultGroupName=Brainstorm
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir={#OutDir}
OutputBaseFilename={#OutBaseFilename}
Compression=lzma2/ultra64
SolidCompression=yes
WizardStyle=modern
ChangesAssociations=yes
UninstallDisplayIcon={app}\brainstorm.exe

[Languages]
Name: "german"; MessagesFile: "compiler:Languages\German.isl"
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"
Name: "fileassoc"; Description: ".brainstorm-Dateien mit Brainstorm verknüpfen"; GroupDescription: "Dateiverknüpfungen"

[Files]
Source: "{#BundleDir}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{group}\Brainstorm"; Filename: "{app}\brainstorm.exe"
Name: "{group}\{cm:UninstallProgram,Brainstorm}"; Filename: "{uninstallexe}"
Name: "{autodesktop}\Brainstorm"; Filename: "{app}\brainstorm.exe"; Tasks: desktopicon

[Registry]
Root: HKA; Subkey: "Software\Classes\.brainstorm"; ValueType: string; ValueName: ""; ValueData: "Brainstorm.Document"; Flags: uninsdeletevalue; Tasks: fileassoc
Root: HKA; Subkey: "Software\Classes\Brainstorm.Document"; ValueType: string; ValueName: ""; ValueData: "Brainstorm Canvas"; Flags: uninsdeletekey; Tasks: fileassoc
Root: HKA; Subkey: "Software\Classes\Brainstorm.Document\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\brainstorm.exe,0"; Tasks: fileassoc
Root: HKA; Subkey: "Software\Classes\Brainstorm.Document\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\brainstorm.exe"" ""%1"""; Tasks: fileassoc

[Run]
Filename: "{app}\brainstorm.exe"; Description: "{cm:LaunchProgram,Brainstorm}"; Flags: nowait postinstall skipifsilent
