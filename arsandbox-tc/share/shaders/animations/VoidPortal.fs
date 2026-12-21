/***********************************************************************
VoidPortal.fs
Date: 2026-12-21
Deep digs open onto the void: a wavering, breathing rim of light along
the dig's own outline, a corona licking up the slope outside it, and
inside, a window onto an indigo void: nebula, broken whirlpool arcs and
stars swirling round the dig's shape and sinking into the dark; flooded,
it churns faster.
Original-code note: written from scratch for AR Sandbox TC; GNU GPL v2 or
later.
***********************************************************************/

/* Four independent smooth noises in one fetch: iChannel0 holds a random value per texel and channel. */
vec4 vpNoise(vec2 p)
{
    vec2 i = floor(p);
    vec2 f = fract(p);
    f = f * f * (3.0 - 2.0 * f);
    return texture2D(iChannel0, (i + f + 0.5) / 256.0);
}

/* The void's colours round a loop: violet, magenta, deep teal, acid green and back. */
vec3 vpPalette(float x)
{
    vec3 c = 0.5 + 0.5 * cos(6.2832 * (x + vec3(0.0, 0.36, 0.70)));
    return mix(vec3(0.55, 0.10, 1.0), vec3(0.25, 1.0, 0.35), c.g * c.g) * (0.6 + 0.4 * c.r) + vec3(0.35, 0.0, 0.25) * c.b * c.b;
}

