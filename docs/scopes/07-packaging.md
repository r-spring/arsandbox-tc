# Part 7: Packaging and install

How the program reaches a person who is not technical: a package for Linux, an installer for Windows, automatic
builds, and the guide.

## What it replaces

- For Linux, nothing yet: TC installs next to the C++ package (`arsandbox`) under its own name until it takes over.
  The method is the existing one: `packaging/build-deb.sh`, `packaging/test-deb.sh` (39 checks), the virtual-machine
  walk-through in `docs/packaging/VM-TEST.md`, and the guide in `docs/packaging/RELEASE-PAGE.md`.
- For Windows, there is no predecessor.

## In scope

**Linux package.**

- A `.deb` named `arsandbox-tc` for Debian 13 and for Ubuntu 24.04 / Mint 22, built in containers as today.
- Contents: the executable, shaders, colour maps, two menu entries ("AR Sandbox TC" and its set-up), the AppStream
  file with the package name in it (the lesson of 5.1.304: without it Debian's Software cannot remove the program),
  and a udev rule that gives the logged-in user access to the Kinect camera.
- No Vrui, no Kinect package, no install-time job run as root, no Python. The dependency list shrinks to the
  system's OpenGL and libusb.
- The checks of `packaging/test-deb.sh` that still apply are carried over; the rest are replaced by TC's own.

**Windows installer.**

- One file to download and double-click. It installs the program and its files, adds Start-menu entries for the
  sandbox and the set-up, and registers an uninstaller.
- **It assigns the Kinect's camera to Windows' built-in WinUSB driver**, behind the one administrator prompt the
  install shows anyway. Two ways are known; the USB proof (part 1) decides:
  1. `libwdi`, the library inside Zadig: it creates a driver package on the PC, signs it with a certificate it
     creates and trusts on that PC, and installs it. Needs administrator rights. Whether Windows 11 still accepts
     this is not confirmed.
  2. A driver package of our own that only refers to Windows' built-in WinUSB. Microsoft requires its catalogue file
     to be signed; that means a paid certificate and Microsoft's signing service.
- If neither works for a person, the guide gives Microsoft's own manual route, which needs no download: Device
  Manager, Update driver, "Let me pick", "Universal Serial Bus devices", "WinUsb Device".
- A portable zip as well, with no driver step, for people who cannot install.
- Uninstalling removes the program. It leaves the camera's driver assignment alone and says so.

**Signing.** An application to SignPath Foundation, which signs open-source programs free of charge under
conditions (a public project that has already made a release, a published signing policy, two-factor sign-in for
the team). Until it is granted, the installer is unsigned: Windows shows "Windows protected your PC" and the person
clicks "More info" and "Run anyway". Windows 11's Smart App Control, where switched on, blocks unsigned files
outright. The guide shows this with pictures.

**Automatic builds.** On every push, GitHub builds the program for Windows and Linux and runs the tests on both.
The picture tests run on Linux with software rendering; they check the output, not the speed. A release job builds
the packages and the installer and attaches them to a draft release.

**The guide.** One page for both systems, written for a person who is not technical, in the manner of today's
release page: what to download for which system, each click, what each warning means, how to update and remove.
Every step is carried out on a clean system before it is published.

## Out of scope

Microsoft Store, winget, an apt source of our own, automatic updates, Flatpak, macOS. Installing drivers for any
camera but the Kinect v1. Setting up an exhibit PC (start at login, no sleep): a short checklist in the guide only.

## Done when

1. On a clean Windows 11 PC and a clean Windows 10 PC: download, install, plug in the Kinect, start. Live sand
   appears. Done by following the guide only, with no terminal and no Zadig.
2. After a Windows restart and after moving the Kinect to another USB port, it still works, or the program says
   exactly what to do.
3. On clean Debian 13, Ubuntu 24.04 and Mint 22.3 virtual machines the package installs by the guide's click path,
   the carried-over checks pass, the program starts on the synthetic source, and removing it leaves no program
   files behind.
4. TC and the C++ package can be installed at the same time and each starts.
5. Automatic builds pass on both systems; a tagged commit produces a draft release with all files.
6. Updating from one TC version to the next keeps the settings and calibration files, on both systems.

## Risks and unknowns

- **Driver assignment is the weak point of the Windows install.** Not tested by anyone here. Sources report that
  Windows can undo a replaced driver after a restart, and that the Kinect is three devices behind its own hub, of
  which only the camera needs assigning. Check 2 exists for this.
- **The paid route.** If only a signed driver package works, it needs a certificate for the project, about 400 US
  dollars a year by the December findings, and Microsoft's developer programme. That would be the owner's decision.
- **Unsigned installer.** Some people will stop at the Windows warning. Signing removes the "unknown publisher"
  text but not the warning itself until the file has built a reputation.
- **Installer tool.** Not chosen. Candidates: NSIS through `cargo-packager`, WiX through `cargo-wix`, Inno Setup.
  The need to run the driver step as administrator decides. Inno Setup's licence needs a read first.
- **The Windows test PC** has an NVIDIA graphics card only, and needs a Kinect and a projector connected (overview,
  "Still open").

## My calls

- A separate package name, so TC can be tried on the exhibit PC without touching the running sandbox.
- No root job at install time on Linux: the program fetches the camera's factory calibration itself (part 1).
- Installer plus zip, not zip alone: the driver step needs administrator rights, which an installer already asks for.
