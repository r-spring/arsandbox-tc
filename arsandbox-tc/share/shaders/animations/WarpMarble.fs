/***********************************************************************
WarpMarble.fs
Date: 2026-12-21
Luminous marble veins in slowly churning stone: noise warped by noise,
morphing and swelling on unrelated slow clocks. The veins climb with the
sand, so they bend round its hills and crowd on its slopes; they thicken
and thin along their length, some fading out while others surface. Water
polishes them brighter and greener.
Technique note: layered domain warping, a well-known technique; this code
is written from scratch for AR Sandbox TC; GNU GPL v2 or later.
***********************************************************************/

/* Four independent smooth noises: iChannel0 holds a random value per texel and channel. Interpolated here
   rather than by the texture unit, whose coarse filter weights step at a fraction of a pixel and would
   make the veins' anti-aliasing (fwidth) speckle. */
vec4 wmNoise(vec2 p)
{
    vec2 i = floor(p);
    vec2 f = fract(p);
    f = f * f * (3.0 - 2.0 * f);
    ivec2 c = ivec2(i) & 255;
    int cx1 = (c.x + 1) & 255;
    int cy1 = (c.y + 1) & 255;
    vec4 a = texelFetch(iChannel0, c, 0);
    vec4 b = texelFetch(iChannel0, ivec2(cx1, c.y), 0);
    vec4 d = texelFetch(iChannel0, ivec2(c.x, cy1), 0);
    vec4 g = texelFetch(iChannel0, ivec2(cx1, cy1), 0);
    return mix(mix(a, b, f.x), mix(d, g, f.x), f.y);
}

/* A two-component warp, about -1 to 1: three rotated octaves, each component turning between two of the
   noise's fields by the angles in m (cos, sin pairs), so it morphs without changing its strength. */
vec2 wmWarp(vec2 p, vec4 m)
{
    const mat2 rot = mat2(1.58, 1.21, -1.21, 1.58);
    vec2 v = vec2(0.0);
    float a = 1.0;
    for(int i = 0; i < 3; ++i)
    {
        vec4 n = wmNoise(p) - 0.5;
        v += a * vec2(dot(n.xy, m.xy), dot(n.zw, m.zw));
        if (i < 2)
        {
            p = rot * p + vec2(3.1, 7.7);
            a *= 0.45;
        }
    }
    return v * 2.4;
}

void mainImage(out vec4 fragColor, in vec2 fragCoord)
{
    vec2 res = iResolution.xy;
    float invResY = 1.0 / res.y;
    vec2 uv = fragCoord / res;
    vec2 p = (fragCoord - 0.5 * res) * invResY;
    float t = iTime;

    /* The sand, from four samples 6.5 px off diagonally: each lands between four texels, so the 8-bit
       heights come out smoothed (veins following raw terraces would jump). Height and slope per unit of p. */
    vec2 o = 6.5 / res;
    float ha = texture2D(iChannel1, uv + o).r;
    float hb = texture2D(iChannel1, uv + vec2(o.x, -o.y)).r;
    float hc = texture2D(iChannel1, uv - o).r;
    float hd = texture2D(iChannel1, uv + vec2(-o.x, o.y)).r;
    float e = (ha + hb + hc + hd) * 0.25;
    vec2 grad = vec2(ha + hb - hc - hd, ha + hd - hb - hc) * (res.y * (1.0 / 26.0));

    /* Water (dry sand reads up to about 0.07 deep: the depth is the difference of two grids). */
    float wet = smoothstep(0.08, 0.25, texture2D(iChannel2, uv).r);

    /* Slow clocks that never line up: the warp's fields turn, drift and swell. */
    float swell = 1.0 + 0.20 * sin(t * 0.071) + 0.12 * sin(t * 0.113 + 2.1);
    vec4 m1 = vec4(cos(t * 0.043), sin(t * 0.043), cos(t * 0.037 + 1.3), sin(t * 0.037 + 1.3));
    vec4 m2 = vec4(cos(t * 0.067 + 0.7), sin(t * 0.067 + 0.7), cos(t * 0.053 + 2.9), sin(t * 0.053 + 2.9));

    vec2 x = p * 1.3; // nothing from the sand or water here: their pixel noise would make fwidth, and the veins, speckle
    vec2 q = wmWarp(x * 1.1 + vec2(t * 0.018, -t * 0.012), m1);
    vec2 r = wmWarp(x * 1.9 + q * 1.2 * swell + vec2(-t * 0.015, t * 0.021) + 20.0, m2);

    /* Veins: level lines of a field that climbs with the sand, bent by both warps. A second, fainter family
       crosses at another angle, as in real stone. Distances are in pixels, so every vein is anti-aliased;
       the widths come from the smooth parts plus the sand's slope, not from fwidth of the stepped heights. */
    float sandF = 2.6 * (abs(grad.x) + abs(grad.y)) * invResY;
    float Fs = dot(x, vec2(1.1, 0.6)) + (q.x * 0.9 + r.y * 0.55) * swell;
    float Gs = dot(x, vec2(-0.5, 0.95)) * 1.1 + (r.x * 1.0 - q.y * 0.6) * swell + 0.37;
    float F = e * 2.6 + Fs;
    float G = e * 1.3 + Gs;
    float fwF = max(fwidth(Fs) + sandF, 1e-4);
    float fwG = max(fwidth(Gs) + 0.5 * sandF, 1e-4);
    float offF = abs(fract(F) - 0.5);
    float offG = abs(fract(G) - 0.5);
    float distF = offF / fwF;
    float distG = offG / fwG;

    /* Along each vein: how thick, how strong (veins surface and sink), and its hue. */
    vec4 a = wmNoise(x * 2.2 + r * 0.7 + 40.0);
    float thickF = 1.0 + 2.6 * a.r * a.r;
    float thickG = 0.9 + 1.0 * a.b;
    float strengthF = smoothstep(0.30, 0.70, a.g);
    float strengthG = smoothstep(0.55, 0.85, a.a) * 0.5;
    /* Where veins would crowd closer than a few pixels, let them go rather than shimmer. */
    strengthF *= 1.0 - smoothstep(0.08, 0.22, fwF);
    strengthG *= 1.0 - smoothstep(0.08, 0.22, fwG);

    float core = exp(-distF * distF / (thickF * thickF)) * strengthF + exp(-distG * distG / (thickG * thickG)) * strengthG;
    /* Glow measured in the field, not in pixels: smooth (fwidth is only good near a vein), and wider where
       the stone is stretched. */
    float halo = exp(-offF / (0.025 + 0.02 * thickF)) * (0.2 + 0.8 * strengthF) + exp(-offG / 0.03) * strengthG;

    float hue = q.y * 0.35 + r.x * 0.25 + e * 0.6 + t * 0.006;
    vec3 tint = mix(vec3(0.58, 0.20, 1.0), vec3(0.10, 0.80, 1.0), 0.5 + 0.5 * sin(6.2832 * hue));
    tint = mix(tint, vec3(0.30, 1.0, 0.92), wet * 0.5);

    vec3 col = tint * halo * 0.25;
    col += mix(tint, vec3(1.0, 0.95, 0.86), 0.25 + 0.5 * a.a * thickF / 3.6) * core;
    col *= 1.0 + 0.5 * wet;

    fragColor = vec4(min(col, vec3(1.0)), 1.0);
}
