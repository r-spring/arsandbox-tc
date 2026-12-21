# Part 2: Depth pipeline

Turns the camera's noisy raw frames into one steady depth image, and holds the geometry of the box: where the sand's
zero level is, where the four corners are, and how depth becomes elevation in centimetres.

## What it replaces

- `FrameFilter.cpp` and `FrameFilter.h` (468 lines, upstream, one line changed by the fork).
- The box-layout and scale set-up in `Sandbox.cpp` (about lines 1320 to 1545 today): reading `BoxLayout.txt`, the
  base plane, the box transform, the elevation range, the valid-depth planes.
- Vrui's `Threads::TripleBuffer`, `MutexCond` and `Thread`, as far as this code uses them.

## In scope

**The filter, ported as it is.** It is the behaviour visitors see when they put a hand in the sand, and it stays
exactly as today: stability matters more than speed here.

- Per pixel, a ring of the last `numAveragingSlots` raw samples (30) with running count, sum and sum of squares.
- A sample counts only if it lies between two planes in depth-image space, built from the elevation range above and
  below the base plane (`setValidElevationInterval`).
- A pixel is stable when it has at least `minNumSamples` samples (10) and its variance is at most `maxVariance` (2).
  A stable pixel's output changes only when the new mean differs by `hysteresis` (0.1) or more.
- An unstable pixel keeps its last stable value (`retainValids`, on).
- The spatial low-pass over the averaged image (`setSpatialFilter(true)`, `Sandbox.cpp:1464`).
- The per-pixel depth correction from part 1 is applied where the C++ filter applies it.
- The numbers in brackets are today's defaults from `Sandbox.cpp:840-843`; the filter class's own defaults differ
  and are not the ones in use.

**Threads.** The source's thread hands raw frames to a filter thread; the filter thread publishes its newest result;
the main thread picks up the newest result once per frame. Latest value wins and frames may be skipped: that is how
it works today (`01-inventory.md` §5.1). In Rust this is a small lock-free hand-over, about 50 lines.

**A synchronous mode for tests**, in which every input frame produces exactly one output frame in order, so results
can be compared with the C++ filter.

**Box geometry.**

- Reads `BoxLayout.txt` in today's text format: the base plane as `(nx, ny, nz), offset`, then four corners
  `(x, y, z)` in the order lower-left, lower-right, upper-left, upper-right (`01-inventory.md` §3.1).
- Projects the corners onto the base plane, builds the box transform (camera space to an upright box centred on the
  origin) and the box size, as `Sandbox.cpp:1327-1345` and `:1474-1479` do.
- The scale setting (`scaleFactor`) is fixed at 100 in this version: the base plane's units are centimetres. Other
  values need `Sandbox.cpp:1347-1380` ported first (it scales the box, the colour map and the water together).
- The elevation range: the setting if given, cut to the range of the colour map's keys as today
  (`Sandbox.cpp:1343`).
- "Pause topography": a switch that holds the last frame.

When the source brings its own box layout (the synthetic one), that is used instead of the file.

Outputs for the other parts: the filtered depth image (32-bit floats, one per camera pixel), the base plane, the box
transform and size, the elevation range. The depth projection matrix goes from part 1 straight to the drawing parts.

## Out of scope

Hand and fist extraction (`HandExtractor`, `FindBlobs`), the sculpting offsets applied to the depth image, the
roughness and absorption grids. A faster-reacting filter: tried on a branch before and shelved, because visitors
like hands showing as terrain.

## Done when

1. Unit tests cover the stability rule, hysteresis, the valid-range planes, and the spatial pass on small
   hand-made inputs.
2. In synchronous mode, on 300 frames of one synthetic and one recorded stream, every output pixel equals the C++
   filter's output to within 0.00001. This needs a small dump tool on the C++ side (`08-verification.md`).
3. For the exhibit's `BoxLayout.txt`, the base plane, box transform and box size equal the C++ values to nine
   significant digits.
4. The filter thread handles 30 frames a second of 640 by 480 input using under half of one CPU core on the exhibit
   PC, measured.

## Risks and unknowns

- **Exact equality.** The filter mixes integer statistics and float output. Small differences in the order of
  floating-point operations between compilers would show as differences near the hysteresis threshold. If check 2
  fails only at single pixels on the threshold, the tolerance is restated as a count of differing pixels.
- **Frame size.** The filter is written for any size; only 640 by 480 (Kinect v1) is tested in this version.

## My calls

- No new filter settings. Only today's names: `numAveragingSlots`, `minNumSamples`, `maxVariance`, `hysteresis`,
  `elevationRange`, `scaleFactor`.
- Linear algebra through the `nalgebra` crate, 64-bit floats for geometry as in the C++ code.
