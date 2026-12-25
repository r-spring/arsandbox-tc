# AR Sandbox TC, step 0: the three proofs. Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Prove, before anything else is built, that (A) our own Rust code can read a depth frame from the Kinect on
Linux and on Windows, (B) the OpenGL features the sandbox needs work on the drivers we can reach, and (C) the C++
program can produce repeatable pictures and dumps to compare TC against.

**Architecture:** A and B are two small throwaway Rust programs in the new TC repository, built for both systems by
GitHub Actions. C is a branch of the C++ fork with a fixed time step, a frame-numbered command script and dump
commands, run headless in the packaging containers. Each proof ends in a written result file.

**Tech Stack:** Rust stable; `libusb1-sys` 0.7 (raw libusb calls); `winit` 0.30, `glutin` 0.32, `glutin-winit`,
`glow` 0.18; GitHub Actions (`ubuntu-24.04`, `windows-latest`); our C++ fork of Dr. Oliver Kreylos's https://github.com/vrui-vr/arsandbox at `main` (5.1.304), Docker, Xvfb.

**Spec:** [`docs/scopes/README.md`](../scopes/README.md) and [`docs/scopes/01-camera.md`](../scopes/01-camera.md),
[`03-terrain.md`](../scopes/03-terrain.md), [`08-verification.md`](../scopes/08-verification.md) in this repository.

## Global Constraints

