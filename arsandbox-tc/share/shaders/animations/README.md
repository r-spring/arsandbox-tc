# Animations

Each `.fs` file here is one animation for the sandbox's animation layers. Pick them in the look editor (key E) or
name them in a world file (`[[layer]]`, `animation = "OrbitTrap"`).

The animations here began as toys we added (`share/Shaders/Shadertoys/`) to the C++ AR Sandbox by Dr. Oliver Kreylos,
https://github.com/vrui-vr/arsandbox, and were rewritten for AR Sandbox TC to move more like living things: they follow the
sand's slopes and contours and react to water. Like the rest of AR Sandbox TC they are under the GNU General Public
License, version 2 or later.

## Adding your own

Put a `.fs` file in the `animations` folder next to your `sandbox.toml` (the editor shows the folder), then press
"Reload animations" in the editor. A file there with the same name as one here takes its place. A world that names
an animation nobody has yet shows an error until you add the file and press "Reload animations".

The file is a Shadertoy-style fragment shader: it defines

```glsl
void mainImage(out vec4 fragColor, in vec2 fragCoord)
```

and no `main()`. It is compiled as GLSL 3.30; `texture2D` may be used for `texture`. It gets `iResolution`, `iTime`,
`iTimeDelta`, `iFrame`, `iMouse` (the middle), `iDate`, and four channels:

- `iChannel0`: fixed noise.
- `iChannel1`: the sand's height, 0 at the colour map's lowest height to 1 at its highest; red, green and blue are the
  same.
- `iChannel2`: the water: its depth in red, its flow across and up the box in green and blue, around 0.5.
- `iChannel3`: the layer's own previous picture, for trails and feedback.

The picture covers the box, 1280 by 960 pixels. Black is drawn as see-through, so draw on a black background.

Code taken from Shadertoy is under its author's licence (often CC BY-NC-SA), which does not allow it to be shipped
with this program; keep such files on your own sandbox.
