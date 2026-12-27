<p align="center">
<a href="https://robertspring.ca"><img src="https://img.shields.io/badge/robertspring.ca-5B5BD6?style=for-the-badge&logo=firefoxbrowser&logoColor=white" alt="My website: robertspring.ca"></a>
<a href="https://buymeacoffee.com/r.spring"><img src="https://img.shields.io/badge/Buy_me_a_beer-FFDD00?style=for-the-badge&logo=buymeacoffee&logoColor=black" alt="Buy me a beer"></a>
<a href="https://ko-fi.com/rspring"><img src="https://img.shields.io/badge/Ko--fi-FF5E5B?style=for-the-badge&logo=kofi&logoColor=white" alt="Support me on Ko-fi"></a>
<a href="https://github.com/sponsors/r-spring"><img src="https://img.shields.io/badge/Sponsor_on_GitHub-EA4AAA?style=for-the-badge&logo=githubsponsors&logoColor=white" alt="Sponsor on GitHub"></a>
<a href="https://github.com/r-spring/arsandbox-tc"><img src="https://img.shields.io/badge/Star_this_repo-24292F?style=for-the-badge&logo=github&logoColor=white" alt="Star this repo"></a>
</p>

# AR Sandbox TC — Augmented Reality Sandbox in Rust (Windows & Linux)

