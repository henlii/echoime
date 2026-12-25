; SPDX-License-Identifier: GPL-3.0-or-later
; EchoIME Windows Independent IME Inno Setup 6 Installer Script

#define MyAppName "EchoIME 输入法"
#ifndef MyAppVersion
  #define MyAppVersion "0.4.20"
#endif
#ifndef TsfSrcSha
  #define TsfSrcSha ""
#endif
#define MyAppPublisher "EchoIME Contributors"
#define MyAppExeName "echoime-companion.exe"

[Setup]
AppId={{7B6F5C42-2B8E-4E91-9A0E-3C8F7E8D2A19}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppPublisher={#MyAppPublisher}
DefaultDirName={autopf}\EchoIME
DisableProgramGroupPage=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
PrivilegesRequired=admin
SetupIconFile=..\assets\echoime.ico
LicenseFile=..\..\LICENSE
OutputDir=..\dist
OutputBaseFilename=EchoIME-Windows-Setup-{#MyAppVersion}
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
CloseApplications=yes
CloseApplicationsFilter=echoime-companion.exe
RestartApplications=no

[Languages]
Name: "chinesesimplified"; MessagesFile: "compiler:Languages\ChineseSimplified.isl"

[Tasks]
Name: "registerime"; Description: "注册为 Windows 系统输入法（TSF 64/32 位）"; GroupDescription: "输入法集成:"
Name: "autostart"; Description: "开机自动启动 EchoIME 服务"; GroupDescription: "附加任务:"
Name: "desktopicon"; Description: "创建桌面快捷方式"; GroupDescription: "附加任务:"; Flags: unchecked
Name: "sendto"; Description: "添加到资源管理器右键「发送到」菜单"; GroupDescription: "附加任务:"
Name: "contextmenu"; Description: "添加到资源管理器右键菜单「使用回响输入法传输」"; GroupDescription: "附加任务:"; Flags: unchecked

[Dirs]
Name: "{app}\wowtype-data"

[Files]
Source: "..\dist\EchoIME-Windows-x64\{#MyAppExeName}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\dist\EchoIME-Windows-x64\WebView2Loader.dll"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\dist\EchoIME-Windows-x64\wowtype-data\*"; DestDir: "{app}\wowtype-data"; Flags: ignoreversion recursesubdirs createallsubdirs
Source: "..\dist\EchoIME-Windows-x64\echoime-tsf-x64.dll"; DestDir: "{app}"; Flags: ignoreversion restartreplace uninsrestartdelete; Check: NeedCopyTsf64
Source: "..\dist\EchoIME-Windows-x64\echoime-tsf-x86.dll"; DestDir: "{app}"; Flags: ignoreversion restartreplace uninsrestartdelete; Check: NeedCopyTsf86
Source: "..\dist\EchoIME-Windows-x64\tsf.sha256"; DestDir: "{app}"; Flags: ignoreversion; Check: NeedWriteTsfSha
Source: "..\dist\EchoIME-Windows-x64\echoime.ico"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\dist\EchoIME-Windows-x64\NOTICE"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\dist\EchoIME-Windows-x64\LICENSE"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; Parameters: "--open-ui"; IconFilename: "{app}\echoime.ico"
Name: "{autodesktop}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; Parameters: "--open-ui"; IconFilename: "{app}\echoime.ico"; Tasks: desktopicon
Name: "{usersendto}\EchoIME 传文件"; Filename: "{app}\{#MyAppExeName}"; Parameters: "--send"; IconFilename: "{app}\echoime.ico"; Tasks: sendto

[Registry]
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "EchoIME_Companion"; ValueData: """{app}\{#MyAppExeName}"""; Flags: uninsdeletevalue; Tasks: autostart
Root: HKCU; Subkey: "Software\Classes\*\shell\EchoIMESendFile"; ValueType: string; ValueName: ""; ValueData: "使用回响输入法传输"; Flags: uninsdeletekey; Tasks: contextmenu
Root: HKCU; Subkey: "Software\Classes\*\shell\EchoIMESendFile"; ValueType: string; ValueName: "Icon"; ValueData: "{app}\echoime.ico"; Flags: uninsdeletekey; Tasks: contextmenu
Root: HKCU; Subkey: "Software\Classes\*\shell\EchoIMESendFile\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#MyAppExeName}"" --send ""%1"""; Flags: uninsdeletekey; Tasks: contextmenu
Root: HKCU; Subkey: "Software\Classes\*\shell\EchoIMESendFile"; Flags: uninsdeletekey dontcreatekey

[Run]
Filename: "{sys}\regsvr32.exe"; Parameters: "/s ""{app}\echoime-tsf-x64.dll"""; Flags: runhidden waituntilterminated; Tasks: registerime; Check: NeedRegisterTsf64
Filename: "{syswow64}\regsvr32.exe"; Parameters: "/s ""{app}\echoime-tsf-x86.dll"""; Flags: runhidden waituntilterminated; Tasks: registerime; Check: NeedRegisterTsf86
Filename: "{sys}\netsh.exe"; Parameters: "advfirewall firewall delete rule name=""EchoIME Direct Transfer"""; Flags: runhidden waituntilterminated
Filename: "{sys}\netsh.exe"; Parameters: "advfirewall firewall add rule name=""EchoIME Direct Transfer"" dir=in action=allow program=""{app}\{#MyAppExeName}"" enable=yes"; Flags: runhidden waituntilterminated
Filename: "{app}\{#MyAppExeName}"; Parameters: "{code:GetInteractiveRunParams}"; Description: "立即启动 {#MyAppName}"; Flags: nowait postinstall skipifsilent runasoriginaluser
Filename: "{app}\{#MyAppExeName}"; Parameters: "{code:GetSilentRunParams}"; Flags: nowait skipifnotsilent runasoriginaluser

[UninstallRun]
Filename: "taskkill.exe"; Parameters: "/F /IM {#MyAppExeName}"; Flags: runhidden waituntilterminated; RunOnceId: "KillEchoIme"
Filename: "schtasks.exe"; Parameters: "/Delete /TN ""EchoIME_AutoUpdate"" /F"; Flags: runhidden waituntilterminated; RunOnceId: "DelAutoUpdateTask"
Filename: "{sys}\netsh.exe"; Parameters: "advfirewall firewall delete rule name=""EchoIME Direct Transfer"""; Flags: runhidden waituntilterminated; RunOnceId: "DelFirewallRule"
Filename: "{sys}\regsvr32.exe"; Parameters: "/u /s ""{app}\echoime-tsf-x64.dll"""; Flags: runhidden waituntilterminated; RunOnceId: "UnregTsf64"
Filename: "{syswow64}\regsvr32.exe"; Parameters: "/u /s ""{app}\echoime-tsf-x86.dll"""; Flags: runhidden waituntilterminated; RunOnceId: "UnregTsf32"

[Code]
const
  ECHOIME_CLSID = '{E7B4A912-3C8E-4F21-9A5D-6E1F8C2B4D10}';
  ECHOIME_PROFILE_GUID = '{4A2D8E65-7B19-4C3A-8E0F-1D9C5B7A3E21}';

var
  Tsf64NeedsCopy: Boolean;
  Tsf86NeedsCopy: Boolean;
  Tsf64NeedsRegister: Boolean;
  Tsf86NeedsRegister: Boolean;

function ReadTrimmedSha(const Path: String): String;
var
  Raw: AnsiString;
begin
  Result := '';
  if FileExists(Path) and LoadStringFromFile(Path, Raw) then
    Result := Lowercase(Trim(String(Raw)));
end;

function IsTsfRegistered(RootKey: Integer; const ExpectedDllPath: String): Boolean;
var
  RegisteredPath: String;
  InprocKey, TipProfileKey: String;
begin
  Result := False;
  InprocKey := 'SOFTWARE\Classes\CLSID\' + ECHOIME_CLSID + '\InprocServer32';
  if not RegQueryStringValue(RootKey, InprocKey, '', RegisteredPath) then
    Exit;
  if CompareText(RemoveQuotes(Trim(RegisteredPath)), RemoveQuotes(Trim(ExpectedDllPath))) <> 0 then
    Exit;
  TipProfileKey := 'SOFTWARE\Microsoft\CTF\TIP\' + ECHOIME_CLSID + '\LanguageProfile\0x00000804\' + ECHOIME_PROFILE_GUID;
  if not RegKeyExists(HKLM64, TipProfileKey) then
    Exit;
  Result := True;
end;

procedure ComputeTsfUpdateFlags;
var
  Expected, Installed, Dll64Path, Dll86Path: String;
  Changed: Boolean;
begin
  Expected := Lowercase(Trim('{#TsfSrcSha}'));
  Installed := ReadTrimmedSha(ExpandConstant('{app}\tsf.sha256'));
  Changed := (Expected = '') or (Installed <> Expected);
  Dll64Path := ExpandConstant('{app}\echoime-tsf-x64.dll');
  Dll86Path := ExpandConstant('{app}\echoime-tsf-x86.dll');
  Tsf64NeedsCopy := Changed or (not FileExists(Dll64Path));
  Tsf86NeedsCopy := Changed or (not FileExists(Dll86Path));
  Tsf64NeedsRegister := Tsf64NeedsCopy or (not IsTsfRegistered(HKLM64, Dll64Path));
  Tsf86NeedsRegister := Tsf86NeedsCopy or (not IsTsfRegistered(HKLM32, Dll86Path));
end;

function NeedCopyTsf64: Boolean;
begin
  Result := Tsf64NeedsCopy;
end;

function NeedCopyTsf86: Boolean;
begin
  Result := Tsf86NeedsCopy;
end;

function NeedRegisterTsf64: Boolean;
begin
  Result := Tsf64NeedsRegister;
end;

function NeedRegisterTsf86: Boolean;
begin
  Result := Tsf86NeedsRegister;
end;

function GetInteractiveRunParams(Param: String): String;
begin
  if WizardIsTaskSelected('registerime') then
    Result := '--open-ui --activate-ime'
  else
    Result := '--open-ui';
end;

function GetSilentRunParams(Param: String): String;
begin
  if WizardIsTaskSelected('registerime') then
    Result := '--after-update --activate-ime'
  else
    Result := '--after-update';
end;

function NeedWriteTsfSha: Boolean;
begin
  Result := Tsf64NeedsCopy or Tsf86NeedsCopy or (not FileExists(ExpandConstant('{app}\tsf.sha256')));
end;

function XmlEscape(const S: String): String;
begin
  Result := S;
  StringChangeEx(Result, '&', '&amp;', True);
  StringChangeEx(Result, '<', '&lt;', True);
  StringChangeEx(Result, '>', '&gt;', True);
  StringChangeEx(Result, '"', '&quot;', True);
  StringChangeEx(Result, '''', '&apos;', True);
end;

procedure RegisterAutoUpdateTask;
var
  XmlPath, Domain, UserId, ExePath, Xml: String;
  ResultCode: Integer;
begin
  Domain := GetEnv('USERDOMAIN');
  if Domain <> '' then
    UserId := Domain + '\' + GetUserNameString
  else
    UserId := GetUserNameString;
  ExePath := ExpandConstant('{app}\{#MyAppExeName}');
  Xml :=
    '<?xml version="1.0" encoding="UTF-8"?>' + #13#10 +
    '<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">' + #13#10 +
    '  <RegistrationInfo><Description>EchoIME On-Demand Silent Updater</Description></RegistrationInfo>' + #13#10 +
    '  <Triggers />' + #13#10 +
    '  <Principals>' + #13#10 +
    '    <Principal id="Author">' + #13#10 +
    '      <UserId>' + XmlEscape(UserId) + '</UserId>' + #13#10 +
    '      <LogonType>InteractiveToken</LogonType>' + #13#10 +
    '      <RunLevel>HighestAvailable</RunLevel>' + #13#10 +
    '    </Principal>' + #13#10 +
    '  </Principals>' + #13#10 +
    '  <Settings>' + #13#10 +
    '    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>' + #13#10 +
    '    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>' + #13#10 +
    '    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>' + #13#10 +
    '    <AllowHardTerminate>true</AllowHardTerminate>' + #13#10 +
    '    <StartWhenAvailable>false</StartWhenAvailable>' + #13#10 +
    '    <RunOnlyIfNetworkAvailable>false</RunOnlyIfNetworkAvailable>' + #13#10 +
    '    <Enabled>true</Enabled>' + #13#10 +
    '    <Hidden>true</Hidden>' + #13#10 +
    '    <ExecutionTimeLimit>PT10M</ExecutionTimeLimit>' + #13#10 +
    '  </Settings>' + #13#10 +
    '  <Actions Context="Author">' + #13#10 +
    '    <Exec>' + #13#10 +
    '      <Command>' + XmlEscape(ExePath) + '</Command>' + #13#10 +
    '      <Arguments>--apply-staged-update</Arguments>' + #13#10 +
    '    </Exec>' + #13#10 +
    '  </Actions>' + #13#10 +
    '</Task>' + #13#10;
  XmlPath := ExpandConstant('{tmp}\echoime-autoupdate-task.xml');
  if SaveStringToFile(XmlPath, Xml, False) then
  begin
    Exec('schtasks.exe', '/Create /F /TN "EchoIME_AutoUpdate" /XML "' + XmlPath + '"', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
    DeleteFile(XmlPath);
  end;
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  ComputeTsfUpdateFlags;
  Result := '';
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  ResultCode: Integer;
begin
  if CurStep = ssInstall then
  begin
    ComputeTsfUpdateFlags;
    Exec('taskkill.exe', '/F /IM {#MyAppExeName}', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
    Sleep(600);
  end
  else if CurStep = ssPostInstall then
  begin
    RegisterAutoUpdateTask;
  end;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  CurOverride, ExpectedOverride: String;
begin
  if CurUninstallStep = usUninstall then
  begin
    ExpectedOverride := '0804:' + ECHOIME_CLSID + ECHOIME_PROFILE_GUID;
    if RegQueryStringValue(HKCU, 'Control Panel\International\User Profile', 'InputMethodOverride', CurOverride) then
    begin
      if CompareText(Trim(CurOverride), ExpectedOverride) = 0 then
        RegDeleteValue(HKCU, 'Control Panel\International\User Profile', 'InputMethodOverride');
    end;
  end;
end;