void mainImage(out vec4 fragColor, in vec2 fragCoord)
{
    vec2 res = iResolution.xy;
    vec2 uv = fragCoord / res;
    vec2 p = (fragCoord - 0.5 * res) / res.y;
    float t = iTime;

    /* The sand, from four samples 6.5 px off diagonally: each lands between four texels, so the 8-bit
       heights come out smoothed. Height, slope (per unit of p), uphill and along the contour. */
    vec2 o = 6.5 / res;
    float ha = texture2D(iChannel1, uv + o).r;
    float hb = texture2D(iChannel1, uv + vec2(o.x, -o.y)).r;
    float hc = texture2D(iChannel1, uv - o).r;
    float hd = texture2D(iChannel1, uv + vec2(-o.x, o.y)).r;
    float e = (ha + hb + hc + hd) * 0.25;
    vec2 grad = vec2(ha + hb - hc - hd, ha + hd - hb - hc) * (res.y * (1.0 / 26.0));
    float slope = length(grad);
    vec2 up = grad / max(slope, 1e-4);
    vec2 around = vec2(-up.y, up.x);

    /* Water (dry sand reads up to about 0.07 deep: the depth is the difference of two grids). */
    vec4 wat = texture2D(iChannel2, uv);
    float wet = smoothstep(0.08, 0.25, wat.r);
    vec2 flow = (wat.gb - 0.5) * wet;

    /* The rim: a level line of the sand that breathes on two slow clocks and wavers with a drifting noise.
       Its distance in pixels (negative inside) keeps it the same width on steep and gentle sand; that
       estimate only holds near the level, hence the band. */
    float breath = 0.6 * sin(t * 0.19) + 0.4 * sin(t * 0.31 + 1.7);
    vec4 rn = vpNoise(p * 2.2 + vec2(t * 0.031, -t * 0.023));
    float level = 0.17 + 0.013 * breath + 0.03 * (rn.r - 0.5);
    float band = smoothstep(0.07, 0.02, abs(e - level));
    float dist = clamp((e - level) / max(slope / res.y, 2e-5), -400.0, 400.0);
    float inside = smoothstep(3.0, -30.0, dist);
    float deep = clamp((level - e) / 0.18, 0.0, 1.0);
    float rimFade = smoothstep(0.02, 0.12, slope) * band;
    float fill = inside * (1.0 - 0.85 * smoothstep(0.55, 1.0, deep));

    if (fill <= 0.0 && rimFade <= 0.0)
    {
        fragColor = vec4(0.0, 0.0, 0.0, 1.0);
        return;
    }

    /* Swirl: round the contours (so round the dig, whatever its shape), sinking inward, faster deeper and
       when flooded. Drawn as two copies of a pattern carried along it, each restarting while the other
       shows, their beats offset across the box so nothing restarts all at once. */
    float spin = (0.05 + 0.10 * deep) * (1.0 + 0.7 * wet);
    vec2 vel = (around * spin - up * 0.02) * smoothstep(0.03, 0.25, slope) + flow * 0.2;
    float phase = t * (1.0 / 2.4) + rn.g * 1.7;
    float f0 = fract(phase);
    float f1 = fract(phase + 0.5);
    float wA = 1.0 - abs(2.0 * f0 - 1.0);
    float f0t = f0 * 2.4;
    float f1t = f1 * 2.4;
    vec2 sp = p * 6.0;
    vec4 neb = mix(vpNoise(sp - vel * (6.0 * f1t) + 71.0), vpNoise(sp - vel * (6.0 * f0t) + 13.0), wA);

    vec3 col = vec3(0.0);
    if (fill > 0.0)
    {
        vec2 sq = p * 42.0;
        float starA = vpNoise(sq - vel * (42.0 * f0t) + 5.0).a;
        float starB = vpNoise(sq - vel * (42.0 * f1t) + 37.0).a;
        float stars = smoothstep(0.90, 0.99, starA) * wA + smoothstep(0.90, 0.99, starB) * (1.0 - wA);

        /* Inside, a window onto the void: indigo nebula swirling round the dig (black cannot be drawn, so the
           void is this colour), whirlpool arcs on the dig's walls, bands of the depth sinking inward, broken and
           bent by the swirl so they travel round the dig's own shape (analytical width avoids fwidth in branch),
           and stars; all fading out at the bottom, where the void swallows the light. */
        col = mix(vec3(0.20, 0.03, 0.55), vec3(0.46, 0.07, 0.88), smoothstep(0.30, 0.80, neb.r));
        col = mix(col, vec3(0.04, 0.50, 0.58), smoothstep(0.62, 0.92, neb.g) * 0.6);
        col *= (0.7 + 0.5 * neb.b) * fill;
        float bands = e * 22.0 + (neb.r - 0.5) * 2.2 + t * 0.21;
        float bandWidth = (22.0 * (abs(grad.x) + abs(grad.y)) + 14.0) / res.y;
        float arcs = smoothstep(0.35, 1.0, 0.5 + 0.5 * cos(6.2832 * bands)) * (1.0 - smoothstep(0.10, 0.30, bandWidth));
        arcs *= smoothstep(0.25, 0.75, neb.b) * smoothstep(0.08, 0.30, slope);
        col += vpPalette(neb.g * 0.6 + deep * 0.4 + t * 0.013) * arcs * 0.8 * fill;
        col += vec3(0.85, 1.0, 0.90) * stars * fill;
    }

    if (rimFade > 0.0)
    {
        /* The rim, thick and thin by turns, its bright knots carried round it by the swirl. */
        float knot = neb.a;
        float wide = 1.8 + 5.0 * knot * knot;
        float rim = exp(-dist * dist / (wide * wide)) * rimFade;
        float halo = exp(-abs(dist) / (9.0 + 16.0 * knot)) * rimFade;
        vec3 rimCol = vpPalette(knot * 0.8 + rn.b * 0.6 + t * 0.021);
        col += rimCol * halo * 0.35 + mix(rimCol, vec3(0.92, 1.0, 0.78), knot * knot) * rim * (0.55 + 0.6 * knot);

        /* Corona: streaks up the slope outside the rim. Noise read at the point's foot on the rim is the same
           all along its slope line, so streaks follow the sand; each reaches its own length and flickers. */
        vec2 foot = p - up * (dist / res.y);
        vec4 cn = vpNoise(foot * 16.0 + vec2(t * 0.11, t * 0.07));
        vec4 wf = vec4(cos(t * 0.9), sin(t * 0.9), cos(t * 0.6 + 2.0), sin(t * 0.6 + 2.0));
        float lick = clamp(0.5 + 1.2 * dot(cn - 0.5, wf), 0.0, 1.0);
        float reach = 6.0 + 55.0 * lick * lick * (0.7 + 0.3 * breath);
        float corona = smoothstep(-2.0, 4.0, dist) * exp(-max(dist, 0.0) / reach) * lick * rimFade;
        col += vpPalette(lick * 0.5 + rn.b * 0.6 + t * 0.021 + 0.3) * corona * 0.45;
    }

    fragColor = vec4(min(col, vec3(1.0)), 1.0);
}
