<!--
GitHub repository metadata for r-spring/arsandbox-tc (HTML comment — hidden on rendered release page):
Description: Open-source Rust rewrite of Dr. Oliver Kreylos's Augmented Reality Sandbox (SARndbox/Vrui) for Windows & Linux with native Kinect v1 support, shallow-water physics, 14 worlds, GPU shader layers & live look editor.
Topics: augmented-reality-sandbox, ar-sandbox, sarndbox, rust, kinect, vrui, opengl, glsl, shallow-water, fluid-simulation, topography, windows, linux, museum-exhibit, open-source, egui
-->

# AR Sandbox TC v0.1.0 — Augmented Reality Sandbox in Rust (Windows & Linux)

> **A 100% open-source, from-scratch Rust rewrite of the original — and still the best — Augmented Reality Sandbox (AR Sandbox / [SARndbox](https://github.com/vrui-vr/arsandbox)) created by Dr. Oliver Kreylos at UC Davis, originally built on the [Vrui](https://github.com/vrui-vr/vrui) VR Toolkit. Runs on Windows & Linux with native Kinect v1 support.**

---

## Tribute & Standing on the Shoulders of a Classic

First and foremost: **all credit for the vision, science, and magic of the Augmented Reality Sandbox belongs to Dr. Oliver Kreylos** (University of California, Davis). His original C++ [SARndbox](https://github.com/vrui-vr/arsandbox) — built on top of his remarkable [Vrui VR Development Toolkit](https://github.com/vrui-vr/vrui) — remains the gold standard for real-time interactive topography and shallow-water sandboxes in museums, classrooms, and makerspaces around the world.

- **Original AR Sandbox (SARndbox):** <https://github.com/vrui-vr/arsandbox> (project page: <https://web.cs.ucdavis.edu/~okreylos/ResDev/SARndbox/> / <https://arsandbox.ucdavis.edu>)
- **Vrui VR Development Toolkit:** <https://github.com/vrui-vr/vrui> (project page: <https://web.cs.ucdavis.edu/~okreylos/ResDev/Vrui/> — formerly hosted under [KeckCAVES/Vrui](https://github.com/KeckCAVES/Vrui))
- **C++ fork heritage:** AR Sandbox TC grew out of and replaces the C++ fork `r-spring/arsandbox` (SARndbox 5.1 with additional worlds, visual effects, and exhibit tooling).

**AR Sandbox TC** (*"total conversion"*) is a completely open-source rewrite in **Rust** (`GPL-2.0-or-later` source, `GPL-3.0` distributed binaries) that faithfully preserves the physics, rendering, and calibration file formats of Dr. Kreylos's original sandbox while bringing it to **both Linux and Windows 10/11 from a single codebase**, dropping the Linux-only Vrui/Kinect dependencies, and adding a suite of creative worlds, live visual editing, organic GPU animation layers, interactive sculpting, built-in setup wizards, and cross-platform tooling.

---

## Status — Please Read Before Downloading

> **Preview release — hardware testing still open.**
> This build is **verified on Linux under Mesa's software renderer (`llvmpipe`, OpenGL 4.5 core)**, where it achieves **19 of 19 bit-for-bit exact comparisons** against the C++ reference build ([G1 report](../results/G1-2026-12-20.md)).
> **Not yet tested on real hardware:** live Kinect v1 camera, real projector, discrete GPU (NVIDIA / AMD / Intel), Windows 10/11 runtime, Windows installer/WinUSB driver assignment, and clean VM install walkthroughs. The Windows installer is also not yet code-signed, so SmartScreen / Smart App Control may warn or block it. Treat this release as a preview until gates G2–G4 are complete.

---

## Core Rewrite Advantages

- **One Rust codebase for Linux and Windows 10/11 (x64)** — no Linux-only Vrui toolkit, no separate Kinect SDK package, no Python runtime, and no install-time root jobs.
- **Native packages for both platforms:**
  - **Linux:** `.deb` packages for **Debian 13 (trixie)** and **Ubuntu 24.04 / Linux Mint 22**, complete with a Kinect udev rule, desktop menu entries, and AppStream metadata. Installs **side-by-side** with the older `arsandbox` C++ package without touching it.
  - **Windows 10/11 (x64):** standalone Inno Setup `.exe` installer **and** a portable `.zip` archive (no admin rights needed for running without a Kinect).
- **Built-in native Kinect v1 USB driver** — communicates directly with the Xbox 360 Kinect (`045E:02AE`) and Kinect for Windows (`045E:02BF`) over vendored `libusb1-sys` with isochronous USB transfers (no vendor SDK required). Automatically fetches factory calibration into the user's config folder without root, reconnects every 2 seconds if unplugged, and detects missing WinUSB assignment on Windows with clear instructions.
- **Pluggable `DepthSource` architecture** — swap depth inputs with `--source` or `sandbox.toml`:
  - `kinect` / `kinect:<index>` — live Kinect v1 depth stream
  - `file:<prefix>` — replay recorded `.depth` streams
  - `synthetic:<scene>` — **11 built-in synthetic landscapes** (`maui`, `maui2`, `islandmorph`, `islands`, `abyss`, `volcano`, `crater`, `twinpeaks`, `flat`, `deeppit`, `ramp`, plus `natural` alias for `maui`), so **anyone can run, sculpt, and explore AR Sandbox TC without a physical sandbox or camera!**
  - Adding a new 3D sensor takes just one module and one line in the source registry (with Vrui-compatible lens-distortion correction already built in). See [docs/guide/adding-a-sensor.md](../guide/adding-a-sensor.md).
- **Full backwards compatibility with existing calibration files** — reads `BoxLayout.txt`, `ProjectorMatrix.dat`, `IntrinsicParameters-<serial>.dat`, and optional `DepthCorrection-<serial>.dat` directly. A sandbox calibrated for Dr. Kreylos's C++ program needs **no recalibration**.
- **Verified G1 parity with the C++ simulation** — on Mesa 25.0.7 llvmpipe (OpenGL 4.5 core, Xvfb, sRGB off), **19 of 19** checks pass **bit-for-bit**:
  - 900/900 filtered depth dumps byte-identical across `maui`, `maui2`, and `islandmorph`
  - `0` of `217,088` filtered depth cells differ inside the running app (frame 150)
  - `0` of `307,200` water-surface cells differ (frames 260, 350, 400)
  - `100.0000%` of screenshot pixels exact (max channel difference `0`)

---

## Realistic Shallow-Water Physics

- **2nd-order Kurganov–Petrova RK2 Saint-Venant GPU fluid solver** — faithful GLSL port of `WaterTable2` running on a default `640 × 480` float grid in core OpenGL (textures, bathymetry updates, slope/flux/derivative, CFL step sizing, Euler & Runge–Kutta steps, boundaries, rain/snow update, and surface shading).
- **Closed edge walls (conservation fix)** — the original C++ fork skipped its dry-boundary pass when `waterEdgeWalls` was enabled, causing closed-box water volume to drift upward by **+3.02%** over 1,000 sub-steps. AR Sandbox TC closes the edge walls by default, keeping volume within **-0.0020%** (`409,526 → 409,518` cell-cm over 1,000 sub-steps). Pass `--cpp-edge-walls` when reproducing legacy C++ parity tests.
- **Amortized CFL stepping** (`waterAmortizeCfl`) — reads back the safe time step once per frame and reuses 80% of it across subsequent sub-steps, reducing GPU pipeline stalls.
- **Global & local water controls** — hold `1` to rain everywhere, `2` to drain everywhere, `R` to rain under the cursor, and `F` to dry under the cursor, plus a redesigned pointer marker disc visible at *any* sand elevation.
- **Realistic surface water shading** — configurable `waterColor`, `waterReflectionColor`, and `waterOpacity`, with animated ripples and specular highlights blended cleanly over the sand and contour lines.

---

## Features Added in AR Sandbox TC

### 14 Curated Worlds

A **world** bundles sand color map, contour line settings, water color/physics, and up to 8 animation layers into a single plain-text TOML file. Cycle live with `PageUp` / `PageDown`, pick one in `sandbox.toml`, switch via `--send "world <name>"`, or create and save your own in the Look Editor.

| World ID | Display Name | Color Map | Notes |
|---|---|---|---|
| `abyss` | The Abyss | `Abyss.cpt` | Deep indigo ocean tones, wide 10 cm contours |
| `alien-toxic` | Alien Toxic | `AlienToxic.cpt` | Extraterrestrial palette, contours off |
| `arctic-crystal` | Arctic Crystal | `ArcticCrystal.cpt` | Crisp glacial blues, 3 cm contours |
| `bioluminescence` | Bioluminescence | `Bioluminescence.cpt` | Glowing deep-sea tones, 6 cm contours |
| `coral-lagoon` | Coral Lagoon | `CoralLagoon.cpt` | Bright reef water, 4 cm contours |
| `hydrothermal-vents` | Hydrothermal Vents | `HydrothermalVents.cpt` | Deep volcanic red water, 5 cm contours |
| `inverted-neon` | Inverted Neon | `InvertedNeon.cpt` | High-contrast inverted neon, 5 cm contours |
| `kelp-forest` | Kelp Forest | `KelpForest.cpt` | Coastal teal/green palette, 5 cm contours |
| `lava-world` | Lava World | `VolcanicInferno.cpt` | Molten red-orange terrain & lava-toned water |
| `liquid-mercury` | Liquid Mercury | `HeightColorMap.cpt` | Classic terrain with `MercuryFlow` screen overlay |
| `neon` | Neon | `NeonRainbow.cpt` | Electric neon rainbow, 5 cm contours |
| `twilight-zone` | Twilight Zone | `TwilightZone.cpt` | Mesopelagic dusk palette, 5 cm contours |
| `vanilla-default` | Classic | `HeightColorMap.cpt` | Traditional sandbox look, 0.75 cm contours |
| `volcanic-inferno` | Volcanic Inferno | `VolcanicInferno.cpt` | Fiery crimson/ember heights, contours off |

*(User worlds placed in `~/.config/arsandbox/worlds/` or `%APPDATA%\arsandbox\worlds\` automatically appear in the list and can override built-in worlds.)*

### 20 Topographic & Creative Color Maps (`.cpt`)

Step through all 20 bundled color maps on the fly with `3` and `4`, or edit every elevation stop live inside the Look Editor:

`Abyss`, `AlienToxic`, `ArcticCrystal`, `Bioluminescence`, `ClassicRainbow`, `CoralLagoon`, `CrimsonEclipse`, `ElectricStorm`, `EmeraldCircuit`, `HeightColorMap`, `HydrothermalVents`, `InvertedNeon`, `KelpForest`, `NebulaRealm`, `NeonRainbow`, `ObsidianGold`, `PrismShock`, `TwilightZone`, `VanillaTopo`, `VolcanicInferno`.

### 12 Organic GPU Animation Layers

All 12 Shadertoy-style GLSL 3.30 animations were rewritten to **move organically**, follow real terrain slopes and contour lines, and react to flowing water. Each shader receives 4 live channels: fixed noise (`iChannel0`), normalized sand elevation (`iChannel1`), water depth & flow velocity (`iChannel2`), and its own previous frame for trails/feedback (`iChannel3`).

| Animation | Description |
|---|---|
| `AuroraCrown` | Shimmering aurora curtains draped along high-ground contours |
| `ContourFlow` | Threads of light gliding along live terrain height contours |
| `EmberStorm` | Embers and smouldering coal beds swept by swirling wind; quenched by water |
| `FlowNoise` | Glowing dye streamlines pouring downhill across the sand |
| `GalaxyBasin` | Living spiral galaxy, twinkling stars, and nebula swirling inside deep basins |
| `Hearts` | Warm beating heart with outward-rippling blush bent by the terrain |
| `MercuryFlow` | Reflective liquid-chrome water surface rolling with fluid swells |
| `OrbitTrap` | Organic orbit-trap fractal web breathing and wandering over the sand |
| `Popcorn` | Pickover popcorn fractal with curling glowing threads |
| `StormLattice` | Rolling clouds, crawling electric lattice, and branching lightning on ridges |
| `VoidPortal` | Breathing rim of light opening deep digs onto a swirling indigo nebula |
| `WarpMarble` | Luminous marble veins slowly churning and bending across slopes |

Stack up to **8 layers** simultaneously per world, reorder them at will, mask each layer to a custom **elevation band**, tune **opacity** and **speed**, and choose from **7 blend modes**: `Add`, `Screen`, `Mix`, `Multiply`, `Portal`, `SoftLight`, and `Warp` (which bends the sand's color-map bands along the pattern). Drop your own `.fs` files into your user `animations` folder and hit **Reload animations** in the editor — no rebuild needed!

### Live Look Editor (`egui`)

Press **`E`** or **middle-click** (`MouseMiddle`) while running (or launch with `--editor`) to toggle the editor and tweak every visual live:

- **Single-screen mode:** opens as a compact, draggable, collapsible overlay directly on top of the fullscreen sandbox.
- **Dual-screen or `--window` mode:** opens in its own dedicated, content-sized window so visitors only see the sand.
- Real-time controls for **Worlds** (switch, name, label, save custom TOML), **Sand Colors** (pick `.cpt` or edit individual height/color stops), **Contour Lines** (toggle & spacing), **Water** (color, glint reflection color, opacity), **Sculpting** (smooth undo), **Animation Layers** (add/remove/reorder, blend mode, opacity, speed, elevation band, reload custom shaders), and **Controls** (see below).

### Controls Editor & Gamepad / Arcade Controller Support

Rebind **every** sandbox action (`keyRain`, `keyDrain`, `keyRainAtPointer`, `keyDryAtPointer`, `keyPreviousColorMap`, `keyNextColorMap`, `keyPreviousWorld`, `keyNextWorld`, `keyEditor`, `keyRaiseSand`, `keyDigSand`, `keyQuit`) to a comma-separated list of:

- **Keyboard keys**
- **Mouse buttons** (`MouseLeft`, `MouseRight`, `MouseMiddle`, `MouseBack`, `MouseForward`, `MouseN`)
- **USB game controllers & arcade button encoders** (`Pad button 1`, `Pad left`, `Pad hat up`, `Pad axis 5+`, etc.)

Built directly on each OS's plain joystick API (**Linux `/dev/input/js*`**, **Windows `winmm` `joyGetPosEx`**) with **zero extra crate dependencies** and no Python background daemon. In the editor's **Controls** section: click **Add** and press any key, mouse button (over the sand), or controller button; click **×** to remove a binding (never the last one, so you can't lock yourself out); conflicting inputs move cleanly from their previous action unless it was that action's only binding; **Save controls** writes `sandbox.toml` while keeping a dated `.bak-<date>-<time>` backup; **Default controls** restores defaults. *(Note: the Windows `winmm` path still awaits its first Windows build/hardware check.)*

### Interactive Mouse Sand Sculpting

Hold the **left mouse button** over the sand to raise it, or the **right mouse button** to dig — using a smooth 6 cm brush at 10 cm/s. Works on both built-in synthetic landscapes (for camera-free testing and demos) and live camera feeds. Sculpted sand receives rain, contours, water flow, and terrain-aware animations identically to real sand, and can be smoothed away with **Undo** in the editor.

### Built-in GUI Setup & Calibration Wizard (`--setup`)

No terminal commands, no Python/GTK scripts, and no hand-edited config files. Launch **AR Sandbox TC: set up** (or `arsandbox-tc --setup`) for a unified 3-step `egui` wizard on both Linux and Windows:

1. **Projector Screen:** list connected displays with large identifying numbers and save the target monitor.
2. **Box Layout:** average 60 depth frames (2 s), drag four corners onto the sand boundaries with live box dimensions and flatness/rectangle warnings, set the sea-level offset, and atomically write `BoxLayout.txt` (keeping a dated backup of the previous file).
3. **Projector Calibration:** 120-frame background capture, automated flat-disc detection across a two-height crosshair grid (default `4 × 3`), symmetric eigensolve (`nalgebra`) for `ProjectorMatrix.dat`, per-point reprojection error readout in pixels with redo support, and automatic lens-distortion resampling for distorted depth sensors.

### Cross-Platform Control Port, Config & Diagnostics

- **Localhost TCP Control Port (`--send`)** — replaces the Linux-only POSIX FIFO pipe. Listens on `127.0.0.1:7263` (spells `SAND` on a keypad), rejects HTTP-like requests so web pages can't drive it, restricts screenshot writes to the sandbox's `screenshots` folder, and doubles as a single-instance lock. Supports `ping`, `get`/`set`, `world`/`nextWorld`/`previousWorld`, `addWater`/`addWaterGentle`/`waterClear`, `colorMap`, `useContourLines`, `contourLineSpacing`, `waterColor`, `waterReflectionColor`, `screenshot`, `dumpFiltered`, `dumpWater`, `quit`, and returns explicit `error not in this version` responses for unported fork commands.
- **Unified TOML configuration (`sandbox.toml`)** — every setting is declared once in code with type, range, default, unit, and help text; out-of-range values log clear warnings and clamp safely. Stored in `~/.config/arsandbox` (Linux) or `%APPDATA%\arsandbox` (Windows) alongside the rotating `arsandbox-tc.log`.
- **Quality-of-life exhibit polish** — cross-platform screen keep-awake (`org.freedesktop.ScreenSaver` D-Bus on Linux, `SetThreadExecutionState` on Windows), auto-hiding cursor (default 5 s), customizable key bindings, and sRGB / plain color-mode fallback.
- **Built-in CLI diagnostics & verification tools:** `arsandbox-tc camera` (Kinect health, model/serial, FPS & dropped-frame report), `filter-dump`, `compare-pictures`, and `compare-dumps`.

---

## Performance & Optimization Benchmarks

> **⏳ Pending `@bench-verifier`:** This section will be populated with verified before/after CPU, GPU, frame-loop, and release-binary benchmark measurements from the ongoing optimization wave before publishing the release.

| Subsystem | Before | After | Speedup / Change | Environment |
|---|---|---|---|---|
| Depth filter & handoff (`depth-cpu`) | _TBD_ | _TBD_ | _TBD_ | _TBD_ |
| Water simulation passes (`water-gpu`) | _TBD_ | _TBD_ | _TBD_ | _TBD_ |
| Terrain, layers & GL state (`render-gpu`) | _TBD_ | _TBD_ | _TBD_ | _TBD_ |
| App shell, egui idle & frame pacing (`shell-cpu`) | _TBD_ | _TBD_ | _TBD_ | _TBD_ |
| Release binary / build profile | _TBD_ | _TBD_ | _TBD_ | _TBD_ |

---

## Roadmap — Not Yet Ported (Scope 9)

These features from the C++ fork are planned in [docs/scopes/09-fork-features.md](../scopes/09-fork-features.md) and are **not** in `v0.1.0` yet (each converted world file notes what it omits):

- Living overlays: **reaction-diffusion**, **crust**, and **slime (Physarum)**
- **The Abyss game** (whale, squids, fish, turtle, gulls) with **original open-licensed TC creature art**
- **Hand & fist gesture detection** (open-hand rain, fist-bump shockwaves, hearts celebration)
- **Easter eggs** (Volcano, TwinPeaks, Lagoon, Flat, DeepDig triggers & payoffs)
- **Exhibit automation:** world auto-cycle, playlists, and arcade stick whale steering (once the abyss game lands)

---

## Quick Start

| Action | Command |
|---|---|
| Run fullscreen on the projector | `arsandbox-tc` |
| Run without a camera (built-in Maui scene) | `arsandbox-tc --source synthetic:maui --window 1280x800` |
| Open with the Look Editor | `arsandbox-tc --source synthetic:maui --window 1280x800 --editor` |
| Run the GUI setup & calibration wizard | `arsandbox-tc --setup` |
| Check a Kinect v1 camera | `arsandbox-tc camera` |
| Send a command to the running sandbox | `arsandbox-tc --send "world coral-lagoon"` |
| List all CLI options | `arsandbox-tc --help` |

**Default controls:** `1` rain everywhere · `2` drain everywhere · `R` rain at pointer · `F` dry at pointer · `3`/`4` previous/next color map · `PageUp`/`PageDown` previous/next world · `E` or `MouseMiddle` toggle Look Editor · `MouseLeft` raise sand · `MouseRight` dig sand · `Esc` quit. (All rebindable to keys, mouse buttons, or USB gamepad / arcade buttons in the Look Editor's **Controls** section.)

---

## Downloads & Installation

| System | Asset |
|---|---|
| Windows 10 or Windows 11 (x64) | `arsandbox-tc-0.1.0-windows-setup.exe` |
| Windows 10/11 portable (no install) | `arsandbox-tc-0.1.0-windows-x64.zip` |
| Linux Mint 22 / Ubuntu 24.04 (amd64) | `arsandbox-tc-0.1.0-mint22-ubuntu24.04.deb` |
| Debian 13 "trixie" (amd64) | `arsandbox-tc-0.1.0-debian13.deb` |

Step-by-step instructions for non-technical users (including the one-time Windows WinUSB camera step and SmartScreen explanation): **[docs/guide/install.md](../guide/install.md)**.

---

## Credits & Licence

- **Original Augmented Reality Sandbox (SARndbox):** Dr. Oliver Kreylos, UC Davis — <https://github.com/vrui-vr/arsandbox> · <https://web.cs.ucdavis.edu/~okreylos/ResDev/SARndbox/>
- **Vrui VR Development Toolkit:** Dr. Oliver Kreylos, UC Davis — <https://github.com/vrui-vr/vrui> · <https://web.cs.ucdavis.edu/~okreylos/ResDev/Vrui/>
- **C++ fork heritage:** `r-spring/arsandbox`
- **AR Sandbox TC:** Rust source code is licensed under the **GNU General Public License v2.0 or later** ([COPYING](../../COPYING)). Distributed release binaries are licensed under **GPL v3.0** (`packaging/windows/GPL-3.txt`) to satisfy Apache-2.0-only Rust dependencies; third-party notices are included in `packaging/THIRD-PARTY.txt`.
- Windows installer built with [Inno Setup](https://jrsoftware.org/isinfo.php) by Jordan Russell and Martijn Laan.
