/***********************************************************************
AuroraCrown.fs
Date: 2026-12-21
Aurora curtains crown the high ground. Each curtain hangs from a sharp
hem that follows a height contour, folds on noise warped by noise and
climbs the hill slowly; rays rise from the hem up the slope and fade
from green into violet. Arcs swell and die away along each curtain,
and faint stars twinkle over the low ground.
This code is original for AR-Sandbox (GPL 2 or later).
***********************************************************************/

/* Smooth value noise from the fixed noise texture: one fetch, four
   independent fields. */
vec4 acNoise(vec2 x)
{
    vec2 i = floor(x);
    vec2 f = fract(x);
    f = f * f * (3.0 - 2.0 * f);
    return texture2D(iChannel0, (i + f + 0.5) / 256.0);
}

void mainImage(out vec4 fragColor, in vec2 fragCoord)
{
    vec2 uv = fragCoord.xy / iResolution.xy;
    vec2 p = (2.0 * fragCoord.xy - iResolution.xy) / iResolution.y;
    vec2 px = 1.0 / iResolution.xy;
    float t = iTime;

    /* Height and slope from taps 8 pixels out, on texel corners: each
       averages four of the 8-bit heights, so hems and rays do not step. */
    float hR = texture2D(iChannel1, uv + vec2(8.5, 0.5) * px).r;
    float hL = texture2D(iChannel1, uv + vec2(-7.5, 0.5) * px).r;
    float hU = texture2D(iChannel1, uv + vec2(0.5, 8.5) * px).r;
    float hD = texture2D(iChannel1, uv + vec2(0.5, -7.5) * px).r;
    float e = 0.25 * (hR + hL + hU + hD);
    vec2 g = vec2(hR - hL, hU - hD) * 0.0625;
    float slope = max(length(g), 1.0e-6);
    vec2 up = g / slope;

    float crown = smoothstep(0.24, 0.37, e) * 2.2;
    float rim = min(min(uv.x, 1.0 - uv.x), min(uv.y, 1.0 - uv.y));
    float baseLit = crown * smoothstep(0.03, 0.08, rim);

    vec3 col = vec3(0.0);
    if (baseLit > 0.0)
    {
        /* Folds: slow noise, itself warped by slower noise, bends every hem. */
        vec4 w1 = acNoise(p * 0.9 + vec2(0.011, -0.007) * t + 3.1);
        vec2 q = p * 1.3 + (w1.xy - 0.5) * 2.2 + vec2(-0.019, 0.013) * t;
        vec4 w2 = acNoise(q + 11.0);
        float fold = (w2.x - 0.5) + 0.3 * (w1.z - 0.5);

        /* Hems every tenth of the height range, creeping uphill: curtains are
           born on the lower slopes and fade out over the summits. */
        float x = e * 10.0 + fold * 0.75 - t * 0.016;
        float lane = floor(x);
        /* Height above this curtain's hem, as a fraction of the band to the next
           one: the curtain is measured in height, not pixels, so the 8-bit
           steps of the slope cannot shake it. Analytical width avoids fwidth in branch. */
        float rise = x - lane;
        float aa = 10.0 * (abs(g.x) + abs(g.y)) + 0.0041;
        float above = rise / (10.0 * slope);

        /* Arcs that swell and die away along the curtain, read near its foot. */
        vec2 seed = vec2(lane * 7.31, lane * -4.17);
        vec2 foot = (fragCoord.xy - up * min(above, 60.0)) / iResolution.y;
        vec4 arc = acNoise(foot * 4.5 + seed.yx + vec2(-0.13, 0.08) * t);
        float surge = smoothstep(0.20, 0.62, arc.x);
        float lit = surge * baseLit;
        if (lit > 0.0)
        {
            float swell = 0.7 + 0.3 * sin(t * 0.23 + lane * 2.4 + 6.0 * arc.z);
            lit *= swell;

            /* Rays: fine noise averaged along the slope, so it streaks uphill; the
               streaks drift and flicker as the noise moves under them. */
            vec2 rq = fragCoord.xy * (1.0 / 9.0) + seed + vec2(0.9, -0.4) * t; /* 9-pixel noise cells, one per step */
            float rays = acNoise(rq - 1.5 * up).x + acNoise(rq - 0.5 * up).x
                       + acNoise(rq + 0.5 * up).x + acNoise(rq + 1.5 * up).x;
            rays = smoothstep(1.35, 2.65, rays);

            /* Curtain: a thin rose hem under a green glow that rises up the slope,
               striped by its rays, whose tops turn violet before they fade. */
            float reach = 0.18 + 0.28 * arc.w + 0.10 * rays;
            float body = smoothstep(0.0, 1.5 * aa, rise) * exp(-rise / reach) * smoothstep(reach * 2.6, reach * 1.2, rise);
            float tip = smoothstep(reach * 0.4, reach * 1.6, rise);
            float hem = smoothstep(0.0, aa, rise) * smoothstep(4.0 * aa, 0.5 * aa, rise);

            /* Faint light fades to black quickly (dim colours would only muddy the
               sand); bright light stays bright. */
            float glow = smoothstep(0.06, 0.85, body * (0.60 + 0.70 * rays) * lit);
            float edge = smoothstep(0.06, 0.85, hem * (0.45 + 0.55 * rays) * lit);
            vec3 green = mix(vec3(0.45, 1.00, 0.55), vec3(0.30, 1.00, 0.85), 0.5 * arc.y);
            col = max(mix(green, vec3(0.85, 0.50, 1.00), tip) * glow, vec3(1.00, 0.40, 0.66) * edge);
        }
    }

    /* Stars over the low ground, at random spots, twinkling irregularly. */
    float starFade = 1.0 - smoothstep(0.10, 0.22, e);
    if (starFade > 0.0)
    {
        vec2 cell = floor(fragCoord.xy * (1.0 / 7.0));
        vec4 sh = texture2D(iChannel0, (cell + 0.5) / 256.0);
        if (sh.z >= 0.955)
        {
            vec2 spot = (cell + 0.2 + 0.6 * sh.xy) * 7.0;
            vec2 d = fragCoord.xy - spot;
            float r2 = dot(d, d);
            float twinkle = sin(t * (1.3 + 2.9 * sh.w) + 40.0 * sh.y) * sin(t * (0.37 + 0.8 * sh.x) + 9.0 * sh.w);
            float star = exp(-r2 * (1.0 / 1.3)) * (0.55 + 0.45 * twinkle);
            col += vec3(0.55, 0.75, 1.00) * star * starFade;
        }
    }

    fragColor = vec4(col, 1.0);
}
