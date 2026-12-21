# Part 6: Program shell

Everything around the sandbox itself: starting, the window on the projector, the order of work in each frame,
settings, keys, the control port, messages to the person, and the log.

## What it replaces

- Vrui as the owner of the program: `main`, the frame loop, the window, keyboard and mouse, command-line handling,
  configuration files, the tool plug-ins and menus (`01-inventory.md` §1.3 to §1.5).
- The plain-sandbox share of `Sandbox.cpp` (5,252 lines, of which about 1,500 are upstream): construction, settings,
  the frame and display functions.
- The POSIX control pipe and its dispatcher inside `Sandbox::frame`.
- The launcher's duties (`bin/launch-exhibit.sh`, `bin/keep-screen-on.py`, the dialogs it shows) and the
  one-command helper `bin/sarnd`.

## In scope

**One executable, `arsandbox-tc`.** Ways to start it:

| Start | Does |
|---|---|
| no arguments | the sandbox, full screen on the projector |
| `--setup` | the set-up screens (part 5) |
| `--send "<command>"` | sends one command to the running sandbox and prints the answer |
| `camera` | the camera diagnosis (part 1) |
| `--source synthetic:<scene>`, `file:<prefix>`, `kinect` | chooses the depth source |
| `--window <w>x<h>`, `--display <name>` | a plain window for testing, or a named screen |
| `--frames <n>`, `--screenshot <frame>:<file>`, `--fixed-step <seconds>` | test runs that end by themselves |

**Starting.**

- Only one sandbox at a time: a second start says so and exits. The control port doubles as the lock.
- Settings are loaded; a missing file means defaults.
- No box layout: the set-up is offered. No camera: the synthetic scene runs, with a line on screen saying so.
- The window is borderless and full screen on the chosen projector screen. The mouse pointer hides after a few
  seconds without movement.
- The screen is kept on while the sandbox runs: on Linux through `org.freedesktop.ScreenSaver` as
  `bin/keep-screen-on.py` does today, on Windows through `SetThreadExecutionState`.
- Anything that stops the start is shown as a window with a sentence a person can act on, and written to the log.

**Each frame, in a fixed order** (today's `frame` then `display`, cut down to this version):

1. Take the newest filtered depth frame, if there is one, and hand it to the drawing parts.
2. Handle key presses and commands from the control port.
3. Refresh the sand height in the water grid and run the water sub-steps.
4. Draw the surface.

All of this is on one thread. The camera and the filter have their own threads (parts 1 and 2). The loop keeps
running at the screen's rate when no camera frames arrive, as today.

**Settings.** One file, `sandbox.toml`, in the user's settings folder. Every setting is declared once in the code:
name, type, range, default, unit, and whether it scales with the box. From that one declaration come the key in the
file, the control command, and range checking with a warning in the log. Names are today's (`waterSpeed`, not a new
spelling). Defaults are the shipped `etc/SARndbox.cfg` values where that file and the C++ code disagree
(`01-inventory.md` §0.5). Only the settings of the parts in this version exist.

**Keys.** The ones in the installation guide: `1` and `2` (rain and drain, held), `R` and `F` (rain and dry at the
pointer, held), `Esc` (quit). `3` and `4` step through the colour maps (agreed 2026-12-20). Key assignments
can be changed in the settings file.

**Control port.** Text lines over TCP on `127.0.0.1`, one command per line, an answer per line (`ok`, a value, or
`error ...`).

- Reachable from this PC only. A connection whose first line looks like a web request is closed, so a web page
  cannot send commands (December plan §3).
- Command words and arguments are today's, for the commands whose features exist in this version: `waterSpeed`,
  `waterMaxSteps`, `waterAttenuation`, `rainStrength`, `evaporationRate`, `snowLine`, `snowMelt`, `addWater`,
  `addWaterGentle`, `waterClear`, `colorMap`, `heightMapPlane`, `useContourLines`, `contourLineSpacing`, `ping`.
  Plus `get <setting>`, `set <setting> <value>` and `screenshot <file>`. `<file>` is a file name only: the picture
  goes in the `screenshots` folder next to `sandbox.toml`, so the port cannot write anywhere else.
- A command for a feature not yet in TC answers `error not in this version`; an unknown word answers
  `error unknown command`. World scripts written for the C++ program can then be pointed at TC later without
  silent failures.

**Log.** One file in the user's folder, replaced at a size limit, with the program version, the system, the graphics
driver, the camera found, and every warning. It is what a person attaches to a bug report.

## Out of scope

Menus and the water dialog; a tuning panel. Vrui's tool system and navigation. More than one window. Worlds, world
scripts, playlists and auto-cycle. Arcade buttons and joystick. Start at login and other exhibit-PC set-up (a guide
covers them).

## Done when

1. Starts full screen on the chosen screen on Windows 10 and 11, and on Linux under X11 and under Wayland, with a
   1600 by 1200 projector as second screen. Checked on real hardware for at least one of each.
2. A second start exits with the message. `Esc` quits and leaves no process behind.
3. The screen stays on for 30 minutes with a one-minute blanking setting, on each system.
4. An automatic test sends every command in the list once and checks the answer, and sends one command of a later
   feature and one nonsense word.
5. An automatic test loads a settings file with every setting, one out of range and one unknown, and checks the
   values used and the warnings.
6. Runs with no screen attached in automatic builds (hidden window or virtual display), on the synthetic source,
   ends after `--frames`, and writes the screenshot.
7. With the camera unplugged at start, the synthetic scene and the notice appear within five seconds.

## Risks and unknowns

- **Full screen on a chosen screen** differs between Windows, X11 and Wayland, and between `winit` versions. Check 1
  is on real hardware for that reason.
- **Borderless windows on Windows** go through the desktop compositor and may add a frame of delay (December plan
  §9, not verified). Measured in `08-verification.md`.
- **Wayland** does not let a program place its window on a named screen in every desktop. If it cannot, the
  program says which screen to move it to, or runs through XWayland.

## My calls

- A control port in the first version, though no world uses it yet: the comparison tests need to script water, and
  the live-tuning tool and worlds need it later.
- TOML for settings; not Vrui's format, which nothing else reads.
- Keys `3` and `4` step colour maps until worlds exist.