**AR Sandbox TC** (*"total conversion"*) is a 100% open-source, from-scratch **Rust** rewrite of the original — and still the best — **Augmented Reality Sandbox** (**[SARndbox](https://github.com/vrui-vr/arsandbox)**) created by **Dr. Oliver Kreylos** at UC Davis, built on his **[Vrui](https://github.com/vrui-vr/vrui)** VR Development Toolkit.

It runs natively on **Windows 10/11 & Linux** from a single Rust codebase with **Kinect** v1 support (Xbox 360 Kinect & Kinect for Windows), drops the Linux-only Vrui and Kinect SDK dependencies, keeps full backwards compatibility with existing calibration files, and adds curated worlds, organic GPU animation layers, a live look editor, mouse sand sculpting, a built-in setup wizard, and a cross-platform control port.

## Features

- **Cross-platform single codebase:** Linux (`.deb` packages for Debian 13, Ubuntu 24.04 / Linux Mint 22) and Windows 10/11 x64 (Inno Setup installer & portable `.zip`), installing side-by-side with the legacy `arsandbox` package.
- **Native Kinect v1 driver + pluggable sensors:** Built-in Xbox 360 Kinect & Kinect for Windows depth driver over `libusb1-sys` (no vendor SDK, auto-fetches factory calibration without root), `.depth` file replay, and **11 built-in synthetic landscapes** (`maui`, `maui2`, `islandmorph`, `islands`, `abyss`, `volcano`, `crater`, `twinpeaks`, `flat`, `deeppit`, `ramp`) so anyone can run it without a camera. Add new sensors in one module ([docs/guide/adding-a-sensor.md](docs/guide/adding-a-sensor.md)).
- **Existing calibration files work unchanged:** Reads `BoxLayout.txt`, `ProjectorMatrix.dat`, `IntrinsicParameters-<serial>.dat`, and optional `DepthCorrection-<serial>.dat`.
- **Realistic shallow-water physics:** Multi-backend GPU fluid engine (`waterSolver = "auto"`): OpenGL 4.3+ shared-memory compute KP07 with Brodtkorb wet-tile early exit and zero-stall GPU CFL, OpenGL 3.3 SoA (`R32F`+`RG32F`) async-PBO fallback, Bates (2010) Local Inertial `"eco"` mode for weak GPUs, and `"reference"` `640×480` parity mode (`--cpp-edge-walls`). Defaults to L2-resident `320×240` physics paired with decoupled `waterLook = "realistic"` shading (cubic B-spline upsampling, flow-advected capillary ripples, Beer–Lambert absorption, caustics, and selective shoreline/crest foam; `"classic"` toggle included), holding closed-box volume within **< 0.03%** over 1,000 sub-steps and sleeping at `0 ms` when dry.
- **14 curated Worlds & 20 color maps (`.cpt`):** Switch live with `PageUp`/`PageDown` (worlds) or `3`/`4` (color maps), via `sandbox.toml`, or over the control port.
- **12 organic GPU animation layers:** `AuroraCrown`, `ContourFlow`, `EmberStorm`, `FlowNoise`, `GalaxyBasin`, `Hearts`, `MercuryFlow`, `OrbitTrap`, `Popcorn`, `StormLattice`, `VoidPortal`, and `WarpMarble` — terrain- and water-aware GLSL 3.30 shaders stackable up to **8 layers** with **7 blend modes** (`Add`, `Screen`, `Mix`, `Multiply`, `Portal`, `SoftLight`, `Warp`), opacity, speed, elevation masks, and hot-reload for custom user shaders.
- **Controls editor & gamepad / arcade controller support:** Every action (`keyRain`, `keyDrain`, `keyRainAtPointer`, `keyDryAtPointer`, `keyPreviousColorMap`, `keyNextColorMap`, `keyPreviousWorld`, `keyNextWorld`, `keyEditor`, `keyRaiseSand`, `keyDigSand`, `keyQuit`) accepts a list of keyboard keys, mouse buttons (`MouseLeft`, `MouseRight`, `MouseMiddle`, `MouseBack`, `MouseForward`, `MouseN`), and USB game controllers or arcade button encoders (`Pad button 1`, `Pad left`, `Pad hat up`, `Pad axis 5+`) via Linux `/dev/input/js*` and Windows `winmm` (`joyGetPosEx`) with zero extra crates. Rebind live in the Look Editor (`Add`, `×`, conflict-safe moves, `Save controls` with `.bak-<date>-<time>` backup, `Default controls`).
- **Live Look Editor (`egui`):** Press `E` or middle-click (or `--editor`) to toggle an overlay on single-screen setups or a dedicated window on dual-screen setups — edit worlds, sand color stops, contours, water styling, animation layers, and controls in real time ([docs/guide/worlds-and-editor.md](docs/guide/worlds-and-editor.md)).
- **Interactive mouse sand sculpting:** Hold left-click to raise sand and right-click to dig, with smooth undo in the editor.
- **Built-in GUI setup & calibration wizard (`--setup`):** Three-step `egui` workflow for projector screen selection, box corner fitting (`BoxLayout.txt`), and two-height disc projector calibration (`ProjectorMatrix.dat`), with lens-distortion resampling.
- **TCP control port, TOML config & diagnostics:** Localhost-only control port (`127.0.0.1:7263`, `--send`), validated `sandbox.toml` config, rotating `arsandbox-tc.log`, cross-platform screen keep-awake, single-instance lock, and `arsandbox-tc camera` diagnostics.
- **3D server/client streaming (`--remote` / `--client`):** Adapts Kreylos's `RemoteServer` / `SandboxClient` methodology into an optimized OpenGL 3.3 core TCP stream (default port `26000`). Streams `u16`-quantized bathymetry, water surface, and snow grids using non-blocking double-buffered PBO GPU readback, serpentine Paeth + ZigZag byte-plane deflate keyframes, changed-row spatial-temporal deltas (skipping unchanged grids), dynamic elevation range widening, live look/color-map sync, and bidirectional viewer poses. Another machine connects with `--client <host[:port]>` for an interactive 3D orbit/fly viewer with Beer-Lambert/Fresnel water, anti-aliased contours, diorama base, viewer avatars, and auto-reconnect.

## Where it stands

- **Verified on Linux software rendering & AMD Radeon 660M:** On Mesa 25.0.7 `llvmpipe` (OpenGL 4.5 core, Xvfb, sRGB off), **19 of 19** G1 comparisons match the C++ reference build bit for bit and closed-wall water volume holds at **−0.0020%** ([docs/results/](docs/results/)). Following the `48bb3f5` optimization wave (**154 tests passing, 0 warnings**), the release binary dropped **−34.3%** (`16.9 → 11.1 MiB`), AMD Radeon 660M (Mesa 25.0.7, OpenGL 4.6 core, synthetic scenes) runs **1.31×–1.91× faster** (idle water overhead **3.03×** lower; `1600×1200` dry `64.2 → 83.9 FPS`, rain/settle/drain `22.4 → 32.9 FPS`, `640×480` closed box `24.7 → 47.1 FPS`), and `FrameFilter` microbenchmarks are up to **8.13×** faster. See full tables in [docs/releases/RELEASE-PAGE.md](docs/releases/RELEASE-PAGE.md).
- **Not tested yet on real hardware:** live Kinect v1, a physical projector, NVIDIA/Intel discrete GPUs, Windows 10/11 runtime, the Windows installer / WinUSB driver step, and clean-VM `.deb` install walkthroughs. Treat this release as a preview.
- **Roadmap (Scope 9, not yet ported):** reaction-diffusion, crust, slime (Physarum), the abyss game with original TC creature art, hand/fist gesture detection & open-hand rain, easter eggs, world auto-cycle/playlists, and arcade whale-steering integration ([docs/scopes/09-fork-features.md](docs/scopes/09-fork-features.md)).

## Use

| Command | Does |
|---|---|
| `arsandbox-tc` | The sandbox, full screen on the projector. `Esc` closes it. |
| `arsandbox-tc --setup` | The set-up wizard: choose the projector's screen, find the box, calibrate the projector. |
| `arsandbox-tc --send "<command>"` | Send one command to the running sandbox, such as `waterSpeed 2`, `world coral-lagoon`, or `get colorMode`. |
| `arsandbox-tc camera` | Check the Kinect v1 and save a few diagnostic depth pictures. |
| `arsandbox-tc --source synthetic:maui` | Run a built-in landscape without a camera. Add `--window 1280x800` for a window and `--editor` for the look editor. |
| `arsandbox-tc --remote [port\|ip:port]` | Stream the live 3D sandbox (terrain, water, snow, look state) over TCP (default port `26000`; set `--remote-fps` or `remoteEnabled = true` in `sandbox.toml`). |
| `arsandbox-tc --client <host[:port]>` | Connect from another computer (or the same PC) to render and explore the live sandbox in interactive 3D (Orbit/Fly camera, contours, Beer-Lambert water, snow, auto-reconnect). |
| `arsandbox-tc --help` | Every command-line option. |

**Keys:** `1` rain everywhere and `2` drain (held) · `R` rain and `F` dry under the mouse pointer (held) · `3` and `4` step through the 20 colour maps · `PageUp` and `PageDown` step through the 14 worlds · `E` or middle-click toggles the look editor · `Esc` quits.
**Mouse & controllers:** left button raises the sand under the pointer, right button digs it (held); every action can be bound to keyboard keys, mouse buttons, or USB gamepad / arcade buttons in the editor's **Controls** section.

Settings live in `sandbox.toml` in `~/.config/arsandbox` (Linux) or `%APPDATA%\arsandbox` (Windows); every setting is optional and keeps its default if omitted. The log, `arsandbox-tc.log`, is in the same folder.

Installing: [docs/guide/install.md](docs/guide/install.md) · Release notes: [docs/releases/RELEASE-PAGE.md](docs/releases/RELEASE-PAGE.md).

## Building

You need Rust (stable) and, on Linux, `pkg-config` and `libudev-dev`.

```sh
cargo build --release
cargo test --workspace
```

The tests that open a window run only on request, on a virtual screen:

```sh
ARSANDBOX_TC_GL_TESTS=1 xvfb-run -a cargo test --release --workspace
```

The comparison with the C++ program needs its recorded G0 output and runs with [tools/g1/run-g1.sh](tools/g1/run-g1.sh).

## Documents

- Release page draft: [docs/releases/RELEASE-PAGE.md](docs/releases/RELEASE-PAGE.md)
- Scopes, one per part: [docs/scopes/](docs/scopes/README.md)
- Plan for step 0: [docs/plans/2026-12-20-step-0-proofs.md](docs/plans/2026-12-20-step-0-proofs.md)
- Results of proof and comparison runs: [docs/results/](docs/results/)
- Guides: [installing](docs/guide/install.md), [worlds and the look editor](docs/guide/worlds-and-editor.md), [adding a depth camera](docs/guide/adding-a-sensor.md)

## Licence

Source code: GNU General Public License, version 2 or (at your option) any later version. See [COPYING](COPYING).
Distributed release binaries: GPL version 3 (`packaging/windows/GPL-3.txt`), with third-party crate licence notices in `packaging/THIRD-PARTY.txt`.

## Credit

AR Sandbox TC is a full open-source Rust rewrite of the **Augmented Reality Sandbox (SARndbox)** created by **Dr. Oliver Kreylos** at UC Davis, built on his **Vrui VR Development Toolkit**:

- **GitHub repository:** <https://github.com/r-spring/arsandbox-tc>
- **Original SARndbox (AR Sandbox):** <https://github.com/vrui-vr/arsandbox> (project page: <https://web.cs.ucdavis.edu/~okreylos/ResDev/SARndbox/> / <https://arsandbox.ucdavis.edu>)
- **Vrui VR Toolkit:** <https://github.com/vrui-vr/vrui> (project page: <https://web.cs.ucdavis.edu/~okreylos/ResDev/Vrui/> — formerly [KeckCAVES/Vrui](https://github.com/KeckCAVES/Vrui))
- **Credit:** the Augmented Reality Sandbox is the work of Dr. Oliver Kreylos (UC Davis). AR Sandbox TC is a Rust rewrite of his C++ program, <https://github.com/vrui-vr/arsandbox>.
