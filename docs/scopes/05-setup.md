# Part 5: Set-up

The screens a person uses once per sandbox: telling the program where the sand is, and lining the projector up with
the camera. Both are inside the one program, the same on Windows and Linux, with no terminal and no typed numbers.

## What it replaces

- `bin/arsandbox-calibrate` (Python with GTK, about 1,000 lines) and `CaptureDepth.cpp` (238 lines): the box set-up
  built on 2026-12-18. Its design is in `docs/packaging/LINUX-PACKAGE-PLAN.md`, "Calibration plan: setting up the
  box", and stays the design here.
- `CalibrateProjector` (948 lines, a Vrui program) and the disc finder it uses from the Kinect package
  (`Kinect/DiskExtractor.cpp`, 797 lines), with the background capture of `Kinect/DirectFrameSource.cpp`. Today this step is a hand procedure from the README; the package does not
  offer it.
- Choosing which screen is the projector, which today is done in Vrui's configuration file by hand.

## In scope

**Step 1: which screen is the projector.** A list of the connected screens with name and size, and a button that
shows a large number on each. The choice is saved. Asked on first start and available again from the set-up.

**Step 2: the box.** The screens and the mathematics of today's tool, ported:

- "Flatten the sand, take your hands out of the box", then two seconds of frames averaged per pixel (60 frames; a
  pixel valid in fewer than half of them counts as missing).
- The camera's picture shaded by height, four dots to drag onto the corners of the sand, the box size shown while
  dragging, a plain warning when the dots do not make a rectangle or the sand is not flat.
- The base plane fitted to the sand inside the dots, keeping 10% clear of the walls.
- A slider for where the sea starts, 4 cm below the flat sand by default.
- Saved as `BoxLayout.txt` in today's text format, written to a temporary file and renamed, with the previous file
  kept under a dated name.
- A camera whose picture has lens distortion is refused with a plain message, as today.

**Step 3: the projector.** A port of what `CalibrateProjector` does, with instructions on screen:

- Before recording the empty box, a fit-to-box step shows a crisp border on the projector so all four edges can be
  pulled inside the sand walls (saved in `projector-area.txt`, leaving everything outside pure black).
- The projector shows a bounded crosshair strictly clipped to that safe area. The person holds a flat round disc
  over the crosshair, level with the sand, then at a different height. Kreylos's procedure uses a disc of 6 cm radius
  on a stick; the size is a setting.
- On dual-screen setups without `--window`, a second fullscreen borderless window drives the projector while the
  main window stays on the control screen with instructions, edge sliders, progress, RMS errors, and Save/Redo.
  Single-screen runs and `--window` keep compact controls strictly inside the safe area.
- Before the first point, 120 frames of the scene without the disc are recorded as background
  (`CalibrateProjector.cpp:157`, `:701-702`). From then on only what is nearer than the background counts; that is
  how the disc is told from the sand. The camera's own smoothing is off for this step, as today (`:362`).
- The disc finder locates the disc in the depth image (a connected patch at one depth, fitted as a disc in space:
  `setMinNumPixels(250)`, `setDiskRadius(6.0)`, margin 1.10, `CalibrateProjector.cpp:367-371`) and shows it, so the
  person sees when the program has it. A disc outside the four box corners is ignored (`:440-443`).
- A key press, or holding the disc still for two seconds, records the pair "disc centre in camera space, crosshair
  on the projector". The crosshair moves on through a grid (4 by 3 by default), then again at another height.
- From the pairs the projector matrix is solved as today: the 12 by 12 system of `CalibrateProjector.cpp:720-776`,
  with the smallest eigenvector found by a library routine instead of Kreylos's own. It is then completed to the
  saved 4 by 4 matrix exactly as `:835-872` does: a depth row from the points' depth range, widened, and the change
  from window pixels to clip coordinates using the window size.
- The result's error is shown in projector pixels, with a plain verdict and the choice to redo single points.
- Saved as `ProjectorMatrix.dat` in today's format (16 little-endian 64-bit floats), previous file kept.
- The window size and screen used are stored with it, and the sandbox warns when it later runs at another size.

**Where the files live.** The user's settings folder: `~/.config/arsandbox/` on Linux as today, the matching folder
under `%APPDATA%` on Windows. Files already there from the C++ package are used as they are.

**Running it.** From the menu entry "Sandbox: set up the box", and offered by the program itself when a camera is
plugged in and no box layout exists. Every step works on the synthetic source, so it can be tried and tested with no
camera.

## Out of scope

Depth-correction calibration (`CalibrateDepth`). Aligning the colour camera. More than one projector or camera.
Finding the box with no help from the person. Any change to the two file formats.

## Done when

1. For the captures used by `tests/test_calibrate_box.py`, the Rust code writes the same `BoxLayout.txt` numbers as
   the Python tool, to six decimal places. The Python tests are ported along.
2. For pairs generated from a known projector matrix, with and without added noise, the solver returns a matrix that
   maps the points back within 0.01 pixel (no noise) and within the noise level (with noise).
3. A `ProjectorMatrix.dat` written by TC is read by the C++ program, and one written by the C++ tool is read by TC,
   with the same picture placement.
4. All three steps can be clicked through in a headless run on the synthetic source, by a scripted test.
5. At the exhibit: a person who has not seen it follows the screens only, and ends with contour lines sitting on the
   real sand edges; the error shown is no worse than the current calibration's (5.2 pixels at one height, recorded
   2026-07-09).
6. The same on a Windows PC.

## Risks and unknowns

- **The projector step has never been made easy.** The first design of its screens should be tried by a person at
  the exhibit before it is finished. This is the part most likely to need a second round.
- **The disc.** What people have at hand varies. The step needs a clear rule for what works (size, flat, held level)
  and a visible "disc found" signal. An untested idea: a paper template to print.
- **Two heights are needed** for a matrix that is right at all sand heights. The exhibit's current matrix was made
  at one height. The screens must make the second height hard to skip.
- **Screen changes.** A projector that reports a different size after a restart makes the matrix wrong. The warning
  covers it; whether to rescale the matrix in that case is not decided.

## My calls

- One program for sandbox and set-up, instead of separate tools: one install, one camera owner, shared drawing code.
- The box step keeps the 2026-12-18 design unchanged. It was built to the owner's request and tested.
- The solver uses `nalgebra`'s symmetric eigen routine.
