/***********************************************************************
MercuryFlow.fs
Date: 2026-12-21
The water turns to liquid mercury: a chrome surface that mirrors a dim
room, with a bright sky whose edge rolls across the swells, a hot lamp
and a faint violet fill. The swells are carried by the water's flow
and folded by slower noise; the meniscus rolls up at every shore and
breaks into beads. Highlights leave short trails as they slide. Built
for the "screen" blend: the dark of the mirror lets the sand through.
Original code for AR-Sandbox (GPL 2 or later).
***********************************************************************/

/* Smooth value noise from the fixed noise texture: one fetch, four
   independent fields. */
vec4 mfNoise(vec2 x)
{
    vec2 i = floor(x);
    vec2 f = fract(x);
    f = f * f * (3.0 - 2.0 * f);
    return texture2D(iChannel0, (i + f + 0.5) / 256.0);
}

/* Surface height from the water depth: it rolls up at the shore and is
   level a little way in, as a heavy liquid's meniscus is. Saturating early
   also hides the water simulation's own fine ripples. */
float mfLevel(float depth)
{
    return smoothstep(0.006, 0.03, depth);
}

/* Height of the swells: a broad layer carried by the flow (two phases half
   a cycle apart, weighted by wa, hide each restart) and a finer layer
   drifting the other way. */
float mfSwell(vec2 q, vec2 ca, vec2 cb, float wa, vec2 drift)
{
    float broad = mix(mfNoise(q - cb + drift + vec2(31.7, 17.9)).x, mfNoise(q - ca + drift).x, wa);
    float fine = mfNoise(q * 2.3 - drift * 1.7 + 61.0).y;
    return broad + 0.3 * fine;
}

void mainImage(out vec4 fragColor, in vec2 fragCoord)
{
    vec2 uv = fragCoord.xy / iResolution.xy;
    vec2 p = (2.0 * fragCoord.xy - iResolution.xy) / iResolution.y;
    vec2 px = 1.0 / iResolution.xy;
    float t = iTime;
    float dt = clamp(iTimeDelta, 0.0, 0.1);

    /* Water: depth and flow from four taps on texel corners (each averages
       four cells); the spread of the depth gives the meniscus slope. */
    vec4 wR = texture2D(iChannel2, uv + vec2(5.5, 0.5) * px);
    vec4 wL = texture2D(iChannel2, uv + vec2(-4.5, 0.5) * px);
    vec4 wU = texture2D(iChannel2, uv + vec2(0.5, 5.5) * px);
    vec4 wD = texture2D(iChannel2, uv + vec2(0.5, -4.5) * px);
    vec4 water = 0.25 * (wR + wL + wU + wD);
    float depth = water.r;
    float rim = min(min(uv.x, 1.0 - uv.x), min(uv.y, 1.0 - uv.y));
    float rimFade = smoothstep(0.04, 0.09, rim);
    if (rimFade <= 0.0)
    {
        fragColor = vec4(0.0, 0.0, 0.0, 1.0);
        return;
    }

    /* Beaded shore: the wet edge wanders with fine noise. Films thinner than
       about 0.015 (the simulation's streaky residue) stay sand, and nothing
       shows against the box walls. */
    float beads = mfNoise(fragCoord.xy * (1.0 / 9.0) + vec2(-0.13, 0.11) * t + 101.0).x;
    float wet = smoothstep(0.35, 0.65, depth * 25.0 + (beads - 0.5) * 0.7) * rimFade;
    if (wet <= 0.0)
    {
        fragColor = vec4(0.0, 0.0, 0.0, 1.0);
        return;
    }

    /* Still water reads as +-1/255 of flow: ignore that, or it scratches
       the surface with stripes. */
    vec2 flow = water.gb - 0.5;
    flow = sign(flow) * max(abs(flow) - 0.006, 0.0);
    vec2 menisc = vec2(mfLevel(wR.r) - mfLevel(wL.r), mfLevel(wU.r) - mfLevel(wD.r)) * 0.4;

    /* The swells, on a domain that itself drifts and folds; their slope by
       finite differences, so every bulge has a lit and a shaded side. */
    vec4 warp = mfNoise(p * 1.1 + vec2(0.017, -0.013) * t + 5.0);
    vec2 q = p * 2.0 + (warp.xy - 0.5) * 1.8;
    float ph = t * 0.21 + warp.z;
    float a = fract(ph);
    float b = fract(ph + 0.5);
    float wa = 1.0 - abs(2.0 * a - 1.0);
    vec2 carry = flow * (7.0 / 0.21);
    vec2 ca = carry * a;
    vec2 cb = carry * b;
    vec2 drift = vec2(0.07, 0.04) * t;
    float h0 = mfSwell(q, ca, cb, wa, drift);
    float hx = mfSwell(q + vec2(0.04, 0.0), ca, cb, wa, drift);
    float hy = mfSwell(q + vec2(0.0, 0.04), ca, cb, wa, drift);
    vec2 grad = vec2(hx - h0, hy - h0) * 25.0;
    grad *= inversesqrt(wa * wa + (1.0 - wa) * (1.0 - wa));

    /* The swell strength breathes; faster water is choppier. */
    float swell = 0.55 + 0.65 * warp.w + 3.0 * length(flow);
    vec2 s = grad * 0.30 * swell + menisc;

    /* The mirrored room: a dark floor; a silver sky, brightest at its edge
       and warmer to one side; a hot lamp; a soft violet fill; a cyan glint
       on the steepest faces. Analytical AA avoids fwidth in non-uniform wet branch. */
    vec2 win = normalize(vec2(-0.55, 0.85));
    float k = dot(s, win);
    float side = dot(s, vec2(win.y, -win.x));
    float aa = 0.006 + 0.006 * swell + 0.12 * length(menisc);
    vec3 floorCol = vec3(0.02, 0.03, 0.07) + vec3(0.08, 0.09, 0.13) * smoothstep(-0.30, 0.10, k);
    vec3 sky = mix(vec3(0.62, 0.70, 0.84), vec3(0.80, 0.76, 0.70), smoothstep(-0.25, 0.25, side));
    sky *= 0.48 + 0.72 * exp(-max(k - 0.10, 0.0) * (1.0 / 0.045)) - 0.18 * smoothstep(0.20, 0.50, k);
    vec3 env = mix(floorCol, sky, smoothstep(0.10 - aa, 0.10 + aa, k));
    vec2 lamp = s - vec2(-0.20, 0.30);
    env += vec3(1.00, 0.95, 0.86) * smoothstep(0.006, 0.002, dot(lamp, lamp));
    vec2 fill = s - vec2(0.30, -0.22);
    env += vec3(0.30, 0.16, 0.58) * exp(-dot(fill, fill) * (1.0 / 0.012));
    env += vec3(0.10, 0.50, 0.60) * smoothstep(0.40, 0.62, length(s)) * 0.4;

    vec3 col = env * wet;

    /* Short trails: last frame's picture, carried by the flow and faded. */
    vec3 prev = texture2D(iChannel3, uv - flow * 6.0 * px).rgb;
    col = max(col, prev * wet * exp(-dt * (1.0 / 0.12)) - vec3(dt * 0.1));

    col = min(col, vec3(0.92, 0.96, 1.0));
    fragColor = vec4(col, 1.0);
}
