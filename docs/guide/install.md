<!-- The install guide for AR Sandbox TC, for the top of each GitHub Releases page. Before publishing: replace every
<version> with this release's version, carry out every step on a clean system (docs/scopes/07-packaging.md, "The
guide"), settle each VERIFY marker (fix the sentence, then delete the marker), and delete the note below. HTML
comments do not show on the page. -->

> **Not tried yet.** No step on this page has yet been carried out on a clean system, on Windows or on Linux. The
> words on buttons and in warnings are written from what Windows and Linux usually show, and may differ. The sandbox
> has been verified on Linux software rendering (Mesa llvmpipe, G1 exact match) and AMD Radeon 660M (synthetic scenes),
> but has not yet been tested on a live Kinect v1, a physical projector, NVIDIA/Intel GPUs, or Windows.

# AR Sandbox TC: download and install

AR Sandbox TC is an augmented-reality sandbox: a depth camera (a camera that measures how far away things are, here
a first-generation Microsoft Kinect) looks down at a box of sand, and a projector paints colours, contour lines
(lines that join places of the same height, as on a map) and water onto the sand, which follow the sand as people
shape it. It is a new version of the AR Sandbox by Oliver Kreylos, for Windows and Linux.

It installs next to the older AR Sandbox for Linux (the `arsandbox` package) and does not change it.

## What you need

- **A PC** (desktop or laptop) with a 64-bit Intel or AMD processor. Most PCs from the last ten years are like this.
- **Windows 10 or Windows 11**, or **Linux**: Linux Mint 22, Ubuntu 24.04 or Debian 13. (Windows or Linux is the
  operating system, the basic software that runs the PC.)
- **Your password**, the one you type to log in to the PC. On Windows you need to be allowed to install programs (an
  "administrator"); if you are not, see "Windows without installing" below.
- **For the real sandbox:** a first-generation Kinect, the one made for the Xbox 360, with its power adapter with a
  USB plug (sold separately); a projector; and a box of sand under both.

## Which file do I download?

| Your system | Download this file |
|---|---|
| Windows 10 or Windows 11 | `arsandbox-tc-<version>-windows-setup.exe` |
| Windows, but you are not allowed to install programs | `arsandbox-tc-<version>-windows-x64.zip` |
| Linux Mint 22, 22.1, 22.2 or 22.3 / Ubuntu 24.04 | `arsandbox-tc-<version>-mint22-ubuntu24.04.deb` |
| Linux Mint 21, 21.1, 21.2 or 21.3 / Ubuntu 22.04 | `arsandbox-tc-<version>-mint21-ubuntu22.04.deb` |
| Debian 13 ("trixie") / LMDE 7 | `arsandbox-tc-<version>-debian13.deb` |
| Debian 12 ("bookworm") / LMDE 6 | `arsandbox-tc-<version>-debian12.deb` |

Not sure what your system is?

- **Windows:** right-click the Start button (the Windows logo at the bottom of the screen) and click **System**. Under
  **Windows specifications**, **Edition** says Windows 10 or Windows 11. Under **Device specifications**, **System
  type** must say "64-bit operating system, x64-based processor".
- **Linux:** press the key with the Windows logo on it, type `system info` (on Linux Mint) or `about` (on Debian or
  Ubuntu), and press Enter. The window shows the system's name and number.

Picking the wrong Linux file does no harm: the installer says a package is missing and installs nothing. Then
download the other file.

The files are at the bottom of this page, under **Assets**. If you only see the word **Assets**, click it to open
the list. Click a file's name to download it. Your web browser saves it in your **Downloads** folder.

---

## Windows

### Install

1. Download `arsandbox-tc-<version>-windows-setup.exe` (see above).
   - Your web browser may say the file "isn't commonly downloaded" and not keep it. In Microsoft Edge: in the list of
     downloads, point at the file, click the three dots (**…**), click **Keep**, then **Show more**, then **Keep
     anyway**. It says this about every new file that few people have downloaded yet. <!-- VERIFY on Windows 11 and 10 with Edge: wording and clicks. -->
2. Open **File Explorer** (the folder icon in the bar at the bottom of the screen), click **Downloads** on the left,
   and double-click `arsandbox-tc-<version>-windows-setup.exe`.
3. A blue box may say **Windows protected your PC**. Click **More info** (the underlined words), then click **Run
   anyway**. See "What the warnings mean" below.
   - If a box says **Smart App Control** blocked the file and there is no **Run anyway** button, see "Smart App
     Control" below.
4. A box asks **Do you want to allow this app from an unknown publisher to make changes to your device?** Click
   **Yes**. If it asks for a password, type the password of an administrator of the PC.
5. The installer opens. **Select Destination Location**: click **Next**. **Ready to Install**: click **Install**.
6. A page headed **Information** shows "One more step for the Kinect camera". If you have no Kinect, or only want to
   try the program, click **Next**. Otherwise do "The camera step" below now (the installer stays open) or later, then
   click **Next**.
7. Click **Finish**.

