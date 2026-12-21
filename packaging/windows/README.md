# Windows installer and portable zip

- `arsandbox-tc.iss`: the installer, built with Inno Setup's compiler `iscc`.
- `driver-steps.txt`: the page the installer shows after installing: Microsoft's manual route to put the Kinect's
  camera on the built-in WinUSB driver.
- `GPL-3.txt`: the licence the program file is distributed under (the source is GPL 2 or later, `COPYING`; see
  `docs/scopes/README.md`, "How it is built"). Both texts go into the installer and the zip.

The release workflow (`.github/workflows/release.yml`) builds both on `windows-latest`, which has Inno Setup 6.7.1
installed (runner image 20261213, checked 2026-12-20). Nothing here has been run yet: Inno Setup does not run on the
Linux PC this was written on, and no Windows PC was used.

## Build by hand, on Windows

```
cargo build --release --locked -p arsandbox-tc
iscc /DAppVersion=0.1.0 packaging\windows\arsandbox-tc.iss
```

The version must be the one in `arsandbox-tc/Cargo.toml`. The installer lands in `dist\`. The zip is made by the
release workflow's "Portable zip" step.

## What it installs

| Where | What |
|---|---|
| `C:\Program Files\AR Sandbox TC\arsandbox-tc.exe` | the program |
| `C:\Program Files\AR Sandbox TC\share\shaders`, `share\etc` | from `arsandbox-tc/share/shaders` and `share/etc` at build time; empty while those do not exist |
| `C:\Program Files\AR Sandbox TC\COPYING.txt`, `GPL-3.txt`, `THIRD-PARTY.txt` | the licences (`THIRD-PARTY.txt`: the libraries') |
| Start menu: **AR Sandbox TC**, **AR Sandbox TC - set up** | `arsandbox-tc.exe` and `arsandbox-tc.exe --setup` (a `:` cannot be in a shortcut's name) |

The zip holds the same files in one folder, `arsandbox-tc-<version>-windows-x64`. The program finds `share` next
to its `.exe` on Windows, and in `/usr/share/arsandbox-tc` in the Linux package (for part 6, the program shell).

The installer asks for administrator rights once (Program Files and the driver step), runs on 64-bit Windows 10
and 11 on Intel or AMD only, and is not signed (see the scope's "Signing").

## The camera driver step

`[Code]` in `arsandbox-tc.iss` holds a marked hook, `AssignCameraDriver`, that runs once after the files are
installed. Today it does nothing, so the installer always shows the manual route (`driver-steps.txt`). The USB
proof (`docs/plans/2026-12-20-step-0-proofs.md`, Task 4) decides what goes into it: libwdi (Zadig's library), or a
signed driver package of our own that refers to WinUSB. When the hook returns True, the manual page is skipped.
The steps in `driver-steps.txt` follow Microsoft's route as the scope names it; Task 4 Step 3 records the real
clicks and wording, and the text must be checked against that record.

Uninstalling removes the program and its Start-menu entries and says, in a message, that the camera stays on
WinUSB. It does not change the driver.

## Inno Setup's licence (read 2026-12-20)

Source: `license.txt` from https://jrsoftware.org/files/is/license.txt, and the pages https://jrsoftware.org/isinfo.php
and https://jrsoftware.org/isorder.php.

- **The licence itself** is short and permissive, in the manner of the zlib licence: "Permission is granted to
  anyone to use this software for any purpose, including commercial applications, and to alter and redistribute
  it", on four conditions: keep the copyright notices in redistributed source; keep "all occurrences of the above
  copyright notice and web site addresses" in redistributed binaries ("for example, in the About boxes"); do not
  misrepresent the origin; mark modified versions. Copyright Jordan Russell and Martijn Laan.
- **What that means here:** an installer built with it may be passed on freely. It carries Inno Setup's own code,
  so its "About Setup" box and copyright text stay as they are; this script does not touch them. Credit in our
  documentation is "appreciated but is not required".
- **The installer and the GPL:** the installer is a separate program that unpacks ours; it is not linked with it,
  so the GPL of AR Sandbox TC does not reach Inno Setup's code, and Inno Setup's terms place nothing on our program.
- **"Commercial licenses":** the site asks, but does not require, commercial users to buy one ("It is not strictly
  required"). A commercial user is, by its definition, a for-profit organisation, or an individual doing for-profit
  work, with annual revenue above USD 5,000; "monetary donations received ... for open-source/freeware software do
  count toward the revenue threshold". Running `iscc` on a CI machine counts as one user per machine that may run
  it at the same time; running a finished installer does not count. Installers built without a licence key are
  not marked as such.
- **For this project:** a public GPL project with no revenue is not a commercial user, so nothing is owed. If
  donations to it ever pass USD 5,000 a year, the site asks for one single-user licence for the build machine; that
  is a request, not a condition of the licence. Owner's decision.
