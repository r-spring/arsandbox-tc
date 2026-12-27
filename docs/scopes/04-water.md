# Part 4: Water

The water that flows over the sand: a simulation running on the graphics card, the keys that add and remove water,
and the water's colour on the surface.

## What it replaces

- `WaterTable2` (1,531 lines; upstream, 79 lines added by the fork for edge walls and step amortisation).
- The water tools: `GlobalWaterTool` (rain and drain everywhere) and `LocalWaterTool` (rain and dry at the pointer),
  and the rain-disc drawing in `Sandbox.cpp` (`renderRainDisk`, `addWater`, about lines 305 to 390).
- The water loop in `Sandbox::display` (`Sandbox.cpp`, from about line 4910: `updateBathymetry`, then the
  `runSimulationStep` loop).
- Shaders, from `share/Shaders/`: `Water2BathymetryUpdateShader.fs`, `Water2SlopeAndFluxAndDerivativeShader.fs`,
  `Water2MaxStepSizeShader.fs`, `Water2EulerStepShader.fs`, `Water2RungeKuttaStepShader.fs`, `Water2BoundaryShader.fs`,
  `Water2WaterAddShader` (.vs/.fs), `Water2WaterUpdateShader.fs`, and
  `SurfaceAddWaterColor.fs`.

## In scope

**The liquid-water simulation.** Keep the shallow-water solver and its reference grid. The optimized shader fuses the source update with the second Runge–Kutta stage.

- Grid of 640 by 480 cells by default (`waterTableSize`), covering the box.
- Textures: sand height (bathymetry), water quantity (level and two momentum components), time derivative, largest
  safe step, and the water-adding target. The three-channel float targets become four-channel ones, because
  three-channel float targets are not guaranteed to be drawable in core OpenGL (December plan §7.3).
- Sand height is checked every drawn frame and redone only when a new depth image has arrived
  (`WaterTable2.cpp:899`); the water then adapts to it.
- Each sub-step runs in the order of `WaterTable2::runSimulationStep` (`WaterTable2.cpp:1049`): slopes, fluxes and derivative; largest safe step;
  Euler step; derivative again; Runge-Kutta step; boundary; added water; update (`01-inventory.md` §4.3).
- The largest safe step is read back from one pixel on the first sub-step of a frame; the following sub-steps use
  0.8 of it without reading (`waterAmortizeCfl`, on). This is the fork's speed-up and stays.
- Per frame the simulated time is frame time times `waterSpeed`, cut into at most `waterMaxSteps` sub-steps (30).
- Settings with today's names and defaults, the shipped `etc/SARndbox.cfg` winning where it differs from the code:
  `waterSpeed`, `waterMaxSteps`, `waterMinTimeStep`, `waterAmortizeCfl`, `waterEdgeWalls` (on in the shipped file:
  walls at the box edges so water pools), attenuation, `evaporationRate`.
- `evaporationRate` keeps today's meaning, including its sign: the value is a deposit, so a positive number adds
  water and a negative one removes it.

**A fixed-step mode for tests:** a set time step and no dependence on frame time, so two builds can be compared.

**Adding and removing water.** The keys of the installation guide:

| Key | Action today | Source |
|---|---|---|
| `1` held | rain everywhere, at `globalWaterAddRate` (0.25) | `GlobalWaterTool.cpp:70-96` |
| `2` held | drain everywhere, at `globalWaterDrainRate` (2.0) | same |
| `R` held | rain at the pointer, at `rainStrength` (0.25) | `LocalWaterTool.cpp:95-104` |
| `F` held | dry at the pointer | same |

Rain at the pointer draws a disc of water into the water-adding target; its radius today is three times Vrui's
"pick distance", which TC replaces by a setting with the same resulting size on the exhibit.

**The pointer marker.** Today a translucent blue cylinder hangs from the pointer and is hidden wherever the sand is
higher than the pointer's plane (`LocalWaterTool.cpp:110-175`). TC draws a blue disc on the sand under the pointer
at any sand height. This is a deliberate change, the only one in this part.

**Water colour on the surface.** `SurfaceAddWaterColor.fs` ported as it is today (264 lines, including the fork's
colour handling), with the default water colour and `waterOpacity` 2.0. The commands that change water colour come
back with worlds.

## Out of scope

The engineering water mode and the roughness and absorption grids. Rain from hands held over the sand. Water drawn
as its own lit surface (`-rws`, `WaterRenderer`). Reading water and sand grids back to the CPU for game logic.
Shockwaves that push water. Any change to the numerical method.

## Done when

1. In fixed-step mode, on a recorded stream with a fixed script (add water, wait, drain), the water-level grid at
   five fixed frames differs from the C++ program's by less than 0.001 cm in every cell. Needs the dump tool of
   `08-verification.md`.
2. The same frames match as pictures, with the tolerance of `03-terrain.md` check 2.
3. In a closed box with no rain, drain or evaporation, the total water volume changes by less than 0.1% over 1,000
   sub-steps.
4. The four keys do what the table says, tested by sending key events in a headless run and reading the water grid.
5. GPU time per sub-step is within 10% of the C++ program's on the same PC, both measured with timer queries.
6. Ten minutes with rain held on the exhibit PC: no stall, no growth in memory.

## Risks and unknowns

- **Four-channel instead of three-channel targets** costs memory traffic. Measured in check 5.
- **The one-pixel read-back** stalls the pipeline once per frame. It stays, because removing it changes stability
  (December plan §6). An option to read one frame late is not built in this version.
- **Check 1 may be too strict.** Different shader compilers may reorder float arithmetic. If cells differ only in
  the last bits and the pictures match, the tolerance is restated with the evidence.

## My calls

- Precipitation enters the water solver as liquid at every elevation. Old `snowLine` and `snowMelt` settings are
  ignored by the config loader. The 3D stream still accepts older v1 packets carrying a snow grid.
- The marker fix is in scope: the fault is known, documented in the guide, and falls out of drawing the marker anew.
- The traditional mode only. The engineering mode needs the colour camera, which part 1 leaves out.

## Future snowpack and spring runoff

An optional seasonal model could accumulate a snowpack by elevation and express the stored amount as snow water
equivalent. A spring temperature scenario would turn part of that storage into liquid water and feed it into the
existing solver. Track stored snow, meltwater supplied to the solver and outlet discharge separately so the exhibit
can display both runoff timing and total volume. This feature needs its own inputs and water-budget checks.
