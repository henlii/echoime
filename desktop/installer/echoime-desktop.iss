; SPDX-License-Identifier: GPL-3.0-or-later
; EchoIME Desktop (Windows) Inno Setup Installer Script

#define MyAppName "EchoIME 桌面端"
#define MyAppVersion "0.3.0"
#define MyAppPublisher "EchoIME Contributors"
#define MyAppExeName "echoime-companion.exe"

[Setup]
AppId={{7B6F5C42-2B8E-4E91-9A0E-3C8F7E8D2A19}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppPublisher={#MyAppPublisher}
DefaultDirName={localappdata}\EchoIME
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
OutputBaseFilename=EchoIME-Desktop-Setup-{#MyAppVersion}
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
CloseApplications=yes

[Languages]
Name: "chinesesimplified"; MessagesFile: "compiler:Languages\ChineseSimplified.isl"

[Tasks]
Name: "desktopicon"; Description: "创建桌面快捷方式"; GroupDescription: "附加任务:"
Name: "autostart"; Description: "开机自动在系统托盘启动 EchoIME 桌面端"; GroupDescription: "附加任务:"
Name: "sendto"; Description: "添加到资源管理器右键「发送到」菜单"; GroupDescription: "附加任务:"

[Files]
Source: "..\target\x86_64-pc-windows-gnu\release\{#MyAppExeName}"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{userprograms}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; Parameters: "--open-ui"
Name: "{userdesktop}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; Parameters: "--open-ui"; Tasks: desktopicon
Name: "{usersendto}\EchoIME 传文件"; Filename: "{app}\{#MyAppExeName}"; Parameters: "--send"; Tasks: sendto

[Registry]
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "EchoIME_Companion"; ValueData: """{app}\{#MyAppExeName}"""; Flags: uninsdeletevalue; Tasks: autostart

[Run]
Filename: "{app}\{#MyAppExeName}"; Parameters: "--open-ui"; Description: "立即启动 {#MyAppName}"; Flags: nowait postinstall skipifsilent

[Code]
procedure CurStepChanged(CurStep: TSetupStep);
var
  ResultCode: Integer;
begin
  if CurStep = ssInstall then
  begin
    Exec('taskkill.exe', '/F /IM {#MyAppExeName}', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
  end;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  ResultCode: Integer;
begin
  if CurUninstallStep = usUninstall then
  begin
    Exec('taskkill.exe', '/F /IM {#MyAppExeName}', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
  end;
end;
