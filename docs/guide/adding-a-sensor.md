# Adding a 3D sensor

AR Sandbox TC talks to every depth camera through one interface, `DepthSource`, in
[`arsandbox-tc/src/depth/mod.rs`](../../arsandbox-tc/src/depth/mod.rs). The filter, the terrain picture, the water
and the set-up never see which camera it is. To add a sensor, you write one module and add one line to a table.

## 1. Write the module

Put it in `arsandbox-tc/src/depth/<name>.rs` (or a folder, like `depth/kinect/`) and implement `DepthSource`:

| Method | What it gives |
|---|---|
| `size()` | Depth frame width and height in pixels. Any size works. |
| `intrinsics()` | `depth_projection`: a 4x4 row-major matrix that takes `(x + 0.5, y + 0.5, raw depth, 1)` to camera space in centimetres. `depth_lens_distortion`: the lens model in Vrui's form (centre, 6 radial, 2 tangential, in tangent space), or all zeros for none. |
| `valid_depth()` | The raw values that are readings, `(min, max)`. Anything outside means "no reading". The default, `(0, 2046)`, is the Kinect v1's. A sensor that reports millimetres with 0 for "no reading" returns something like `(1, 10000)`. |
| `pixel_correction()` | Optional per-pixel depth correction (`scale`, `offset`), if the sensor has a calibration for it. |
| `box_layout()` | Only for sources that know where the sand is (the synthetic one). Real cameras leave the default. |
| `describe()` | One line for the screen and the log, such as `Kinect v1, serial A00365A10630039A`. |
| `start(sink)`, `stop()` | Stream frames on the source's own thread. Call `sink` with each `RawFrame`: row 0 first, one `u16` per pixel, time in seconds. `stop` must end the thread. |

The raw values can be in any unit: the depth projection turns them into centimetres. Keep them as the sensor
delivers them, and put the unit change into the matrix. That way the filter's arithmetic stays the same for every
sensor.

## 2. Add it to the table

In `depth/mod.rs`, add one entry to `KINDS`:

```rust
("realsense", "realsense[:<serial>], an Intel RealSense camera", |arg, _smooth| Ok(Box::new(realsense::RealSense::open(arg)?))),
```

`arg` is the text after `realsense:` (empty when there is none). `smooth` is the `smoothDepth` setting, for
sensors that have their own depth smoothing.

The kind is then available as `--source realsense` on the command line, as `source = "realsense"` in
`sandbox.toml`, and in the set-up screens.

## 3. Check it

- `arsandbox-tc --setup --source <kind>` can find the box and the projector.
- `arsandbox-tc --source <kind> --window 1280x800` then shows the sand. Before the projector step is done, the box is
  shown from straight above.
- If your sensor reports lens distortion, it is taken out with Vrui's formula
  ([`depth/lens.rs`](../../arsandbox-tc/src/depth/lens.rs)): the sandbox moves its surface mesh, and the set-up
  resamples the picture to a pinhole one. Check in the set-up that straight edges of the box look straight.
- Add a test that runs without the device: decode a recorded frame, or check the depth projection on known
  points.

## What stays out of the module

USB or SDK details stay inside your module and its dependencies. Nothing else in TC may depend on them. If the
sensor needs a system library or a driver, say so in [install.md](install.md) and in the packages
(`packaging/`).
