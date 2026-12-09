; DevNotes installer (Inno Setup 6). Built by .github/workflows/release.yml:
;   ISCC /DAppVersion=1.2.3 /DSourceExe=<path to devnotes.exe> /O<out dir> installer\devnotes.iss
;
; Installs for the current user only, into %LOCALAPPDATA%\Programs\DevNotes:
; no administrator rights, and the program can update itself there. Notes
; and settings live in %APPDATA%\DevNotes and are never touched here, not
; even by the uninstaller.
;
; The program updates itself by running a newer setup silently
; (crates/app/src/update.rs):
;   /VERYSILENT /SUPPRESSMSGBOXES /NORESTART /WAITPID=<pid> [/RELAUNCH]
; /WAITPID waits for the closing window to end; /RELAUNCH starts the new
; version when the install is done.

#ifndef AppVersion
  #error Pass /DAppVersion=x.y.z
#endif
#ifndef SourceExe
  #define SourceExe "..\target\release\devnotes.exe"
#endif

[Setup]
; Never change: Windows finds the installed copy by this id.
AppId={{9A4C2790-331F-45BC-B8E4-1811BD576396}
AppName=DevNotes
AppVersion={#AppVersion}
AppVerName=DevNotes {#AppVersion}
AppPublisher=DevNotes
AppPublisherURL=https://github.com/invex0811/rustDevNotes
AppSupportURL=https://github.com/invex0811/rustDevNotes/issues
AppUpdatesURL=https://github.com/invex0811/rustDevNotes/releases
VersionInfoVersion={#AppVersion}
VersionInfoProductName=DevNotes
VersionInfoDescription=DevNotes Setup
PrivilegesRequired=lowest
DefaultDirName={localappdata}\Programs\DevNotes
DisableDirPage=yes
DefaultGroupName=DevNotes
DisableProgramGroupPage=yes
DisableReadyPage=yes
OutputBaseFilename=DevNotesSetup
SetupIconFile=..\crates\app\assets\icons\app.ico
UninstallDisplayIcon={app}\DevNotes.exe
UninstallDisplayName=DevNotes
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
; The running exe is moved aside instead (see CurStepChanged), so nothing
; has to be closed: not the window, not Claude Code's `DevNotes.exe mcp`.
CloseApplications=no

[Languages]
Name: "ru"; MessagesFile: "compiler:Languages\Russian.isl"

[Tasks]
Name: "desktopicon"; Description: "Ярлык на рабочем столе"; GroupDescription: "Ярлыки:"

[Files]
Source: "{#SourceExe}"; DestDir: "{app}"; DestName: "DevNotes.exe"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion

[Icons]
Name: "{userprograms}\DevNotes"; Filename: "{app}\DevNotes.exe"
Name: "{userdesktop}\DevNotes"; Filename: "{app}\DevNotes.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\DevNotes.exe"; Description: "Запустить DevNotes"; Flags: nowait postinstall skipifsilent
Filename: "{app}\DevNotes.exe"; Flags: nowait; Check: Relaunch

[UninstallDelete]
; Old exes left by updates while `DevNotes.exe mcp` still ran them.
Type: files; Name: "{app}\*.old"

[Code]
const
  SYNCHRONIZE = $00100000;
  WAIT_LIMIT_MS = 30000;

function OpenProcess(Access: DWORD; Inherit: BOOL; Pid: DWORD): THandle;
  external 'OpenProcess@kernel32.dll stdcall';
function WaitForSingleObject(Handle: THandle; Milliseconds: DWORD): DWORD;
  external 'WaitForSingleObject@kernel32.dll stdcall';
function CloseHandle(Handle: THandle): BOOL;
  external 'CloseHandle@kernel32.dll stdcall';

function Relaunch: Boolean;
begin
  Result := WizardSilent and (Pos('/RELAUNCH', UpperCase(GetCmdTail)) > 0);
end;

{ /WAITPID=<pid>: the window that started this update; its instance lock
  must be gone before the new version starts. }
procedure WaitForCaller;
var
  Pid: Integer;
  Handle: THandle;
begin
  Pid := StrToIntDef(ExpandConstant('{param:WAITPID|0}'), 0);
  if Pid <= 0 then
    Exit;
  Handle := OpenProcess(SYNCHRONIZE, False, Pid);
  if Handle = 0 then
    Exit;
  WaitForSingleObject(Handle, WAIT_LIMIT_MS);
  CloseHandle(Handle);
end;

{ Windows lets a running exe be renamed but not overwritten. Moving the old
  one aside lets the install go on while Claude Code still runs
  `DevNotes.exe mcp`; the program removes *.old on its next start. }
procedure MoveRunningExeAside;
var
  Exe, Old: String;
  N: Integer;
begin
  Exe := ExpandConstant('{app}\DevNotes.exe');
  if not FileExists(Exe) then
    Exit;
  Old := Exe + '.old';
  N := 1;
  while FileExists(Old) and not DeleteFile(Old) do
  begin
    Old := Exe + '.' + IntToStr(N) + '.old';
    N := N + 1;
  end;
  if not RenameFile(Exe, Old) then
    Log('Could not move the old DevNotes.exe aside');
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssInstall then
  begin
    WaitForCaller;
    MoveRunningExeAside;
  end;
end;
