/***********************************************************************
Popcorn.fs
Date: 2026-12-21
Pickover's popcorn fractal, alive: every point follows the popcorn map
for a while. Glowing threads run where the orbits end up level, curling
wherever the map curls, with a soft glow round the curling regions; in
the calm between them, fluffy kernels pop, each on its own uneven timer
and brightest in the low ground: a quick bloom that swells and fades.
The map's step and phases wander on slow incommensurate clocks and the
plane is warped by drifting noise and bent by the slope, so the threads
curl and regrow rather than slide. Black between, so the sand shows.
Technique note: popcorn dynamical maps after Clifford Pickover, as
described in Inigo Quilez's public article
https://iquilezles.org/articles/popcorns/ - this code is an original
AR Sandbox TC implementation, under the GNU General Public License,
version 2 or later; no Shadertoy source is copied or adapted.
***********************************************************************/

/* Smooth value noise from the noise texture: one fetch, four independent channels. */
vec4 pcNoise4(vec2 p)
{
    vec2 i = floor(p);
    vec2 f = fract(p);
    f = f * f * (3.0 - 2.0 * f);
    return texture(iChannel0, (i + f + 0.5) / 256.0);
}

void mainImage(out vec4 fragColor, in vec2 fragCoord)
{
    vec2 uv = fragCoord.xy / iResolution.xy;
    vec2 p = (2.0 * fragCoord.xy - iResolution.xy) / iResolution.y;
    float t = iTime;

    float e = texture(iChannel1, uv).r;
    vec2 o = 8.0 / iResolution.xy;
    vec2 g = vec2(texture(iChannel1, uv + vec2(o.x, 0.0)).r - texture(iChannel1, uv - vec2(o.x, 0.0)).r,
                  texture(iChannel1, uv + vec2(0.0, o.y)).r - texture(iChannel1, uv - vec2(0.0, o.y)).r);

    /* Slow states on incommensurate clocks: noise in time, so nothing loops or ticks. */
    vec4 s1 = pcNoise4(vec2(t * 0.053, 4.5));
    vec4 s2 = pcNoise4(vec2(t * 0.021, 12.5));

    /* The plane is warped by drifting noise and bent down the slope (saturated, for the steep walls). */
    const float zoom = 1.8;
    vec2 w = pcNoise4(p * 0.7 + vec2(t * 0.02, -t * 0.015)).ba - 0.5;
    float gl = length(g);
    vec2 z = p * zoom + w * 0.35 - g / (0.02 + gl) * min(gl, 0.03) * 3.0;

    /* The popcorn map, with a breathing step and wandering phases; height shifts the phases, so the
       pattern changes over the sand. J follows how the orbit stretches a pixel. */
    float h = 0.035 + 0.03 * s1.r;
    vec2 ph = vec2(t * 0.07, -t * 0.05) + 3.0 * s2.rg + e * 2.2;
    mat2 J = mat2(1.0);
    for(int i = 0; i < 20; ++i)
    {
        vec2 a3 = 3.0 * z.yx;
        vec2 inRange = step(abs(a3), vec2(1.35));
        vec2 tn = tan(clamp(a3, -1.35, 1.35)); // tamed tangent: curls without infinite spikes
        vec2 arg = z.yx + tn + ph;
        vec2 hdv = -h * cos(arg) * (1.0 + 3.0 * (1.0 + tn * tn) * inRange);
        /* Specialize mat2(1.0, hdv.y, hdv.x, 1.0) * J to skip the 4 unit-diagonal multiplies. */
        vec2 j0 = J[0];
        vec2 j1 = J[1];
        J[0] = vec2(j0.x + hdv.x * j0.y, j0.y + hdv.y * j0.x);
        J[1] = vec2(j1.x + hdv.x * j1.y, j1.y + hdv.y * j1.x);
        z -= h * sin(arg);
    }

    /* Threads: lines along which the orbits end up level, two families, which curl wherever the map
       does. J gives their spacing on screen, so each is drawn about a pixel and a half wide, and lines
       crowding closer than a few pixels fade out instead of aliasing. */
    float pz = zoom * 2.0 / iResolution.y;
    vec2 k = vec2(2.1, 1.7);
    vec2 phase = z * k + vec2(0.7 * s2.b, 1.3 * s1.g) * 6.2831853;
    vec2 rate = k * vec2(length(vec2(J[0].x, J[1].x)), length(vec2(J[0].y, J[1].y))) * pz; // phase per pixel
    vec2 invRate = 1.0 / max(rate, 1.0e-4);
    vec2 spacing = 3.14159265 * invRate;
    vec2 dpx = abs(phase - 3.14159265 * floor(phase * (1.0 / 3.14159265) + 0.5)) * invRate;
    vec2 lines = exp(-dpx * dpx * (1.0 / 1.8)) * smoothstep(3.5, 8.0, spacing);
    float calm = smoothstep(4.0, 12.0, min(spacing.x, spacing.y));
    /* Curls: a glow where the stretching crosses about one pixel, outlining the curling regions
       without filling them. */
    float tear = length(vec4(J[0], J[1])) * 0.7071 * pz;
    float lt = log2(tear) + 0.5;
    float curl = exp(-lt * lt * 0.9);

    /* Kernels: fluffy puffs in the orbit's own plane, which the map curls on screen, each popping on
       its own uneven timer (a quick bloom that swells, a slow fade), brightest in the low ground. */
    vec4 n = pcNoise4(z * 0.9 + 7.0);
    vec3 col = vec3(0.0);
    if (calm > 0.0)
    {
        float puff = pcNoise4(z * 2.3 + 31.0).r * 0.65 + pcNoise4(z * 5.1 + 3.0).g * 0.35;
        float timer = fract(t * (0.10 + 0.12 * n.g) + n.r * 2.0 + 0.6 * s1.b);
        float t06 = timer * (1.0 / 0.06);
        float pop = t06 * exp(1.0 - t06);
        pop *= calm * smoothstep(0.50, 0.72, puff + 0.10 * pop) * (0.45 + 0.9 * smoothstep(0.42, 0.12, e));

        /* Butter, caramel and candy pink, drifting slowly; nothing at all between the features, so the
           sand shows through clean. */
        float tint = n.b + 0.3 * s2.b;
        vec3 kernel = mix(vec3(1.0, 0.84, 0.45), vec3(1.0, 0.56, 0.24), smoothstep(0.3, 0.6, tint));
        kernel = mix(kernel, vec3(1.0, 0.42, 0.62), smoothstep(0.55, 0.85, tint));
        col = kernel * pop * 1.2;
    }
    float glint = 0.6 + 0.6 * n.a; // brightness wanders along each thread
    col += vec3(1.0, 0.84, 0.50) * lines.x * glint * 0.85 + vec3(1.0, 0.38, 0.62) * lines.y * glint * 0.8;
    col += mix(vec3(1.0, 0.50, 0.28), vec3(0.95, 0.35, 0.80), n.b) * curl * (0.45 + 0.35 * n.a);

    fragColor = vec4(col, 1.0);
}
