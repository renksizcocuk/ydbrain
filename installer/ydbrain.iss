; YDBrain installer wizard (Inno Setup 6). Built by tools/package.sh:
;   ISCC /DAppVersion=<version> /DStage=<portable folder> /DHelper=<ydbrain-setup-helper.exe> /O<out> installer\ydbrain.iss
; The wizard shows the pages, copies the program files and registers the program. The safety steps run in
; ydbrain-setup-helper.exe (crates/ydbrain-setup): before any file is replaced it makes the restore point of an
; installed version, after the copy it checks the new version and puts the old one back when the check fails. Each
; step ends with an exit code that is mapped to a message below. Vaults, program data and restore points are never
; installed files, so neither an update nor the uninstaller touches them.

#ifndef AppVersion
  #error Pass /DAppVersion=<version>
#endif
#ifndef Stage
  #error Pass /DStage=<folder with the program files>
#endif
#ifndef Helper
  #error Pass /DHelper=<path of ydbrain-setup-helper.exe>
#endif

#define AppName "YDBrain"
#define AppExe "YDBrain.exe"
#define HelperExe "ydbrain-setup-helper.exe"
#define RestoreExe "YDBrain-restore.exe"

; helper exit codes (crates/ydbrain-setup/src/lib.rs, Outcome)
#define Done 0
#define InUse 10
#define PointFailed 11
#define ComponentsFailed 12
#define CheckFailedRestored 20

