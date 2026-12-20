# Part 1: Camera

Gives the rest of the program depth frames, and the numbers needed to turn a depth pixel into a point in space. The
frames come from a Kinect v1, from a recording, or from a built-in synthetic scene. Nothing outside this part knows
which.

## What it replaces

- Kreylos's Kinect package, as far as the sandbox uses it. Its source is in `dist/sources/kinect-5.1-fe8d8e0.tar.gz`
  (GPL 2 or later): `Kinect/Camera.cpp` (1,630 lines, the Kinect v1 over libusb), `Kinect/FileFrameSource.cpp` and
  `Kinect/DepthFrameReader.cpp` (recorded streams), and the `getCalib` step of `KinectUtil.cpp` (the depth
  matrix at lines 589 to 606, its change from millimetres to centimetres at 810 to 814, the file at 816 to 835).
- The synthetic camera: `SyntheticFrameSource.cpp` (165 lines) with its scenes in `SynthScene.h` (895), used by
  `-synth` and whenever no camera is found; and `tools/synth-kinect.cpp` (202), which writes the same scenes out as
  stream files.
- The package's install-time job that fetches the camera's factory calibration as root.

## In scope

**One interface, `DepthSource`.** Open, start, stop; frame size; serial number; the depth projection matrix and lens
distortion ("intrinsics"); the per-pixel depth correction, if there is one; and the newest raw frame, handed over on
the source's own thread. Raw frames keep Kreylos's convention, because the filter's thresholds are written in those
units: 16-bit values holding the Kinect's 11-bit raw depth, with 2047 meaning "no reading". A source may bring its own box layout:
the synthetic one does, as `SyntheticFrameSource::getBoxLayout` does today, because a real sandbox's layout would
not fit it.

**Synthetic source.** The scenes of `SynthScene.h`, generated in the program and seeded, so the same seed
gives the same frames. It is what a PC with no camera shows and what automatic tests use. New test scenes use
irregular natural shapes, not round mounds.

**Recorded source.** Reads the `.depth` streams the C++ tools write today (`01-inventory.md` §3.7). The parts of
that format the inventory could not pin down are in the Kinect source archive named above. It also reads the
averaged-capture file of `CaptureDepth.cpp` (format in that file's header), which the set-up screens use.

**Kinect v1, live.** A port of `Kinect/Camera.cpp`, depth only:

- Finds the camera by USB ID: `045E:02AE` (Xbox 360 Kinect) and `045E:02BF` (Kinect for Windows).
- Start-up command sequence, 640 by 480 at 30 frames a second, on isochronous endpoint `0x82` with 1,760-byte
  packets; reassembly of packets into frames; unpacking the 11-bit packed stream.
- The camera's built-in depth smoothing is left on, because that is how the exhibit really runs. The shipped
  settings file tries to switch it off (`etc/SARndbox.cfg:234-235`, `smoothDepthFrames false`), but the camera code
  reads other names (`smoothDepth` and `compressDepth`, `Camera.cpp:1390-1393`), so those lines have no effect and
  the defaults apply: both on (`Camera.cpp:959`). TC copies what runs and offers smoothing as a setting.
- The camera's compressed depth format gives the same values as the plain one. It is ported only if the plain
  stream drops frames on the proof.
- The three behaviour differences Kreylos's code already handles: model 1473 and Kinect for Windows answer the
  calibration query with a different size (`Camera.cpp:884`), Kinect for Windows needs an alternate USB interface
  (`:887`), and the newer models report their serial number through the audio device (`:830-866`).
- Unplugging while running does not crash the program; it shows a notice and tries again every two seconds. A
  missing camera at start gives a plain message and the synthetic scene.

**Intrinsics.** In this order:

1. An intrinsics file for this serial number, in Kreylos's format (`IntrinsicParameters-<serial>.dat`; 256 bytes,
   32 little-endian 64-bit floats for the exhibit's camera). Looked for in the program's own folder, then where the
   C++ package and a source build put it. An existing sandbox therefore uses the very numbers it was calibrated with.
2. Otherwise the factory calibration is read from the camera and turned into the depth matrix with the same formula
   as `KinectUtil getCalib`, including its change to centimetres, then saved in the same format in the user's folder.
   The file's second half, the colour camera's matrix, is written as the identity: nothing in the sandbox uses it,
   and its fit is about 140 lines (`KinectUtil.cpp:623-760`) for no gain. TC never writes into the C++ package's
   folders. This needs no root and replaces the install-time job.

A per-pixel depth correction file (`DepthCorrection-<serial>.dat`) is read if one exists. Making one is out of scope.

**Access to the device.**

- Linux: a udev rule in the package gives the logged-in user access to the camera (as today).
- Windows: the camera must be assigned to the generic WinUSB driver. The installer does this (`07-packaging.md`).
  This part detects the unassigned case and says what to do in plain words.

**A diagnosis command**, `arsandbox-tc camera`, that prints what it found (model, serial, firmware answer, driver
state on Windows) and measures frames per second and dropped frames for a given time. It is the tool for bug
reports from people whose camera does not work.

## Out of scope

Colour and infrared images, the tilt motor, the LED, audio. Kinect v2, Orbbec, RealSense and Microsoft's Kinect kit.
The Kinect network source (`-p`). More than one camera. Writing recordings in Kreylos's format (a simple dump for
tests is enough).

## Done when

1. **Proof first (step 0):** a throwaway program reads one valid depth frame from the Kinect with our own Rust code
   over `libusb1-sys`, on Linux and on Windows 11 with the camera on WinUSB. Recorded: libusb version, USB
   controller, frames per second over one minute.
2. On both systems the diagnosis command shows 30 frames a second for ten minutes with under 1% of frames dropped.
3. For the exhibit's camera, the matrix computed from the device equals the file the C++ package made, to nine
   significant digits.
4. With the same still scene, the mean of 60 frames differs from `CaptureDepth`'s output by less than 0.5 raw units
   on pixels both call valid.
5. The recorded source returns, frame for frame, the same values as the reference build's dump of the same
   stream (`08-verification.md`), for one synthetic and one recorded stream.
6. Unplugging and replugging the camera recovers without a restart, ten times in a row.

## Risks and unknowns

- **Isochronous transfers on Windows** are the reason for the proof. Sources say libusb supports them with WinUSB
  since 1.0.23 (fixed in 1.0.26); nobody here has run it. If it fails: try libusb's libusbK path, then reopen the
  choice between this and Microsoft's kit.
- **USB 3 controllers.** Kinect reports on Windows are mixed. The diagnosis command records the controller so
  failures can be grouped.
- **Other Kinect models.** Only the exhibit's unit can be tested (its model is not yet recorded; the USB
  descriptor shows it the next time it is plugged in: `bcdDevice` above `0x010b` means model 1473). Model 1473 and Kinect for Windows are ported from Kreylos's code and stay untested.
- **Serial number through the audio device.** On Windows the audio device is not assigned to WinUSB. For the newer
  models the port must get a stable identity another way, or the installer assigns that device too. Open until a
  newer model is at hand.
- **libusb's licence** is LGPL 2.1. It is loaded as a separate library file, which that licence allows.

## My calls

- Depth only. Nothing in the first version uses colour.
- `libusb1-sys` with raw calls, not `rusb`'s safe layer and not `nusb`, for the reason in the overview.
- The intrinsics file keeps Kreylos's format and name, so TC reads the files the C++ program made.
