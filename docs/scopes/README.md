# AR Sandbox TC: scope

TC means total conversion. AR Sandbox TC is a new program, written in Rust, that does what the AR Sandbox does today
and runs on Windows and on Linux from one code base. It replaces the C++ program (Kreylos's SARndbox 5.1 plus the
additions of our C++ fork; the original is https://github.com/vrui-vr/arsandbox) together with the two Linux-only libraries under it: Vrui and Kreylos's Kinect package.

This folder holds the scope: this overview and one file per part. A scope says what a part must do, what it leaves
out, how we know it is done, and what is still open. It is not yet a build plan; each part gets one after the owner
approves its scope.

File names in these scopes that are not in this folder (source files such as `Sandbox.cpp:1060`, and paths under
`docs/rewrite/`, `docs/packaging/`, `etc/`, `bin/`, `share/`, `packaging/`, `tools/`, `tests/` and `dist/sources/`)
are files of our C++ fork of https://github.com/vrui-vr/arsandbox. `01-inventory.md`, `02-windows-landscape.md`,
`03-review.md` and the "December plan" (`WINDOWS-REWRITE-PLAN.md`) are in the fork's `docs/rewrite/`.

Status: scopes 1 to 8 approved by the owner on 2026-12-20; their code is on the branch, G1 passed on Linux, G2 to G4
still open. Scope 9 (the fork features) written 2026-12-21, waiting for the owner.

## Decided

| Decision | Who, when |
|---|---|
| Full rewrite in Rust, for Windows and Linux | owner, 2026-12-20 |
| The plain ("vanilla") sandbox first; toys and the other fork features afterwards | owner, 2026-12-20 |
| Our own camera code for the Xbox 360 Kinect, no vendor kit | owner, 2026-12-20 |
| The name: AR Sandbox TC | owner, 2026-12-20 |
| The picture is placed with the projector calibration file (`-fpv` today) | owner, 2026-12-18 |
| OpenGL with the existing GLSL shaders, not `wgpu` | owner, 2026-12-20, on my recommendation |
| TC lives in a new repository of its own | owner, 2026-12-20 |
| One named Windows PC, with an NVIDIA card, is the Windows test PC | owner, 2026-12-20 |
| The repository is `r-spring/arsandbox-tc`, public | owner, 2026-12-20 |
| Water edge walls are closed: no water crosses the box edge, so TC's water differs from the C++ program's near the edge (`--cpp-edge-walls` keeps the C++ edges for the comparisons) | owner, 2026-12-20 |
| Worlds next, before a scope for the fork features, with a look editor (colours, animation and fractal layers) in a window of its own | owner, 2026-12-20 |
| The fork's abyss sprite art is dropped; TC makes creature art of its own | owner, 2026-12-21 |
| Only open hands make rain; closed fists only make gestures | owner, 2026-12-21 |
| The easter eggs are in scope 9 | owner, 2026-12-21 |
| Mouse sculpting is back: left button raises, right digs | owner, 2026-12-21 |
| The sandbox fills its screen; the look editor sits on top of it when there is one screen, sized to what it shows | owner, 2026-12-21 |

## What already exists, and what this replaces

`docs/rewrite/` in the fork holds a plan from 2026-12-09 for the same goal. It chose C++20 with SDL3 and OpenGL, and listed
"Rust with wgpu" under "not chosen" (`WINDOWS-REWRITE-PLAN.md` §2). The owner's decision of 2026-12-20 replaces that
choice of language. The rest of that folder stays the evidence this scope rests on:

- `01-inventory.md`: what today's code depends on and does, with file and line references.
- `02-windows-landscape.md`: cameras, graphics, packaging and licences on Windows in December 2026, with sources.
- `03-review.md`: an independent review of the first plan.

Ideas taken over from that plan, because they do not depend on the language: the cut into parts, the camera behind
one small interface, set-up screens inside the program that write today's file formats, control over a local network
port in place of the Linux-only pipe, each setting declared once, and gates that the new build must pass before it
replaces anything.

## Goals

1. A person installs it on Windows 10 or 11, or on Linux, without building anything and without a terminal.
2. It works with the Xbox 360 Kinect (Kinect v1), the camera the exhibit uses and most sandboxes own.
3. The calibration files of an existing sandbox (`BoxLayout.txt`, `ProjectorMatrix.dat`, the camera's intrinsics
   file) work unchanged. A sandbox calibrated for the C++ program needs no new calibration.
4. Sand colours, contour lines and water look and behave like the C++ program, within stated tolerances.
5. It runs with no camera, on built-in synthetic sand, so anyone can try it and automatic tests can run it.

## Not in the first version

Named so nobody builds them by accident. Each comes back later as its own scope.

- Fork features: Shadertoy toys, reaction-diffusion, slime (Physarum), crust, the abyss game and its sprites, worlds
  and playlists, eggs, hand and fist detection, shockwaves, hearts, sand sculpting, arcade buttons, world auto-cycle.
- Upstream features the exhibit and the package do not use: hill shading, water drawn as its own surface (`-rws`),
  the engineering water mode with roughness and absorption grids, rain from hands, the dipping bed, remote streaming
  (`-remote`, `SARndboxClient`), the Kinect network source (`-p`).
- Other cameras (Kinect v2, Orbbec, RealSense), macOS, Windows on ARM.

## What would make it a failure

- A build that needs its own calibration, different from the C++ program's.
- A Windows install that needs Zadig, a developer kit or a terminal.
- Replacing the exhibit's program before the gates in `08-verification.md` pass.
- A design that makes the fork features hard to add later. This is why the shaders stay in GLSL, the per-frame order
  stays as it is, and commands and settings keep today's names.

## How it is built

These are my calls unless the table above says the owner decided them. Each is open to correction.

| Choice | Reason |
|---|---|
| Rust, stable toolchain, one Cargo workspace | The C++ program, its shaders and the December evidence stay in the fork; TC copies the shaders it ports and refers to the rest. |
| OpenGL core profile through the `glow` and `glutin` crates, window from `winit` | The existing GLSL shaders are kept and only brought up to a current GLSL version, so the arithmetic stays the same and pictures can be compared with the C++ program. The toys are GLSL too and will run as they are later. |
| Camera code over libusb, called through `libusb1-sys` | The depth stream needs isochronous USB transfers. `rusb` has no safe interface for them and `nusb` does not support them at all (checked 2026-12-20). Kreylos's `Kinect/Camera.cpp` already uses these same libusb calls, so the port is line for line. libusb supports them on Windows with the built-in WinUSB driver since 1.0.23, with a fix in 1.0.26. |
| `egui` (`egui_glow`) for the set-up screens | One user interface on both systems, drawn in the same OpenGL window. |
| Settings in one TOML file; every setting optional | Replaces Vrui's configuration files. |
| Control over a TCP port on `127.0.0.1` with today's command words | Replaces the POSIX pipe, which Windows does not have. |
| Licence: the source stays GPL version 2 or later; binaries are distributed under GPL version 3 | The code is a port of GPL code. Some Rust crates (`winit`, `glutin`) are Apache-2.0 only, which fits GPL 3 and not GPL 2. To be confirmed crate by crate with `cargo deny` before the first release. |

## The parts

| # | Part | What it is | Needs | File |
|---|---|---|---|---|
| 1 | Camera | Depth frames from a Kinect v1, from a recording, or synthetic | | `01-camera.md` |
| 2 | Depth pipeline | Filtering, the box layout, elevation | 1 | `02-depth-pipeline.md` |
| 3 | Terrain picture | OpenGL base, sand surface, colour map, contour lines, projector matrix | 1, 2, 6 | `03-terrain.md` |
| 4 | Water | The water simulation, rain and drain, water colour | 2, 3, 6 | `04-water.md` |
| 5 | Set-up | Setting up the box and calibrating the projector | 1, 2, 3, 6 | `05-setup.md` |
| 6 | Program shell | Window, start-up, settings, keys, control port, logging | | `06-shell.md` |
| 7 | Packaging | Linux package, Windows installer, automatic builds, guide | 1, 5, 6 | `07-packaging.md` |
| 8 | Verification | Reference data from the C++ program, gates, rig and Windows checks | see below | `08-verification.md` |
| 9 | Fork features | Overlays, colour cycling, world label, abyss game, hands, easter eggs, auto-cycle and arcade buttons | 2, 3, 4, 6 | `09-fork-features.md` |

The shell's bare form (a window, the frame loop, settings) needs nothing and comes first; parts 1 to 5 then plug
into it, and its commands and settings grow with them. Verification runs both ways: its reference build, dump tools
and recorded reference must exist before the comparison checks of parts 2, 3 and 4 can run, and its gates need all
parts.

## Order of work

0. **Three proofs before anything else.** Each is a small throwaway program.
   - USB: one depth frame from our own Rust code, on Linux and on Windows (`01-camera.md`).
   - Graphics: float render targets, rectangle textures and a one-pixel float read-back, on Intel, AMD and NVIDIA
     Windows drivers and on Mesa (`03-terrain.md`).
   - Reference: pictures and timings from the C++ program on fixed input (`08-verification.md`).
   If the USB proof fails on Windows, the camera choice is reopened before more is built.
1. Shell with a synthetic source and flat coloured sand, built and tested automatically on both systems.
2. Depth pipeline and terrain picture, compared with the C++ program.
3. Water, compared with the C++ program.
4. Live camera on the exhibit PC (Linux) with the exhibit's own calibration files.
5. Set-up screens.
6. Windows: driver assignment, installer, test on a Windows PC with a Kinect and a projector.
7. Release as a preview, installable next to the C++ package. The exhibit stays on the C++ program until the fork
   features are in TC as well.

No time estimate exists for this route. The December plan's own figures for the same ground in C++ (its phases 0, 1,
2, 3 and 5) add up to 16 to 22 weeks for one developer with coding agents. This route rewrites about 7,500 lines of
upstream C++ instead of adapting them, and adds the camera code (about 3,000 lines to port from the Kinect package),
so it will not be shorter. The proofs in step 0 are
what turn this into an estimate. Their plan: [`../plans/2026-12-20-step-0-proofs.md`](../plans/2026-12-20-step-0-proofs.md).

## Agreed with the scopes, 2026-12-20

- Only the exhibit's own Kinect counts as tested. The other Xbox 360 model and the "Kinect for Windows" version stay
  "should work, untested" unless one is bought.
- Keys `3` and `4` step through the colour maps until worlds exist.
- TC cannot take Kreylos's later changes by merge; single features are ported by hand.

## Still open

1. **Hardware at the Windows test PC.** A Kinect and a projector have to be connected to the Windows test PC for
   the Windows checks: the exhibit's own, or a second Kinect.
2. **Intel and AMD graphics on Windows** stay untested: the Windows test PC has an NVIDIA card, and no other Windows PC is named.
3. **Rust is not installed on the owner's PC** (checked 2026-12-20). Until it is, the Rust code is built and tested
   only by the repository's automatic builds.