- Proofs A and B are throwaway. Only `unpack.rs` and `assemble.rs` (Task 2) are written to be kept.
- Camera code is a port of `Kinect/Camera.cpp` from `dist/sources/kinect-5.1-fe8d8e0.tar.gz` in the fork
  (Dr. Oliver Kreylos's Kinect package, GPL 2 or later). Every
  new source file carries a GPL "version 2 or later" header naming that origin.
- USB through `libusb1-sys` raw calls only; not `rusb`'s safe layer, not `nusb`. libusb must be 1.0.26 or newer.
- Depth is 640 by 480, 11 bits per pixel, packed; raw frame size `(640*480*11+7)/8` = 422,400 bytes; 2047 means
  "no reading"; isochronous IN endpoint `0x82`, packet size 1,760.
- OpenGL core profile; shaders in the proof carry a `#version` line; rectangle textures are used on purpose.
- No test opens a window on the owner's desktop: hidden window, Xvfb, or a container. A run that needs the real
  screen is announced first.
- On the owner's PC never stop a running `SARndbox` by name; a script stops only the process it started.
- Scratch files go under `<scratch folder>/<task>/`, never `/tmp` in bulk or a project root.
- Commits carry `105563502+r-spring@users.noreply.github.com`. Nothing is pushed and no GitHub repository is
  created without the owner's word. GitHub repositories live under `r-spring` only.
- The reference branch (`tc-reference`) is never merged into `main` and never installed.

## Review Focus

1. No Kinect plugged in, or no permission to open it: the USB proof prints one plain sentence and exits 2 or 3. It
   does not panic. (Task 3)
2. On Windows the camera is not assigned to WinUSB: exit 3 and a sentence that names the fix. (Task 4)
3. The camera sees nothing in range (lens covered, too close): a complete frame of 2047s is reported as
   `valid_share=0` and exit 1, not as success and not as a crash. (Task 3)
4. A driver refuses OpenGL 4.6: the graphics proof steps down to 3.3, reports the version it got, and still runs
   every check. (Task 5)
5. The reference script names an unknown command or an unwritable dump path: the message goes to stderr, the run
   still ends at `-exitAfter`, and the harness reports failure. (Task 6)

---

## File Structure

New repository (this repository, `r-spring/arsandbox-tc`, public):

```
Cargo.toml                      workspace, members: proofs/usb-depth, proofs/gl-check
COPYING                         GPL version 2 text, copied from the fork
README.md                       what TC is, link to docs/scopes
docs/scopes/                    the nine scope files, moved from the fork's docs/tc/
docs/plans/                     this plan
docs/results/                   one result file per proof run
proofs/usb-depth/src/main.rs    command line, report, exit codes
proofs/usb-depth/src/kinect.rs  open, command sequence, isochronous streaming
proofs/usb-depth/src/unpack.rs  11-bit unpacking            (kept)
proofs/usb-depth/src/assemble.rs packet-to-frame assembly   (kept)
proofs/gl-check/src/main.rs     window, context, report
proofs/gl-check/src/checks.rs   one function per check
.github/workflows/ci.yml        build and test on both systems, upload the two programs
```

In our C++ fork of https://github.com/vrui-vr/arsandbox (checked out in `<checkout of the fork>`, branch `tc-reference` from `main`):

```
Sandbox.cpp, Sandbox.h          -fixedStep, -script, -exitAfter, dump commands, driver log
tools/filter-dump.cpp           feeds a stream through FrameFilter one frame at a time, writes each result
tools/reference/make-matrix.py  writes a top-down ProjectorMatrix.dat for a given box layout
tools/reference/run-reference.sh  builds nothing; runs the reference in a container and collects files
tools/reference/scripts/*.txt   frame-numbered command scripts
makefile                        builds tools/filter-dump
```

---

### Task 1: The new repository and its automatic builds

The repository is decided: `r-spring/arsandbox-tc`, public.

**Files:** Create everything under "New repository" above except the two `proofs/*/src` folders' contents, which
start as a `main.rs` that prints its name and exits 0.

**Interfaces:**
- Produces: workspace members `usb-depth` and `gl-check`; CI artifacts `usb-depth-linux`, `usb-depth-windows.exe`,
  `gl-check-linux`, `gl-check-windows.exe`.

- [x] **Step 1:** `git init` the local folder; `git config user.email 105563502+r-spring@users.noreply.github.com`,
  `user.name r-spring`. Copy `COPYING` from the fork. Move the scope files with `git mv` semantics: copy
  the fork's `docs/tc/*.md` to `docs/scopes/` here, and in the fork leave `docs/tc/README.md` as one line pointing here.
- [x] **Step 2:** Write `Cargo.toml` (workspace, `resolver = "2"`) and the two member crates with
  `libusb1-sys = { version = "0.7", features = ["vendored"] }` for `usb-depth`, and `winit = "0.30"`,
  `glutin = "0.32"`, `glutin-winit`, `glow = "0.18"`, `raw-window-handle` for `gl-check`.
- [x] **Step 3:** Write `.github/workflows/ci.yml`: jobs on `ubuntu-24.04` and `windows-latest`; each runs
  `cargo build --release --workspace` and `cargo test --workspace`; the Linux job also runs the Task 5 check under
  Xvfb; both upload the two programs as artifacts.
- [ ] **Step 4:** Run `cargo build --workspace && cargo test --workspace` locally. Expected: both succeed.
- [x] **Step 5:** Commit. With the owner's word only: `gh repo create r-spring/arsandbox-tc --public --source . --push`,
  then check that both CI jobs pass and four artifacts exist.

### Task 2: Unpacking and frame assembly (kept code)

**Files:**
- Create: `proofs/usb-depth/src/unpack.rs`, `proofs/usb-depth/src/assemble.rs` (tests in the same files)

**Interfaces:**
- Produces:
  ```rust
  pub const DEPTH_W: usize = 640;
  pub const DEPTH_H: usize = 480;
  pub const RAW_FRAME_BYTES: usize = 422_400;
  pub const INVALID_DEPTH: u16 = 2047;
  pub fn unpack_11bit(packed: &[u8], out: &mut [u16]) -> Result<(), UnpackError>;

  pub enum Push { Nothing, Frame(Vec<u8>), Dropped }
  pub struct FrameAssembler { /* private */ }
  impl FrameAssembler {
      pub fn new(flag_base: u8, raw_frame_bytes: usize) -> Self;   // depth: flag_base 0x70
      pub fn push(&mut self, packet: &[u8]) -> Push;
  }
  ```

- [ ] **Step 1: Write the failing tests.**
  - `unpack_one_then_zeros`: bytes `[0x00, 0x20, 0,0,0,0,0,0,0,0,0]` unpack to `[1,0,0,0,0,0,0,0]` (values are
    packed most significant bit first, as `Camera::depthDecodingThreadMethod`, `Camera.cpp:626-714`, reads them).
  - `unpack_all_invalid`: eleven `0xFF` bytes unpack to eight `2047`.
  - `unpack_round_trip`: 640*480 pseudo-random values below 2048, packed by a test-only packer, unpack unchanged.
  - `unpack_wrong_length`: a `packed` slice of 10 bytes for 8 outputs returns `Err`.
  - `assemble_whole_frame`: a start packet, middle packets and an end packet whose payloads total
    `raw_frame_bytes` give `Push::Frame` of exactly that length on the end packet.
  - `assemble_short_frame`: the same with one middle packet missing gives `Push::Dropped` on the end packet.
  - `assemble_ignores_noise`: a packet shorter than the header, one with the wrong magic, and a middle packet
    before any start all give `Push::Nothing`.
  - `assemble_restart`: a second start packet before an end discards the first frame.
  Packets are built by a test helper from the layout in `Camera::StreamingState::transferCallback`
  (`Camera.cpp:238-320`): a 12-byte header beginning `0x52 0x42` ("RB") with the flag byte equal to
  `flag_base | 1` (start), `| 2` (middle) or `| 5` (end). Confirm the offsets against those lines before writing
  the helper.
- [ ] **Step 2:** `cargo test -p usb-depth`. Expected: the eight tests fail to compile or fail.
- [ ] **Step 3:** Implement both files to the signatures above.
- [ ] **Step 4:** `cargo test -p usb-depth`. Expected: 8 passed.
- [ ] **Step 5:** Commit.

### Task 3: The USB proof on Linux

Needs the Kinect plugged into the owner's PC (USB and its power supply).

**Files:**
- Create: `proofs/usb-depth/src/kinect.rs`, `proofs/usb-depth/src/main.rs`
- Result: `docs/results/usb-linux-<date>.md`

**Interfaces:**
- Consumes: Task 2.
- Produces: `usb-depth [--seconds N] [--out DIR]` (defaults 60 and `.`). Last line on stdout:
  `RESULT frames=<n> fps=<f> dropped=<n> valid_share=<0..1> libusb=<a.b.c> device=<vid:pid> bcd=<hex> serial=<s>`.
  Exit codes: 0 when `frames >= 1` and `valid_share >= 0.3`; 1 otherwise; 2 no Kinect found; 3 found but it
  cannot be opened or claimed. Writes the last complete frame to `<DIR>/depth-frame.pgm` (binary PGM, 16-bit, maxval
  2047).

- [ ] **Step 1: Write the failing test** `no_device_exits_2` (an integration test that runs the built program with
  `--seconds 1` on a PC with no Kinect, as CI is): exit code 2 and stderr contains `No Kinect found`.
- [ ] **Step 2:** `cargo test -p usb-depth`. Expected: FAIL.
- [ ] **Step 3: Implement `kinect.rs`** as a port of the depth-only path of `Camera.cpp`:
  - find `045E:02AE` or `045E:02BF`; print the device descriptor's `bcdDevice`; `Camera.cpp:872-890` and `:940`;
  - the alternate interface for `02BF` (`:1143`);
  - `sendMessage` and `sendCommand` (`:336-392`);
  - the command sequence of `startStreaming` (`:1137-1325`) for depth only, 640 by 480 at 30 Hz, uncompressed
    (the branch taken when `compressDepthFrames` is false), smoothing as the source's default;
  - isochronous transfers as `StreamingState` sets them up (`:167-200`): same number of transfers and packets,
    endpoint `0x82`, packet size 1,760; a thread that calls `libusb_handle_events_timeout`;
  - each packet goes through `FrameAssembler`; each frame through `unpack_11bit`;
  - on stop, the command sequence of `stopStreaming` (`:1326-1370`), cancel and free every transfer.
  A frame counts as dropped when the assembler returns `Dropped`.
- [ ] **Step 4: Implement `main.rs`:** arguments, the 2/3/1/0 exit codes with one plain sentence each on stderr,
  `valid_share` = share of pixels not equal to 2047 in the last frame, the `RESULT` line, the PGM file.
- [ ] **Step 5:** `cargo test -p usb-depth`. Expected: 9 passed.
- [ ] **Step 6: Run on the hardware.** First check nothing else holds the camera (`lsof` on the device node; do not
  stop a sandbox). Run `usb-depth --seconds 60 --out <scratch>`. Expected: exit 0, `fps` between 29 and 31,
  `dropped` under 1% of `frames`. Run once more with the lens covered: expected exit 1 and `valid_share=0`.
- [ ] **Step 7:** Write the result file: the command, the full output, `lsusb -t`, the kernel version, and whether
  `bcd` is above `010b` (model 1473). Commit.

### Task 4: The USB proof on Windows

Needs the owner: the Kinect connected to the Windows test PC, and one driver change there with administrator rights.

**Files:** Result: `docs/results/usb-windows-<date>.md`. A fix to `kinect.rs` or `main.rs` only if the run needs one.

- [ ] **Step 1:** In `main.rs`, when opening or claiming fails on Windows, exit 3 with: `The Kinect camera is not
  set to the WinUSB driver. In Device Manager: Update driver, Browse my computer, Let me pick, Universal Serial Bus
  devices, WinUsb Device.` Commit; wait for CI; download `usb-depth-windows.exe`.
- [ ] **Step 2:** On the test PC, before any driver change, run the program. Expected: exit 3 and that sentence.
  Record which driver Windows shows for "Xbox NUI Camera".
- [ ] **Step 3:** Assign WinUSB by Microsoft's manual route (the sentence above). Record every click and prompt:
  this is the raw material for the installer's driver step.
- [ ] **Step 4:** Run `usb-depth-windows.exe --seconds 60`. Expected: exit 0, `fps` 29 to 31, `dropped` under 1%.
- [ ] **Step 5:** Restart Windows, run again; move the Kinect to another USB port, run again. Record each outcome.
- [ ] **Step 6:** Write the result file: Windows version and build, the USB controller's name, every output, and
  the verdict in one line. If Step 4 fails, record the libusb error text and stop: the camera choice goes back to
  the owner with this file.

### Task 5: The graphics proof

**Files:**
- Create: `proofs/gl-check/src/main.rs`, `proofs/gl-check/src/checks.rs`
- Result: `docs/results/gl-<machine>-<date>.md`, one per machine

**Interfaces:**
- Produces: `gl-check [--report FILE]`. One line per check, `CHECK <name> PASS|FAIL|INFO <detail>`, then
  `GL vendor=<..> renderer=<..> version=<..> glsl=<..>`. Exit code = number of FAIL lines.

  | Check name | Passes when |
  |---|---|
  | `context` | a core-profile context exists; tried 4.6, 4.5, 4.3, 3.3 in that order; detail = version obtained |
  | `mrt_rgba32f_rect` | a framebuffer with two `GL_RGBA32F` rectangle-texture attachments is complete |
  | `float_roundtrip` | a quad writes `(-1.5, 0.25, 3.0e6, 1.0)` and `(1.0e-6, -2.0, 0.5, 7.0)` to the two attachments and `glReadPixels(GL_RGBA, GL_FLOAT)` returns them bit for bit |
  | `rect_sampler_330` | a `#version 330 core` shader reading a `sampler2DRect` `GL_R32F` texture with `texture()` at pixel coordinates returns each of 16 distinct texel values |
  | `rect_sampler_450` | the same with `#version 450 core`; INFO, not FAIL, where the context is below 4.5 |
  | `r32f_readback_1px` | `glReadPixels(0,0,1,1,GL_RED,GL_FLOAT)` on an `GL_R32F` target returns the written value |
  | `grid_strip` | a 640 by 480 vertex grid drawn as indexed triangle strips with primitive restart covers every pixel of a 639 by 479 target exactly once (additive blend, every pixel reads 1.0) |
  | `timer_query` | a `GL_TIME_ELAPSED` query around the grid draw returns a value above 0 |
  | `srgb_default_fb` | INFO: whether the window's framebuffer is sRGB-capable |

- [ ] **Step 1: Write the failing test** `runs_headless_and_reports` (integration test, Linux only, skipped when
  `DISPLAY` is unset): runs the program and asserts every check name above appears once and the `GL` line exists.
- [ ] **Step 2:** `xvfb-run -a cargo test -p gl-check`. Expected: FAIL.
- [ ] **Step 3: Implement.** The window is created hidden (`with_visible(false)`). `context` falls back through the
  versions; every later check runs whatever version was obtained.
- [ ] **Step 4:** `xvfb-run -a cargo test -p gl-check`, then `xvfb-run -a cargo run -p gl-check`. Expected on Mesa's
  software renderer: test passes, exit code 0. Add this run to the Linux CI job.
- [ ] **Step 5: Run on real drivers** and write one result file each: the owner's PC on its Intel graphics; the same
  PC on its NVIDIA chip if it can be reached (`__NV_PRIME_RENDER_OFFLOAD=1 __GLX_VENDOR_LIBRARY_NAME=nvidia`); the
  Windows test PC (NVIDIA). These runs need a real screen session: announce them. Intel and AMD graphics on
  Windows are not reachable; say so in the result folder's index.
- [ ] **Step 6:** Commit.

### Task 6: The reference build of the C++ program

**Files (fork, branch `tc-reference`):**
- Modify: `Sandbox.h`, `Sandbox.cpp` (flags near `:1060`; `frame()` from `:2490`, the pipe block at `:3607`;
  `display()` from `:4891`, the time step at `:4927`)
- Create: `tools/reference/make-matrix.py`, `tools/reference/run-reference.sh`,
  `tools/reference/scripts/terrain.txt`, `tools/reference/scripts/water.txt`
- Modify: `makefile` and `packaging/deb/make-deb.sh`, on this branch only, so the package also holds
  `tools/synth-kinect` built as `tools/run-synth.sh` builds it (today neither builds nor ships it)
- Test: `tools/reference/run-reference.sh` is the test

**Interfaces:**
- Produces, on the `SARndbox` command line:
  - `-fixedStep <seconds>`: the water's time per frame is `<seconds> * waterSpeed` instead of the measured frame
    time, and every time value handed to a shader is `frame index * <seconds>`.
  - `-script <file>`: lines `<frame index> <command...>`; at that frame the command is handled exactly as if it
    had arrived on the control pipe. `#` starts a comment.
  - `-exitAfter <frames>`: the program shuts down cleanly after that many frames.
- Produces, as control commands (so they work from a script):
  - `dumpFiltered <file>`, `dumpWater <file>`: an ASCII header `ARSANDBOX-DUMP 1`, `kind filtered|water`,
    `size <w> <h>`, `frame <index>`, `end`, each on its own line, then `w*h` little-endian 32-bit floats, row 0
    first. `filtered` is the depth image as handed to `setDepthImage`; `water` is the first component of what
    `WaterTable2::readQuantityTexture` returns. Written to `<file>.tmp`, then renamed.
  - `screenshot <file>`: the window after the frame's drawing, as binary PPM, top row first.
- Produces: one line on stdout at start, `GLINFO vendor=<..> renderer=<..> version=<..> srgb=<0|1>`.
- Produces: `make-matrix.py <BoxLayout.txt> <out.dat>` writes 16 little-endian doubles, row by row, of the matrix
  that maps a camera-space point to clip space looking straight down on the box: with box centre `c`, unit axes `x`
  and `y` along the box edges, unit normal `n`, half sizes `hx`, `hy` and `hz = 50`, the four rows are
  `[x/hx, -dot(c,x)/hx]`, `[y/hy, -dot(c,y)/hy]`, `[n/hz, -dot(c,n)/hz]`, `[0, 0, 0, 1]` (three vector components, then
  the fourth entry).
- Produces: `run-reference.sh <image> <outdir>` runs both scripts on the stream of scene `crater` and of scene
  `islands`, twice each, in a container set up as `packaging/test-deb.sh` sets its own up (ordinary user, Xvfb,
  openbox, Mesa software rendering), and exits non-zero on any error line or any difference between the two runs.

- [x] **Step 1: Write the scripts and the harness first.** `terrain.txt`: `150 dumpFiltered`, `150 screenshot`,
  `200 useContourLines off`, `210 screenshot`. `water.txt`: `150 addWater 0.8`, `250 addWater -0.8`,
  `260 dumpWater`, `260 screenshot`, `400 dumpWater`, `400 screenshot`. File names are added by the harness. Each
  run: `tools/synth-kinect 20 <prefix> <scene>`, `make-matrix.py`, then
  `SARndbox -f <prefix> -slf <prefix>-boxlayout.txt -fpv <matrix> -uhm -fixedStep 0.0333333 -script <script>
  -exitAfter 420`. The harness also runs a third script holding `10 noSuchCommand` and `20 dumpWater /proc/nope`
  and requires both messages on stderr and a clean end at frame 30.
- [x] **Step 2:** Build the package from `main` (`packaging/build-deb.sh debian13`) and run the harness against it.
  Expected: FAIL, because `SARndbox` rejects `-fixedStep`.
- [x] **Step 3: Implement** the three flags, the three commands, the `GLINFO` line, and the `synth-kinect` build
  rule. The dumps and the screenshot
  are requested in `frame()` and written in `display()`, where the OpenGL context is current. Nothing changes when
  none of the new flags or commands is used.
- [x] **Step 4:** Build the package from `tc-reference` and run the harness. Expected: exit 0; the two runs of each
  script give byte-identical dumps and screenshots (`cmp`). If they differ, find which file and from which frame
  on, and stop: an undetermined reference is a finding for the owner, not something to paper over.
- [x] **Step 5:** Confirm `main`'s behaviour is untouched: `packaging/test-deb.sh` on the `tc-reference` package
  still reports 39 passes.
- [x] **Step 6:** Commit on `tc-reference`. Do not merge, do not push without the owner's word.

### Task 7: The filter dump tool

**Files (fork, branch `tc-reference`):**
- Create: `tools/filter-dump.cpp`
- Modify: `makefile` (build it next to `CaptureDepth`), `tools/reference/run-reference.sh`

**Interfaces:**
- Produces: `filter-dump <stream prefix> <BoxLayout.txt> <frames> <out prefix>`: opens the stream with
  `Kinect::FileFrameSource`, builds a `FrameFilter` exactly as `Sandbox.cpp:1425-1427` and `:1463-1465` do
  (30 slots, 10 samples, variance 2, hysteresis 0.1, spatial filter on, the elevation range of
  `HeightColorMap.cpt`), then for each of `<frames>` frames calls `readNextDepthFrame`, hands it to the filter,
  waits for the filter's output callback, and writes `<out prefix>-<index>.dump` in the Task 6 dump format with
  `kind filtered`. No window, no Vrui application.

- [x] **Step 1:** Extend the harness: run `filter-dump` on both streams for 300 frames, twice, and compare the two
  runs' files.
- [x] **Step 2:** Run the harness. Expected: FAIL, the tool does not exist.
- [x] **Step 3: Implement** the tool and the makefile rule.
- [x] **Step 4:** Run the harness. Expected: 600 dump files per run, byte-identical between the runs.
- [x] **Step 5:** Commit.

### Task 8: Record the reference (gate G0, without timings)

**Files:** Create `docs/results/G0-<date>.md` in the TC repository.

- [x] **Step 1:** Run `run-reference.sh` once more into a dated folder under
  `<scratch folder>/tc-reference/`.
- [x] **Step 2:** Write the result file: the fork commit of `tc-reference`, the container image, the `GLINFO` line
  (expected: Mesa software renderer, `srgb=0`), each command, and the SHA-256 of every dump and screenshot. Convert
  the screenshots to PNG and store those in the repository; the dumps are regenerated, not stored.
- [x] **Step 3:** State what G0 does not hold yet: timings on a real graphics chip, a recording from the real
  camera with the exhibit's own calibration files, and pictures in the gamma-corrected colour mode. Each needs the
  exhibit's hardware or a real screen session and is its own later task.
- [x] **Step 4:** Commit.

---

## What this plan leaves for later

- GPU timer queries in the reference and timing runs on the real graphics chip.
- A recorded stream from the real Kinect.
- The installer's automatic WinUSB assignment (`07-packaging.md`); Task 4 only gathers what it needs.

## Changes made while carrying it out (2026-12-20)

Tasks 1, 6, 7 and 8 are done. Task 1 Step 4 is left unticked: it was replaced (change 8). Tasks 2 to 5 are not
started. The result of Task 8 is [`docs/results/G0-2026-12-20.md`](../results/G0-2026-12-20.md).

1. Scenes `maui` and `maui2` (irregular natural terrain) replace `crater` and `islands`; `filter-dump` also runs on the time-varying `islandmorph`, for dumps only, so one run writes 900 filter dumps.
2. `-fixedStep` with `-f` also locks depth input to drawing: drawn frame N has consumed depth frames 1 to N, and `filter-dump`'s dump N equals `dumpFiltered` at frame N byte for byte (checked at frame 150).
3. Under `-fixedStep` the C library's random numbers start from seed 1 (Vrui seeds them with the wall clock).
4. Reference runs use a pinned plain configuration (`tools/reference/sandbox-overrides.txt` in the fork) that switches the fork-only features off; six things that configuration cannot switch off are listed in G0.
5. Filtered dumps are 512 by 424, the synthetic streams' size; water dumps are 640 by 480, the water grid; no 640 by 480 depth input exists until a real-camera recording does.
6. Not every time value handed to a shader is `frame index * step`; G0 lists which are `n*s`, which are frame-time differences (0 in frame 1) and which is a running float sum.
7. One stderr line is exempt from the harness's error rule: the missing session bus in a container.
8. Task 1's local build step (Step 4) was replaced by the repository's automatic builds, because Rust is not installed on the development PC.
9. Task 8 stores the program's 8 dumps (xz-compressed) next to the pictures, against Step 2's "regenerated, not stored": the container's Mesa is whatever `debian:trixie` offers on the day, so a later run may not regenerate them.
