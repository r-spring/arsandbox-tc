; AR Sandbox TC: the Windows installer (Inno Setup 6.3 or newer).
;
;   iscc /DAppVersion=<version> packaging\windows\arsandbox-tc.iss
;
; Needs target\release\arsandbox-tc.exe (cargo build --release -p arsandbox-tc). Writes
; dist\arsandbox-tc-<version>-windows-setup.exe. Paths below are relative to this file's folder.
; Not signed yet (docs/scopes/07-packaging.md, "Signing"), so Windows warns before it runs.

#ifndef AppVersion
  #error Give the version: iscc /DAppVersion=<version from arsandbox-tc/Cargo.toml> arsandbox-tc.iss
#endif

[Setup]
; Fixed for good: Windows recognises an update or the uninstaller of this program by this id.
AppId={{9A27B7B3-5233-43C9-B249-60239B3B93ED}
AppName=AR Sandbox TC
AppVersion={#AppVersion}
AppPublisher=r-spring
AppPublisherURL=https://github.com/r-spring/arsandbox-tc
AppSupportURL=https://github.com/r-spring/arsandbox-tc/issues
DefaultDirName={autopf}\AR Sandbox TC
DisableProgramGroupPage=yes
; Administrator rights: Program Files, and the camera driver step below.
PrivilegesRequired=admin
; 64-bit Windows 10 and 11 on Intel or AMD only: Windows on ARM is not in the first version (scope README).
ArchitecturesAllowed=x64os
ArchitecturesInstallIn64BitMode=x64os
MinVersion=10.0
OutputDir=..\..\dist
OutputBaseFilename=arsandbox-tc-{#AppVersion}-windows-setup
UninstallDisplayIcon={app}\arsandbox-tc.exe
WizardStyle=modern
Compression=lzma2
SolidCompression=yes
; The page after the install: Microsoft's manual route for the camera driver (skipped once the hook below works).
InfoAfterFile=driver-steps.txt

[Files]
Source: "..\..\target\release\arsandbox-tc.exe"; DestDir: "{app}"; Flags: ignoreversion
; Shaders and colour maps as the source has them at build time; the folders may not exist yet.
Source: "..\..\arsandbox-tc\share\shaders\*"; DestDir: "{app}\share\shaders"; Flags: ignoreversion recursesubdirs createallsubdirs skipifsourcedoesntexist
Source: "..\..\arsandbox-tc\share\etc\*"; DestDir: "{app}\share\etc"; Flags: ignoreversion recursesubdirs createallsubdirs skipifsourcedoesntexist
Source: "..\..\COPYING"; DestDir: "{app}"; DestName: "COPYING.txt"
Source: "GPL-3.txt"; DestDir: "{app}"
Source: "..\THIRD-PARTY.txt"; DestDir: "{app}"

[Dirs]
; The same layout whether or not the source has files there yet; removed on uninstall when empty.
Name: "{app}\share\shaders"
Name: "{app}\share\etc"

[Icons]
; A colon cannot be in a file name, so the set-up entry says "-" where the Linux menu says ":".
Name: "{autoprograms}\AR Sandbox TC"; Filename: "{app}\arsandbox-tc.exe"
Name: "{autoprograms}\AR Sandbox TC - set up"; Filename: "{app}\arsandbox-tc.exe"; Parameters: "--setup"

[Code]
var
  CameraDriverAssigned: Boolean;

// ======================== CAMERA DRIVER HOOK (not decided yet) ========================
// Assigns the Kinect's camera (USB\VID_045E&PID_02AE, USB\VID_045E&PID_02BF) to Windows' built-in WinUSB
// driver and returns True when it did. Runs once, after the files are installed, with administrator rights.
// Which way is open: the USB proof (docs/plans/2026-12-20-step-0-proofs.md, Task 4) decides between
//   1. libwdi (the library inside Zadig): a small helper program installed with the files, run here with Exec;
//   2. a signed driver package of our own that refers to WinUSB: pnputil /add-driver <inf> /install, run here.
// Until then it does nothing and returns False, so the installer shows the manual route (driver-steps.txt).
// Only the camera: the Kinect is three devices (motor, audio, camera) and only the camera needs WinUSB.
function AssignCameraDriver(): Boolean;
begin
  Result := False;
end;
// ======================================================================================

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssPostInstall then
    CameraDriverAssigned := AssignCameraDriver();
end;

function ShouldSkipPage(PageID: Integer): Boolean;
begin
  Result := (PageID = wpInfoAfter) and CameraDriverAssigned;
end;

// Uninstalling leaves the camera on WinUSB on purpose: another program may use it that way, and putting
// a driver back is not ours to decide. Say so, unless the uninstall is silent.
procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if (CurUninstallStep = usPostUninstall) and not UninstallSilent() then
    MsgBox('AR Sandbox TC has been removed.' + #13#10 + #13#10 +
      'The Kinect camera''s driver was not changed. If the camera was set to "WinUsb Device", it stays that way, ' +
      'so other programs that read the Kinect this way keep working.' + #13#10 + #13#10 +
      'To give the camera back to its own driver: open Device Manager, right-click the camera ' +
      '(Xbox NUI Camera), click Uninstall device, then unplug the Kinect and plug it in again.',
      mbInformation, MB_OK);
end;
