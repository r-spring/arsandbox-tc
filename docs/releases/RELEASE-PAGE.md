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

> **Preview release — hardware camera/projector & Windows testing still open.**
> This build is **verified on Linux** under both Mesa's software renderer (`llvmpipe`, OpenGL 4.5 core — **19 of 19 bit-for-bit exact G1 comparisons** against the C++ reference build, [G1 report](../results/G1-2026-12-20.md)) and an **AMD Radeon 660M GPU** (Mesa 25.0.7, OpenGL 4.6 core) on synthetic scenes (**154 automated tests passing, 0 compiler warnings**).
> **Not yet tested on real hardware:** live Kinect v1 camera, physical projector, NVIDIA/Intel discrete GPUs, Windows 10/11 runtime, Windows installer/WinUSB driver assignment, and clean VM install walkthroughs. The Windows installer is also not yet code-signed, so SmartScreen / Smart App Control may warn or block it. Treat this release as a preview until gates G2–G4 are complete.

---

## Core Rewrite Advantages

- **One Rust codebase for Linux and Windows 10/11 (x64)** — no Linux-only Vrui toolkit, no separate Kinect SDK package, no Python runtime, and no install-time root jobs.
- **Native packages for both platforms:**
  - **Linux:** `.deb` packages for **Debian 13 & 12 (LMDE 7 & 6)** and **Ubuntu 24.04 / Linux Mint 22 & Ubuntu 22.04 / Linux Mint 21**, complete with a Kinect udev rule, desktop menu entries, and AppStream metadata. Installs **side-by-side** with the older `arsandbox` C++ package without touching it.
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

Verified end-to-end before (`ffd1e23`) vs after (`48bb3f5`) release benchmarks across CPU depth filtering, GPU shallow-water simulation (2-pass fused amortized RK2 + 8×8 branchless CFL reduction + dry-grid fast path), terrain/shader/layer rendering, app shell/frame pacing, and thin-LTO release profile:

### Key Highlights

- **Release binary size:** `17,685,344` → **`11,611,336` bytes (−34.3%, 16.9 → 11.1 MiB)** (`opt-level = 3`, `lto = "thin"`, `codegen-units = 1`, `strip = "symbols"`)
- **Automated tests:** **154 passed, 0 failed, 0 compiler warnings** (`ARSANDBOX_TC_GL_TESTS=1` release suite under Xvfb/llvmpipe; `tests/water.rs` G0-stream test skipped without `ARSANDBOX_TC_STREAMS`)
- **Depth filter microbenchmarks** (`depth-cpu`, release): `FrameFilter` `maui 512×424` `3.63 → 0.45 ms` (**8.13×**), noisy `640×480` **2.55×**, `DepthCorrection::per_pixel` **2.03×**
- **Bug fixes verified alongside optimization:**
  - Fixed `pow(negative, 100.0)` GLSL undefined-behavior black `NaN` holes on steep wave backfaces (`SurfaceAddWaterColor.fs`)
  - Fixed `GL_LINE_LOOP` corner `(0, 479)` boundary miss on `llvmpipe` (water-height error vs hardware GPU dropped from `0.05264 cm` → **`0.000969 cm`**)
  - Fixed `egui` Controls editor row-wrapping overlap bug, plus full GL resource teardown in `App::exiting()`
- **Accuracy & conservation preserved:**
  - Water height parity (`hw` `48bb3f5` vs `ffd1e23`): `dry` **0.000000 cm** (0/307,200 differ), `rain` **0.000386 cm**, `settled` **0.000768 cm**, `drained` **0.000627 cm** (all `< 0.001 cm`, **0 NaN / 0 Inf**)
  - Closed-box conservation (1,000 sub-steps at `waterSpeed=10`, `waterMaxSteps=10`): `hw` `409,527.27 → 409,518.92` (**−0.00204%**), `llvmpipe` `409,526.65 → 409,518.29` (**−0.00204%**)
  - Visual parity: `llvmpipe` `dry.dump`, `dry_nowater`, and `dry_idle_water` PNGs **100.0000% bit-identical (max diff 0)**; `hw` `rain`/`settled`/`drained` PNGs **99.9974% / 99.9850% / 99.9966%** within 2 (remaining large diffs are the fixed `NaN` black holes); `hw` `liquid-mercury` **99.9979%** within 2

### AMD Radeon 660M (Mesa 25.0.7, OpenGL 4.6 Core, Linux, quiet A/B)

*Synthetic scenes, `--fixed-step 0.0333333`, `srgb=0`:*

