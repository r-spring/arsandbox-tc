/***********************************************************************
Popcorn.fs
Date: 2026-07-15
Terrain-reactive popcorn-iteration field, authored for the "warp" blend
mode: outputs a smooth grayscale luminance field whose gradient bends the
elevation colormap lookup (SurfaceAddShadertoy.fs mode 6).
Technique note: popcorn dynamical maps after Clifford Pickover, as
described in Inigo Quilez's public article
https://iquilezles.org/articles/popcorns/ — this code is an original
AR-Sandbox implementation; no Shadertoy source is copied or adapted.
***********************************************************************/

void mainImage(out vec4 fragColor, in vec2 fragCoord)
{
    vec2 uv = fragCoord.xy / iResolution.xy;
    vec2 p = (2.0 * fragCoord.xy - iResolution.xy) / iResolution.y * 1.4;

    /* iChannel1 defaults to bathymetry; terrain shifts the orbit phases
       and step size so peaks and basins carry different filaments. */
    float terrain = texture2D(iChannel1, uv).r;

    /* Fistbump/cursor drift (iMouse is centered when no pointer is active,
       so the default contribution is zero). */
    vec2 drift = (iMouse.xy / max(iResolution.xy, vec2(1.0)) - 0.5) * 0.3;

    /* Exhibit pace: much slower than typical demo shaders. */
    float t = iTime * 0.08;
    vec4 ph = t * vec4(1.0, -1.0, 0.7, -0.6)
            + vec4(0.0, 2.1, 3.7, 1.3)
            + terrain * 2.4;

    float h = 0.07 + 0.035 * terrain;

    vec2 z = p + drift;
    float broad = 0.0;
    float thread = 0.0;
    for(int i = 0; i < 48; ++i)
    {
        /* Original popcorn-family step: coupled trig map with a mild
           quadratic cross term. */
        z -= h * cos(ph.xy + z.yx + sin(ph.zw + 2.0 * z.yx) + 0.8 * z.x * z.y);

        float d2 = dot(z - p, z - p);
        broad += exp(-0.7 * d2);

        /* Return-proximity density: spikes where the orbit revisits its
           start, which is what draws the thin popcorn filaments. */
        thread += 1.0 / (0.35 + 14.0 * d2);
    }
    broad /= 48.0;
    thread /= 48.0;

    /* Broad escape swells plus thin filaments; contrast-shape so quiet
       regions stay truly flat (the warp compositor gates tiny offsets,
       leaving the colormap untouched there). */
    float swell = smoothstep(0.15, 0.90, broad);
    float wisp = smoothstep(0.55, 1.15, thread);
    float lum = clamp(swell * 0.70 + wisp * 0.50, 0.0, 1.0);

    fragColor = vec4(vec3(lum), 1.0);
}
