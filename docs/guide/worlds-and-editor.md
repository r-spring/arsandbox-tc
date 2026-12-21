# Worlds and the look editor

A **world** is a look for the sandbox: the sand colours, the contour lines, the water's colour and behaviour, and
up to eight **animation layers** moving over the sand. The sandbox comes with 14 worlds, taken from the C++ fork.

## Changing worlds

- `PageDown` and `PageUp` step to the next and previous world, in name order.
- To start in a world every time, put its name in `sandbox.toml`: `world = "coral-lagoon"`.
- From a script or another program: `arsandbox-tc --send "world coral-lagoon"`, `--send nextWorld`,
  `--send previousWorld`.

## The look editor

Press `E` while the sandbox runs (or start it with `arsandbox-tc --editor`). Every change shows on the sand at once.
When the sandbox fills the only screen, the editor opens on top of the sand picture: drag it by its title, fold it
with the arrow, close it with the cross. With a second screen (or a sandbox started with `--window`) it opens in a
window of its own, as tall as what it shows. Close it when you are done; the sandbox keeps running.

- **World**: choose a world, or step with Previous and Next. To keep what the sand shows now, type a name (and a
  label, the name people see) and press Save world.
- **Sand colours**: choose a colour map. Open "Edit the colours" to change one: each row is a height and the colour
  sand at that height gets. Click a colour to change it, drag a height to move it, add or remove rows. Changed colours
  are kept when you save the world, as a colour map of the same name.
- **Contour lines**: on or off, and how far apart.
- **Water**: its colour, the colour of its glints, and how deep water must be to hide the sand. The editor lists the
  water keys: `1` rain everywhere and `2` drain, `R` rain and `F` dry under the mouse, all while held.
- **Sculpting**: hold the left mouse button over the sand to raise it, the right button to dig. Undo the sculpting
  smooths it all away. The sculpted sand is shown, rained on and animated like real sand, on a camera too; it is not
  kept when the sandbox stops.
- **Animation layers**: add a layer, choose its animation, and set:
  - **Blend**: how it goes over the sand. Add light and Screen make it glow, Replace paints over the sand, Darken
    shades it, Portal shows the pattern only in its bright parts, Soft light tints the sand, and Warp colours bends
    the sand's colour bands along the pattern.
  - **Opacity** and **Speed**.
  - **Only between**: shows the layer only where the sand is between two heights, for example only in the valleys.

  Layers are drawn in list order; Up and Down change it. Water and contour lines always stay on top.

## Where the files are

Your own worlds, colour maps and animations are kept next to `sandbox.toml` (`~/.config/arsandbox` on Linux,
`%APPDATA%\arsandbox` on Windows), in the folders `worlds`, `colormaps` and `animations`. A world of yours with the
same name as one of the program's takes its place.

A world file is plain text and can be written by hand:

```toml
label = "Coral Lagoon"
heightColorMap = "CoralLagoon.cpt"
useContourLines = true
contourLineSpacing = 4.0
waterColor = [0.0, 0.27, 0.82]

[[layer]]
animation = "OrbitTrap"
blend = "screen"
opacity = 0.6
heights = [-5.0, 2.0]
```

A world can set `heightColorMap`, `useContourLines`, `contourLineSpacing`, `waterColor`, `waterReflectionColor`,
`waterOpacity`, `waterSpeed`, `waterAttenuation`, `evaporationRate` and `rainStrength`; what it leaves out is taken
from `sandbox.toml`. Writing your own animation: see `share/shaders/animations/README.md` in the program's folder.

## Not in this version

The fork's worlds also have slime, reaction-diffusion, crust, the abyss creatures and wave bursts. TC does not have
these yet; each converted world file names what it leaves out.
