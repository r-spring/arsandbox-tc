# AR Sandbox TC

AR Sandbox TC ("total conversion") is a from-scratch Rust version of the AR Sandbox, for Windows 10 and 11 and for
Linux, from one code base. The first version covers sand colours, contour lines, water and the set-up of the box and
the projector. It has its own camera code for the Kinect v1 (Xbox 360 Kinect) and draws with OpenGL.

## Where it stands

- The sandbox runs: sand colours, contour lines, water, rain and drain keys, colour maps, a settings file and a
  control port for commands.
- Worlds: 14 looks from the C++ fork, and a look editor for sand colours, water colours and up to eight animation
  layers (fractals and other patterns) over the sand: on top of the sand picture on one screen, in a window of its
  own with two ([docs/guide/worlds-and-editor.md](docs/guide/worlds-and-editor.md)).
- Sculpting: hold the left mouse button over the sand to raise it, the right button to dig; on built-in landscapes
  this stands in for the hands in the sand.
- The set-up screens find the box and calibrate the projector.
- Depth comes from a Kinect v1, from a recording, or from built-in landscapes when no camera is plugged in. Other
  depth cameras can be added in one module ([docs/guide/adding-a-sensor.md](docs/guide/adding-a-sensor.md)).
- On Mesa's software renderer, its pictures and its depth and water dumps match the C++ program's bit for bit
  ([docs/results/](docs/results/)).
- Not tried yet on real hardware: the Kinect, a projector, a graphics card, and Windows. Until that is done, treat it
  as a test version.

## Use

| Command | Does |
|---|---|
| `arsandbox-tc` | The sandbox, full screen on the projector. `Esc` closes it. |
| `arsandbox-tc --setup` | The set-up: choose the projector's screen, find the box, calibrate the projector. |
| `arsandbox-tc --send "<command>"` | One command to the running sandbox, such as `waterSpeed 2` or `get colorMode`. |
| `arsandbox-tc camera` | Checks the Kinect and saves a few depth pictures. |
| `arsandbox-tc --source synthetic:maui` | A built-in landscape, full screen, without a camera. Add `--window 1280x800` for a window. |
| `arsandbox-tc --help` | Every option. |

Keys: `1` rain everywhere and `2` drain, while held; `R` rain and `F` dry under the mouse pointer, while held; `3` and
`4` step through the colour maps; `PageUp` and `PageDown` step through the worlds; `E` opens the look editor; `Esc`
quits. Mouse: the left button raises the sand under the pointer and the right button digs it, while held.

Settings are in `sandbox.toml` in `~/.config/arsandbox` (Linux) or `%APPDATA%\arsandbox` (Windows). The file is
optional; each setting it leaves out keeps its default. The log, `arsandbox-tc.log`, is in the same folder.

Installing: [docs/guide/install.md](docs/guide/install.md).

## Building

You need Rust (stable) and, on Linux, `pkg-config` and `libudev-dev`.

```
cargo build --release
cargo test --workspace
```

The tests that open a window run only on request, on a virtual screen:
`ARSANDBOX_TC_GL_TESTS=1 xvfb-run -a cargo test --release --workspace`. The comparison with the C++ program needs its
recorded output and runs with [tools/g1/run-g1.sh](tools/g1/run-g1.sh).

## Documents

- Scopes, one per part: [docs/scopes/](docs/scopes/README.md)
- Plan for step 0: [docs/plans/2026-12-20-step-0-proofs.md](docs/plans/2026-12-20-step-0-proofs.md)
- Results of proof and comparison runs: [docs/results/](docs/results/)
- Guides: [installing](docs/guide/install.md), [worlds and the look editor](docs/guide/worlds-and-editor.md),
  [adding a depth camera](docs/guide/adding-a-sensor.md)

## Licence

GNU General Public License, version 2 or (at your option) any later version. See [COPYING](COPYING).

## Credit

Based on the Augmented Reality Sandbox (SARndbox) by Oliver Kreylos, UC Davis, through the fork
https://github.com/r-spring/arsandbox.
