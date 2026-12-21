/***********************************************************************
FlowNoise.fs
Date: 2026-07-15
Terrain-reactive flow-noise advection field, authored for the "warp"
blend mode: dye from the adapter noise channel is marched along a
rotating noise-driven direction field, producing anisotropic streaks
whose gradients bend the elevation colormap lookup (mode 6).
Technique note: flow-field advection after Perlin & Neyret's "Flow
Noise" (SIGGRAPH 2001), a staple of Shadertoy flow shaders; this code
is an original AR-Sandbox implementation — no Shadertoy source is
copied or adapted.
***********************************************************************/

float fnHash(vec2 p)
{
    return fract(sin(dot(p, vec2(127.1, 311.7))) * 43758.5453);
}

float fnNoise(vec2 x)
{
    vec2 i = floor(x);
    vec2 f = fract(x);
    f = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
    float a = fnHash(i);
    float b = fnHash(i + vec2(1.0, 0.0));
    float c = fnHash(i + vec2(0.0, 1.0));
    float d = fnHash(i + vec2(1.0, 1.0));
    return mix(mix(a, b, f.x), mix(c, d, f.x), f.y);
}

vec2 fnFlowDir(vec2 q, float spin, float t)
{
    /* Gentle domain sway keeps the field from ever standing still. */
    q += 0.12 * sin(t * 0.8 + 1.7 * q.yx);
    float a = 6.2831853 * fnNoise(q * 1.7 + 0.13 * t) - spin;
    return vec2(cos(a), sin(a));
}

void mainImage(out vec4 fragColor, in vec2 fragCoord)
{
    vec2 p = fragCoord.xy / iResolution.xy;
    vec2 uv = (2.0 * fragCoord.xy - iResolution.xy) / iResolution.y;

    /* iChannel1 defaults to bathymetry; elevation joins the spin phase so
       flow curls differently over peaks and basins. */
    float terrain = texture2D(iChannel1, p).r;

    /* Exhibit pace. */
    float t = iTime * 0.3;
    float spin = t + 0.6 * uv.x + 1.8 * terrain;

    float acc = 0.0;
    float flow = 0.0;
    vec2 q = uv;
    for(int i = 0; i < 32; ++i)
    {
        vec2 dir = fnFlowDir(q, spin, t);
        float h = float(i) / 32.0;
        float w = 4.0 * h * (1.0 - h);

        /* Dye: the adapter noise channel (LINEAR, REPEAT) sampled coarse,
           so filtering smooths it; the march smears it into streaks. */
        float dye = texture2D(iChannel0, q * 0.35).r;
        dye *= 0.9 + 0.1 * dot(dir, vec2(0.707));

        flow += w * dye;
        acc += w;
        q += 0.009 * dir;
    }
    flow /= acc;

    /* Mild final direction shading, then restore the contrast the
       averaging compressed. */
    vec2 di = fnFlowDir(q, spin, t);
    flow *= 0.90 + 0.10 * dot(di, vec2(0.707));
    float lum = smoothstep(0.34, 0.62, flow);

    /* Slow macro mask varies streaming strength softly across the surface
       instead of gating regions to hard black. */
    float macro = fnNoise(uv * 0.8 + vec2(0.05, -0.04) * t + terrain);
    lum *= 0.35 + 0.65 * smoothstep(0.25, 0.75, macro);

    fragColor = vec4(vec3(lum), 1.0);
}