| Scenario | Before ms/f (FPS) | After ms/f (FPS) | Speedup | Peak RSS |
|---|---|---|---|---|
| `maui_dry_nowater_1600` (120f) | 15.59 (64.2) | **11.92 (83.9)** | **1.31×** | 178.8 → 159.2 MB (−11.0%) |
| `maui_dry_idle_water_1600` (120f) | 27.04 (37.0) | **15.70 (63.7)** | **1.72×** | 179.1 → 166.3 MB (−7.2%) |
| `maui_water_1600` (rain/settle/drain, 220f) | 44.55 (22.4) | **30.39 (32.9)** | **1.47×** | 182.0 → 187.8 MB (+3.1%) |
| `maui_water_heavy_1600` (`speed=3, max=30`, 150f) | 78.85 (12.7) | **55.77 (17.9)** | **1.41×** | 169.8 → 182.1 MB (+7.3%) |
| `maui_anim_mercury_1600` (`liquid-mercury` + rain, 120f) | 45.08 (22.2) | **32.45 (30.8)** | **1.39×** | 186.7 → 208.6 MB (+11.7%) |
| `islandmorph_water_1600` (150f) | 29.85 (33.5) | **21.55 (46.4)** | **1.38×** | 180.4 → 186.8 MB (+3.5%) |
| `maui_closedbox_640` (1,000 sub-steps, 250f)\* | 40.56 (24.7) | **21.24 (47.1)** | **1.91×** | 172.2 → 180.5 MB (+4.9%) |

*Water overhead vs `maui_dry_nowater_1600` (Radeon 660M):* idle `+11.45 → +3.78 ms/f` (**3.03×**), active rain/settle/drain `+28.96 → +18.48 ms/f` (**1.57×**), heavy `+63.26 → +43.85 ms/f` (**1.44×**).
*\*`maui_closedbox_640` baseline ran at `waterSpeed=1` due to pre-existing `waterSpeed 100` rejection in `tests/water.rs:39`; after ran at `waterSpeed=10` (both `waterMaxSteps=10`).*

### Mesa `llvmpipe` (OpenGL 4.5 Core, software renderer)

| Scenario | Before ms/f (FPS) | After ms/f (FPS) | Speedup | Peak RSS |
|---|---|---|---|---|
| `maui_dry_nowater_1600` (60f, quiet) | 300.20 (3.3) | **143.01 (7.0)** | **2.10×** | 322.1 → 269.7 MB (−16.3%) |
| `maui_dry_idle_water_1600` (60f, quiet) | 340.88 (2.9) | **172.43 (5.8)** | **1.98×** | 354.7 → 305.9 MB (−13.8%) |
| `maui_water_1600` (220f)\*\* | 750.17 (1.3) | **224.65 (4.5)** | **3.34×** | 353.4 → 306.6 MB (−13.3%) |
| `maui_anim_mercury_1600` (60f)\*\* | 891.41 (1.1) | **190.06 (5.3)** | **4.69×** | 355.9 → 345.0 MB (−3.1%) |
| `islandmorph_water_1600` (90f)\*\* | 959.82 (1.0) | **201.77 (5.0)** | **4.76×** | 341.6 → 305.2 MB (−10.7%) |
| `maui_closedbox_640` (250f)\*\* | 550.88 (1.8) | **207.91 (4.8)** | **2.65×** | 317.5 → 281.5 MB (−11.3%) |

*\*\*Later baseline `llvmpipe` runs overlapped sibling Cargo builds; `maui_dry_nowater_1600` and `maui_dry_idle_water_1600` were quiet on both before and after.*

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
| Linux Mint 22.x / Ubuntu 24.04 (amd64) | `arsandbox-tc-0.1.0-mint22-ubuntu24.04.deb` |
| Linux Mint 21.x / Ubuntu 22.04 LTS (amd64) | `arsandbox-tc-0.1.0-mint21-ubuntu22.04.deb` |
| Debian 13 "trixie" / LMDE 7 (amd64) | `arsandbox-tc-0.1.0-debian13.deb` |
| Debian 12 "bookworm" / LMDE 6 (amd64) | `arsandbox-tc-0.1.0-debian12.deb` |

Step-by-step instructions for non-technical users (including the one-time Windows WinUSB camera step and SmartScreen explanation): **[docs/guide/install.md](../guide/install.md)**.

---

## Credits & Licence

- **Original Augmented Reality Sandbox (SARndbox):** Dr. Oliver Kreylos, UC Davis — <https://github.com/vrui-vr/arsandbox> · <https://web.cs.ucdavis.edu/~okreylos/ResDev/SARndbox/>
- **Vrui VR Development Toolkit:** Dr. Oliver Kreylos, UC Davis — <https://github.com/vrui-vr/vrui> · <https://web.cs.ucdavis.edu/~okreylos/ResDev/Vrui/>
- **C++ fork heritage:** `r-spring/arsandbox`
- **AR Sandbox TC:** Rust source code is licensed under the **GNU General Public License v2.0 or later** ([COPYING](../../COPYING)). Distributed release binaries are licensed under **GPL v3.0** (`packaging/windows/GPL-3.txt`) to satisfy Apache-2.0-only Rust dependencies; third-party notices are included in `packaging/THIRD-PARTY.txt`.
- Windows installer built with [Inno Setup](https://jrsoftware.org/isinfo.php) by Jordan Russell and Martijn Laan.