### The camera step (once per PC)

This tells Windows to let AR Sandbox TC use the Kinect's camera. It uses a driver that is already part of Windows,
named **WinUsb Device**. (A driver is the small program that lets Windows use a device.) Nothing is downloaded.

1. Plug the Kinect's power adapter into a wall socket and its USB plug into the PC. Wait half a minute.
2. Right-click the Start button, then click **Device Manager**.
3. Find **Xbox NUI Camera**. It can be under **Other devices**, **Kinect for Windows** or **Universal Serial Bus
   devices**: click the small arrow in front of each to open it. The Kinect also shows **Xbox NUI Motor** and **Xbox
   NUI Audio**; leave those as they are.
4. Right-click **Xbox NUI Camera** and click **Update driver**.
5. Click **Browse my computer for drivers**.
6. Click **Let me pick from a list of available drivers on my computer**.
7. If a list of device types appears, click **Universal Serial Bus devices**, then **Next**. If instead a short list
   appears with a tick in **Show compatible hardware**, click the tick to remove it.
8. On the left, click **WinUsb Device**. On the right, click **WinUsb Device**. Click **Next**.
9. A warning says Windows cannot confirm that the driver is right for the device. Click **Yes**. (Here this is
   expected: the camera works with this driver.)
10. Windows says it has updated the driver. Click **Close**.

<!-- VERIFY: every click and wording here against the record of docs/plans/2026-12-20-step-0-proofs.md Task 4 Step 3;
also what happens after a restart and after moving the Kinect to another USB port (scope, "Done when" 2). A later
version of the installer may do this step by itself; then shorten this section. -->

If you plug the Kinect into a different USB socket later and AR Sandbox TC no longer finds it, do these steps once
more.

### Windows without installing (the zip)

For a PC where you are not allowed to install programs.

1. Download `arsandbox-tc-<version>-windows-x64.zip`.
2. In **File Explorer**, open **Downloads**, right-click the zip file and click **Extract All…**, then **Extract**. A
   folder with the same name opens.
3. Double-click `arsandbox-tc.exe` in that folder. The same blue **Windows protected your PC** box may appear: click
   **More info**, then **Run anyway**.

The zip has no camera step, and Device Manager needs an administrator. To use a Kinect, ask an administrator of the PC
to do "The camera step" above once. There is no menu entry and nothing to remove: to remove it, delete the folder.

### What the warnings mean

- **Windows protected your PC** (Microsoft Defender SmartScreen). Windows shows this for a program it does not know
  yet. AR Sandbox TC is not yet signed (a signature is a seal that tells Windows who made a file), so Windows cannot
  tell who made it and says "Unknown publisher". **More info** shows the file's name; **Run anyway** starts it. Only
  do this for files you downloaded from this page.
- **Do you want to allow this app from an unknown publisher to make changes to your device?** (User Account Control).
  Installing into Program Files needs an administrator's permission. "Unknown publisher" has the same reason as above.
- **Smart App Control.** On some Windows 11 PCs, Smart App Control is switched on. It blocks every program that is not
  signed, with no **Run anyway** button: the installer, the zip, and AR Sandbox TC itself. To see whether it is on:
  press the key with the Windows logo, type `Smart App Control`, press Enter; it shows **On**, **Evaluation** or
  **Off**. You can switch it **Off** there to use AR Sandbox TC. It protects the whole PC, and on some versions of
  Windows 11 it cannot be switched on again without reinstalling Windows, so decide with whoever looks after the PC.
  <!-- VERIFY on Windows 11: wording of the block, and whether it can be switched on again on current versions. -->

---

## Linux

### Install

1. Download the file for your system (see "Which file do I download?").
2. Open your file manager, the program that shows your folders (on Linux Mint the folder icon in the bar at the bottom
   of the screen; on Debian and Ubuntu it is called **Files**), and open the **Downloads** folder.
3. Open the file whose name starts with `arsandbox-tc`:
   - **Linux Mint:** double-click it. A package installer opens. Click **Install Package**.
   - **Debian:** double-click it. **Software** opens. Click **Install**.
   - **Ubuntu:** right-click it and choose **Open With…**, click **App Center**, then **Open**. It shows **Unknown
     publisher** and an orange box **Potentially unsafe**: it says that for every file that does not come from App
     Center. Click **Install**, then **Install** again.
4. A box asks for a password. Type the password you use to log in, and press Enter. (On Debian, if the box shows the
   word **Administrator** in place of your name, it wants the root password; ask whoever installed Debian.)
5. If Linux Mint says **Additional software has to be installed**, click **Continue**. These are standard parts of
   your system.
6. Wait until it has finished, then close the installer window.

### The camera

There is no camera step on Linux: the package lets whoever is logged in at the PC use the Kinect. If the Kinect was
already plugged in while you installed and AR Sandbox TC cannot find it, unplug its USB plug and plug it in again.

---

## Start it

- **Windows:** click the Start button, type `AR Sandbox TC`, press Enter.
- **Linux:** press the key with the Windows logo on it, type `AR Sandbox TC`, press Enter.