[Setup]
; the AppId ties updates to the installed copy; the helper writes its Settings > Apps version under "<AppId>_is1"
AppId={{6B1E4C2A-7D3F-4E85-9A61-2F0C8B5D7E43}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
AppPublisher=YDBrain contributors
AppPublisherURL=https://github.com/renksizcocuk/ydbrain
AppSupportURL=https://github.com/renksizcocuk/ydbrain/issues
DefaultDirName={localappdata}\Programs\{#AppName}
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
UsePreviousAppDir=yes
UsePreviousLanguage=no
ShowLanguageDialog=yes
LicenseFile=..\LICENSE
SetupIconFile=..\crates\ydbrain-app\icons\icon.ico
UninstallDisplayIcon={app}\{#AppExe}
UninstallDisplayName={#AppName}
WizardStyle=modern
Compression=lzma2/max
SolidCompression=yes
OutputBaseFilename={#AppName}-{#AppVersion}-setup
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
; the helper decides about running programs: Inno must not close agents or replace files at the next restart
CloseApplications=no
RestartIfNeededByRun=no

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"
Name: "turkish"; MessagesFile: "compiler:Languages\Turkish.isl"
Name: "chinesesimplified"; MessagesFile: "languages\ChineseSimplified.isl"

[Messages]
; the stock question says "completely remove with all of its components", but the vaults and data stay
english.ConfirmUninstall=Remove %1? The program files and shortcuts are removed; your vaults, program data and restore points stay in the install folder.
turkish.ConfirmUninstall=%1 kaldırılsın mı? Program dosyaları ve kısayollar silinir; kasaların, program verilerin ve geri dönüş noktaların kurulum klasöründe kalır.
chinesesimplified.ConfirmUninstall=要删除 %1 吗？程序文件和快捷方式将被删除；你的库、程序数据和还原点会保留在安装文件夹中。

[CustomMessages]
english.InUse=Close YDBrain and the coding agents that use it (they keep ydbrain-cli.exe open), then click Back and Next to try again.
turkish.InUse=YDBrain'i ve onu kullanan kod ajanlarını kapat (ajanlar ydbrain-cli.exe'yi açık tutar), sonra Geri ve İleri ile yeniden dene.
chinesesimplified.InUse=请关闭 YDBrain 及使用它的编码智能体（它们会保持 ydbrain-cli.exe 打开），然后点击“上一步”和“下一步”重试。
english.PointFailed=The restore point of the installed version could not be made, so nothing was changed. Check the free space on the disk and try again.
turkish.PointFailed=Kurulu sürümün geri dönüş noktası oluşturulamadı; hiçbir şey değiştirilmedi. Diskteki boş alanı kontrol edip yeniden dene.
chinesesimplified.PointFailed=无法为已安装的版本创建还原点，因此没有做任何更改。请检查磁盘可用空间后重试。
english.ComponentsFailed=A Windows component YDBrain needs (Microsoft Visual C++ Runtime or WebView2) could not be downloaded or installed. Connect to the internet once and try again.
turkish.ComponentsFailed=YDBrain'in ihtiyaç duyduğu bir Windows bileşeni (Microsoft Visual C++ çalışma zamanı ya da WebView2) indirilemedi ya da kurulamadı. Bir kez internete bağlanıp yeniden dene.
chinesesimplified.ComponentsFailed=无法下载或安装 YDBrain 所需的 Windows 组件（Microsoft Visual C++ 运行库或 WebView2）。请连接一次互联网后重试。
english.Unexpected=The installer's safety step stopped with code %1; nothing was changed.
turkish.Unexpected=Kurulumun güvenlik adımı %1 koduyla durdu; hiçbir şey değiştirilmedi.
chinesesimplified.Unexpected=安装程序的安全步骤以代码 %1 停止；没有做任何更改。
english.CheckRestored=The new version did not pass its check, so the previous version was put back. Your vaults were not changed.
turkish.CheckRestored=Yeni sürüm denetimi geçemedi; önceki sürüm geri kondu. Kasaların değişmedi.
chinesesimplified.CheckRestored=新版本未通过检查，已恢复之前的版本。你的库没有被更改。
english.CheckNotRestored=The new version did not pass its check and the previous version could not be put back automatically. Use "YDBrain - Restore previous version" in the Start menu.
turkish.CheckNotRestored=Yeni sürüm denetimi geçemedi ve önceki sürüm kendiliğinden geri konamadı. Başlat menüsündeki "YDBrain - Restore previous version" ile geri dön.
chinesesimplified.CheckNotRestored=新版本未通过检查，且无法自动恢复之前的版本。请使用开始菜单中的“YDBrain - Restore previous version”。
english.Preparing=Making a restore point of the installed version...
turkish.Preparing=Kurulu sürümün geri dönüş noktası oluşturuluyor...
chinesesimplified.Preparing=正在为已安装的版本创建还原点...
english.RestoreLink=Restore previous version
turkish.RestoreLink=Önceki sürüme dön
chinesesimplified.RestoreLink=恢复旧版本

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#Stage}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs
Source: "{#Helper}"; Flags: dontcopy

[Icons]
Name: "{userprograms}\{#AppName}"; Filename: "{app}\{#AppExe}"
Name: "{userprograms}\{#AppName} - {cm:RestoreLink}"; Filename: "{app}\rollback\{#RestoreExe}"; Parameters: "rollback {code:LanguageTag}"; Check: RestorePointExists
Name: "{userdesktop}\{#AppName}"; Filename: "{app}\{#AppExe}"; Tasks: desktopicon

[Run]
Filename: "{app}\{#AppExe}"; Description: "{cm:LaunchProgram,{#AppName}}"; Flags: nowait postinstall skipifsilent

[Code]
{ The language tag the program uses for the wizard language chosen. }
function LanguageTag(Param: String): String;
begin
  if ActiveLanguage = 'turkish' then
    Result := 'tr'
  else if ActiveLanguage = 'chinesesimplified' then
    Result := 'zh'
  else
    Result := 'en';
end;

{ Runs a helper step and returns its exit code (-1 when it could not start). }
function RunHelper(Params: String): Integer;
begin
  ExtractTemporaryFile('{#HelperExe}');
  if not Exec(ExpandConstant('{tmp}\{#HelperExe}'), Params, '', SW_HIDE, ewWaitUntilTerminated, Result) then
    Result := -1;
end;

function RestorePointExists: Boolean;
begin
  Result := FileExists(ExpandConstant('{app}\rollback\{#RestoreExe}'));
end;

{ Before any file is replaced: the restore point of an installed version, then the Windows components. }
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Code: Integer;
begin
  Result := '';
  WizardForm.PreparingLabel.Caption := CustomMessage('Preparing');
  Code := RunHelper('prepare "' + ExpandConstant('{app}') + '" {#AppVersion}');
  if Code = {#InUse} then
    Result := CustomMessage('InUse')
  else if Code = {#PointFailed} then
    Result := CustomMessage('PointFailed')
  else if Code <> {#Done} then
    Result := FmtMessage(CustomMessage('Unexpected'), [IntToStr(Code)]);
  if Result <> '' then
    exit;
  if RunHelper('components') = {#ComponentsFailed} then
    Result := CustomMessage('ComponentsFailed');
end;

{ After the copy: the language chosen here becomes the program's first language, then the new version is checked. }
procedure CurStepChanged(CurStep: TSetupStep);
var
  Code: Integer;
begin
  if CurStep <> ssPostInstall then
    exit;
  ForceDirectories(ExpandConstant('{app}\data'));
  SaveStringToFile(ExpandConstant('{app}\data\language'), LanguageTag(''), False);
  Code := RunHelper('verify "' + ExpandConstant('{app}') + '" {#AppVersion}');
  if Code = {#CheckFailedRestored} then
    SuppressibleMsgBox(CustomMessage('CheckRestored'), mbError, MB_OK, IDOK)
  else if Code <> {#Done} then
    SuppressibleMsgBox(CustomMessage('CheckNotRestored'), mbCriticalError, MB_OK, IDOK);
end;
