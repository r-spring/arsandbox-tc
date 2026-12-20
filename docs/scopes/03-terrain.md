# Part 3: Terrain picture

Draws the sand: every camera pixel becomes a point of a surface, coloured by its height, with contour lines, as seen
by the projector. It also holds the small OpenGL base every drawing part uses.

## What it replaces

- `DepthImageRenderer` (482 lines), `ElevationColorMap` (453), the plain path of `SurfaceRenderer` (1,547, of which
  the fork added about 720 for effects), and the helpers `Shader`, `ShaderHelper`, `TextureTracker` (647).
- Vrui's OpenGL layer as far as these use it: `GLObject`, `GLContextData`, extension loaders, matrix wrappers.
- Shaders, from `share/Shaders/`: `SurfaceDepthShader` (.vs/.fs), `SurfaceElevationShader` (.vs/.fs),
  `SurfaceAddContourLines.fs`, and the part of the surface shader that `SurfaceRenderer.cpp:150-502` assembles from
  strings.
- The projector-matrix loader in `Sandbox.cpp:185-217`.

## In scope

**OpenGL base.**

- An OpenGL core-profile context. The lowest version accepted is set by the graphics proof below; the features in
  use need no more than 3.3 (`01-inventory.md` §4.5).
- A shader program type with uniforms set by name. A missing or misspelt uniform is an error in debug builds.
- Texture and framebuffer helpers, a full-screen quad, a grid mesh, GPU timer queries per pass, and the driver's
  debug messages written to the log in debug builds.
- Shaders are loaded from files at start, as today, so they stay editable and the same files can later carry the
  effects.

**Colour output.** Vrui's desktop default draws into a gamma-corrected (sRGB) screen mode; the launcher falls back
to a plain mode only on a PC that has none (`bin/launch-exhibit.sh:142-148`, `etc/vrui-no-gamma.cfg`). TC does the
same: gamma-corrected when the screen offers it, plain otherwise, and a setting to force either. Exactly what Vrui
converts in that mode is read from Vrui's source (`dist/sources/`) during the graphics proof.

**Shader upgrade, kept as GLSL.** Each shader gets a `#version` line; `varying` and `attribute` become `in` and
`out`; `texture2DRect` becomes `texture`; `gl_FragColor` and `gl_FragData` become declared outputs; matrices come in
as uniforms. Rectangle textures stay, so pixel addressing and every coordinate stay as they are. This is §7.2 of the
December plan, applied to the shaders of this part and of part 4.

**The surface.**

- The filtered depth image as a one-channel 32-bit float texture, uploaded when a new frame arrives.
- A grid mesh with one vertex per camera pixel, as triangle strips. The vertex shader turns pixel and depth into a
  point in camera space with the depth projection matrix, and applies the lens-distortion correction when the
  intrinsics carry one.
- Colour by height: a `.cpt` file becomes a 256-entry colour texture; elevation above the base plane (or above
  `heightMapPlane` when set) is the lookup. Both file syntaxes of today's loader are read (`01-inventory.md` §3.3).
  The default map is `HeightColorMap.cpt`.
- Contour lines: a first pass writes elevation at pixel corners into a float texture; the surface shader draws a
  line where the four corners around a pixel straddle a multiple of the spacing. On by default, spacing 2.0
  (`Sandbox.cpp:160`), both scaled with the box.
- The surface shader is still put together from named pieces in a fixed order, with only this version's pieces
  present: base colour, contour lines, water colour (from part 4). Effects slot in the same way later.

**Projection.**

- With a `ProjectorMatrix.dat` (16 little-endian 64-bit floats, row by row), the picture is drawn with that matrix
  alone, scaled as `Sandbox.cpp:1379` does. This is what `-fpv` does today and what a calibrated sandbox uses.
- Without one (a new install before set-up), the box is shown from straight above, filling the window. It is not
  aligned with the sand; the screen says so and offers the set-up.
- The inverse of the same matrix turns a mouse position into a point on the sand, for the water keys in part 4.

**Screenshots** of the drawn frame to a PNG file, on command. Tests and bug reports use them.

## Out of scope

Hill shading and shadows (`SurfaceIlluminate.fs`; the exhibit and the package run without). The dipping bed. More
than one window or view (`-wi`). Re-reading shaders while running. The world-name label. Every effect piece of the
surface shader.

## Done when

1. **Proof first (step 0):** a throwaway program, on Intel, AMD and NVIDIA Windows drivers and on Mesa, creates a
   32-bit float render target with two outputs, samples a rectangle texture, draws a grid as a triangle strip, reads
   back one float pixel and runs a timer query. Recorded per driver: versions and pass or fail.
2. On two streams played from files (a synthetic scene written out as a stream, and one recording), each with a box
   layout and a projector matrix that both programs load, at five fixed frames, the picture matches the C++
   program's (run with `-f`, `-slf`, `-fpv`, `-uhm`, no shading, same window size and colour mode): at least 99.5%
   of pixels within 2 of 255 per channel. Checked once with contour lines and once without. The built-in synthetic
   source cannot serve here: the C++ program shows it in Vrui's own view and ignores the matrix
   (`Sandbox.cpp:1310-1317`).
3. Every `.cpt` file in `etc/` loads and gives the same 256 colours as the C++ loader.
4. The exhibit's `ProjectorMatrix.dat` loads, and a point of known camera coordinates lands on the same window pixel
   as in the C++ program, within half a pixel.
5. The frame is drawn in under 4 ms of GPU time at 1600 by 1200 on the exhibit PC, measured with the timer queries.
   (The C++ program's figure is taken in step 0; this number is replaced by "within 10% of it" once known.)

## Risks and unknowns

- **OpenGL on Windows.** Old Intel graphics get only critical driver fixes, and Windows on ARM offers OpenGL 3.3 at
  most (`02-windows-landscape.md` §2.2). The proof decides the supported list. If a mainstream driver fails, the choice
  of OpenGL over `wgpu` is reopened with that evidence.
- **Colour mode.** If TC and the reference are compared in different modes, every colour differs. The mode is
  written into each reference picture's record. Which mode the exhibit PC really gets is recorded in step 0.
- **Laptops with two graphics chips** may start the program on the weak one. The program asks for the strong one
  the way NVIDIA and AMD document (`02-windows-landscape.md` §2.4); needs a test on such a laptop.
- **The comparison picture.** The C++ program draws through Vrui's window and the old pipeline; small differences
  at triangle edges are likely. The tolerance in check 2 is a first guess and is set after the first comparison.

## My calls

- OpenGL and GLSL, not `wgpu` and WGSL. The owner agreed on 2026-12-20.
- A top-down view when no projector calibration exists, instead of Vrui's viewer set-up, which TC does not have.
- Shader files stay in `share/Shaders/` style, one copy in TC's repository, so the C++ program's files stay
  untouched while both exist.