To set up the box and the projector, start **AR Sandbox TC - set up** (Windows) or **AR Sandbox TC: set up** (Linux)
the same way.

Do the set-up once before the first start. The sandbox then fills the projector's screen. To close it, press **Esc**.

- **No Kinect plugged in:** the sandbox shows a made-up landscape, with a line at the top that says no camera was
  found. Plug the Kinect in, close the sandbox and start it again.
- **Not set up yet:** a message says so. Press **Esc**, then start **AR Sandbox TC - set up** (Windows) or **AR
  Sandbox TC: set up** (Linux).
- **Already running:** a window says so. Only one sandbox runs at a time.

<!-- VERIFY on real hardware (Kinect, projector, Windows and Linux): what the person sees in each case above. -->

## Updating

1. Close AR Sandbox TC.
2. Download the newer file from the Releases page (the newest release is at the top).
3. Install it the same way as the first time. On Windows the installer replaces the old version; the camera step does
   not need doing again. On Linux Mint and Debian the button has the same name as the first time.
   On Ubuntu, App Center cannot update it. Open the terminal instead (press the key with the Windows logo on it, type
   `terminal`, press Enter), type `sudo apt install ~/Downloads/arsandbox-tc-<version>-mint22-ubuntu24.04.deb` (or `mint21-ubuntu22.04.deb` on Ubuntu 22.04) with the
   new file's version, press Enter, then type your password and press Enter (nothing appears while you type it). When
   it asks `Do you want to continue? [Y/n]`, type `y` and press Enter.

Your settings and calibration are kept. <!-- VERIFY on both systems (scope, "Done when" 6). -->

## Removing

- **Windows 11:** click Start, then **Settings**, **Apps**, **Installed apps**. Next to **AR Sandbox TC** click the
  three dots (**…**), then **Uninstall**, then **Uninstall** again. Click **Yes** when Windows asks for permission.
- **Windows 10:** click Start, then **Settings**, **Apps**. Click **AR Sandbox TC**, then **Uninstall**, then
  **Uninstall** again. Click **Yes** when Windows asks for permission.
- **Windows zip:** delete the folder.
- **Linux Mint:** press the key with the Windows logo on it and type `AR Sandbox TC`. Right-click it in the list and
  choose **Uninstall**. Click **OK**, and type your password if it asks.
- **Debian:** open **Software** and click **Installed**. On the **AR Sandbox TC** row click **Uninstall…**, then
  **Uninstall**. Type your password if it asks.
- **Ubuntu:** open the terminal (press the key with the Windows logo on it, type `terminal`, press Enter), type
  `sudo apt remove arsandbox-tc` and press Enter, then your password. When it asks `Do you want to continue? [Y/n]`,
  type `y` and press Enter.

**On Windows, the camera stays on the WinUsb Device driver** after removing; a message says so at the end. This is on
purpose: other programs may use the camera that way. To give the camera back to its own driver: in **Device
Manager**, right-click **Xbox NUI Camera**, click **Uninstall device**, then unplug the Kinect and plug it in again.
<!-- VERIFY on Windows: that this gives the camera back its earlier driver. -->

Your settings and calibration stay, so they are still there if you install AR Sandbox TC again.

## If something goes wrong

- **Linux: "Dependency is not satisfiable" (Linux Mint) or "Sorry, something went wrong" (Debian).** You probably
  downloaded the file for a different system. Nothing was installed. Download and install the other file.
- **Linux, Ubuntu: double-clicking opens a window with folders in it** (Archive Manager). Close it and use the
  right-click in "Install" step 3.
- **Windows: no Run anyway button.** See "Smart App Control" above.
- **AR Sandbox TC does not find the Kinect.** Check the Kinect's power adapter is in the wall socket. On Windows, do
  "The camera step" (again, if you moved the Kinect to another USB socket). On Linux, unplug its USB plug and plug it
  in again.

## Where to ask for help

Ask on the Issues page: <https://github.com/r-spring/arsandbox-tc/issues>. You need a free GitHub account to write
there. Click **New issue** and tell us your system and its number (for example Windows 11, or Linux Mint 22.3), which
file you downloaded, what you clicked and what happened. A photo of the screen helps.

## Credit and licence

AR Sandbox TC is a Rust rewrite of the AR Sandbox (SARndbox) by Dr. Oliver Kreylos (UC Davis):
<https://github.com/vrui-vr/arsandbox>, originally built on his Vrui VR Toolkit:
<https://github.com/vrui-vr/vrui> (project pages: <https://web.cs.ucdavis.edu/~okreylos/ResDev/SARndbox/> and
<https://web.cs.ucdavis.edu/~okreylos/ResDev/Vrui/>).
It is free software. Its source code is under the GNU General Public License, version 2 or later, and the program
files on this page are under version 3 of that licence; the source code is attached to this release under **Source
code**. The Windows installer is made with Inno Setup by Jordan Russell and Martijn Laan.
