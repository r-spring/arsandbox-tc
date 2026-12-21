/***********************************************************************
FlowNoise.fs
Date: 2026-12-21
Flowing streamlines over the sand. Sparks of colour light up for a few
seconds and pour dye into a velocity field; the dye draws streamlines
that bend, pulse and fade. The field runs downhill (so streams gather
in the valleys and thin on the peaks), swirls on slowly turning curl
noise, and follows the water where it flows.
Technique: feedback advection. The layer's previous picture (iChannel3)
is carried one step along the field each frame and fades; new sparks
are added on top. Original code for AR-Sandbox (GPL 2 or later).
***********************************************************************/

/* Smooth value noise from the fixed noise texture: one fetch, four
   independent fields. */
vec4 fnNoise(vec2 x)
{
    vec2 i = floor(x);
    vec2 f = fract(x);
    f = f * f * (3.0 - 2.0 * f);
    return texture2D(iChannel0, (i + f + 0.5) / 256.0);
}

/* Stream function for the swirls: two noise fields blended by a slowly
   turning angle, so the eddies reshape instead of looping. */
float fnPotential(vec2 x, vec2 turn)
{
    vec4 n = fnNoise(x);
    return dot(n.xy, turn);
}

/* Spark colours by height: aqua over the water, mint on the shores,
   rose on the slopes, violet up high. Their dim tails stay clean teals
   and purples rather than browns. */
vec3 fnColour(float h)
{
    vec3 c = mix(vec3(0.25, 0.80, 1.00), vec3(0.55, 1.00, 0.85), smoothstep(0.08, 0.24, h));
    c = mix(c, vec3(1.00, 0.50, 0.75), smoothstep(0.24, 0.38, h));
    c = mix(c, vec3(0.70, 0.45, 1.00), smoothstep(0.38, 0.65, h));
    return c;
}

/* The previous picture read with Catmull-Rom weights (five bilinear taps):
   moving it a fraction of a pixel every frame then hardly blurs it, so the
   streamlines stay fine. */
vec3 fnSharp(vec2 uv)
{
    vec2 res = iResolution.xy;
    vec2 pos = uv * res - 0.5;
    vec2 f = fract(pos);
    vec2 c = floor(pos) + 0.5;
    vec2 w0 = f * (-0.5 + f * (1.0 - 0.5 * f));
    vec2 w1 = 1.0 + f * f * (-2.5 + 1.5 * f);
    vec2 w2 = f * (0.5 + f * (2.0 - 1.5 * f));
    vec2 w3 = f * f * (-0.5 + 0.5 * f);
    vec2 w12 = w1 + w2;
    vec2 m = (c + w2 / w12) / res;
    vec2 lo = (c - 1.0) / res;
    vec2 hi = (c + 2.0) / res;
    float w12w0 = w12.x * w0.y;
    float w0w12 = w0.x * w12.y;
    float w12w12 = w12.x * w12.y;
    float w3w12 = w3.x * w12.y;
    float w12w3 = w12.x * w3.y;
    vec3 r = texture2D(iChannel3, vec2(m.x, lo.y)).rgb * w12w0
           + texture2D(iChannel3, vec2(lo.x, m.y)).rgb * w0w12
           + texture2D(iChannel3, m).rgb * w12w12
           + texture2D(iChannel3, vec2(hi.x, m.y)).rgb * w3w12
           + texture2D(iChannel3, vec2(m.x, hi.y)).rgb * w12w3;
    return r / (w12w0 + w0w12 + w12w12 + w3w12 + w12w3);
}

void mainImage(out vec4 fragColor, in vec2 fragCoord)
{
    vec2 uv = fragCoord.xy / iResolution.xy;
    vec2 px = 1.0 / iResolution.xy;
    float t = iTime;
    float dt = clamp(iTimeDelta, 0.0, 0.1);

    /* Height and slope. The taps sit on texel corners, so each averages
       four of the 8-bit heights. */
    float hR = texture2D(iChannel1, uv + vec2(5.5, 0.5) * px).r;
    float hL = texture2D(iChannel1, uv + vec2(-5.5, 0.5) * px).r;
    float hU = texture2D(iChannel1, uv + vec2(0.5, 5.5) * px).r;
    float hD = texture2D(iChannel1, uv + vec2(0.5, -5.5) * px).r;
    float e = 0.25 * (hR + hL + hU + hD);
    vec2 g = vec2(hR - hL, hU - hD) / 11.0;
    float slope = length(g);

    /* Downhill pull, stronger on steeper sand but bounded. It fades out
       smoothly on flat sand, where the 8-bit heights give the gradient a
       random direction from one pixel to the next (normalising it there
       scratched the streams into ladders). */
    vec2 down = -g / (0.0015 + slope);

    /* Curl of the stream function: swirls without sources or sinks. */
    float ang = t * 0.083 + 1.3 * fnNoise(vec2(t * 0.021, 77.0)).x;
    vec2 turn = vec2(cos(ang), sin(ang));
    vec2 sp = fragCoord.xy / 130.0 + vec2(0.031, -0.023) * t;
    float c0 = fnPotential(sp, turn);
    float cx = fnPotential(sp + vec2(0.3, 0.0), turn);
    float cy = fnPotential(sp + vec2(0.0, 0.3), turn);
    vec2 curl = vec2(cy - c0, c0 - cx) / 0.3;

    /* Water carries the sparks where it flows. */
    vec4 water = texture2D(iChannel2, uv);
    vec2 stream = (water.gb - 0.5) * smoothstep(0.02, 0.08, water.r);

    /* Velocity in pixels per second; its strength breathes slowly. */
    float breath = 0.75 + 0.5 * fnNoise(vec2(t * 0.047, 91.0)).y;
    vec2 v = (down * 30.0 + curl * 48.0) * breath + stream * 240.0;

    /* Last frame's picture, carried along the field and fading. Fading by
       subtraction keeps it bright until it ends, rather than lingering dim.
       Nothing comes in from outside the box. */
    vec2 from = uv - v * dt * px;
    vec3 col = vec3(0.0);
    if (from.x >= 0.0 && from.x <= 1.0 && from.y >= 0.0 && from.y <= 1.0)
    {
        col = max(fnSharp(from) * exp(-dt * 0.125) - vec3(dt * 0.16), vec3(0.0));
    }

    /* New sparks: sparse specks of fine noise that drift slowly and stay
       lit for a few seconds, pulsing, so brighter beads run down each
       streamline. Fewer on the peaks, none at the box walls. */
    float rim = min(min(uv.x, 1.0 - uv.x), min(uv.y, 1.0 - uv.y));
    if (rim > 0.06)
    {
        vec4 s = fnNoise(fragCoord.xy * 0.2 + vec2(0.19, -0.13) * t);
        if (s.x > 0.86)
        {
            float flare = fnNoise(fragCoord.xy * (1.0 / 70.0) + vec2(-0.09, 0.07) * t + 23.0).z;
            if (flare > 0.40)
            {
                /* Slow pulses, so the beads stay well apart even on slow streams. */
                float flicker = smoothstep(0.30, 0.80, fnNoise(vec2(t * 0.55 + s.z * 30.0, s.w * 90.0)).x);
                float spark = smoothstep(0.86, 0.96, s.x) * smoothstep(0.40, 0.72, flare);
                spark *= (0.5 + 0.5 * flicker) * smoothstep(0.06, 0.12, rim) * (1.0 - 0.6 * smoothstep(0.30, 0.55, e));
                vec3 hue = fnColour(e + (s.y - 0.5) * 0.08 + (flare - 0.5) * 0.14);
                col = max(col, hue * spark);
            }
        }
    }

    fragColor = vec4(col, 1.0);
}
