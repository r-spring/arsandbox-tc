/***********************************************************************
Hearts.fs
Date: 2026-12-21
Four-fist celebration: a warm heart beats where the gesture happened
(iMouse) with a lub-dub whose pace and strength wander like a real
pulse. Each beat sends a soft blush outward, bent by the sand, and
blooms a small heart that drifts off on a wandering breeze, swells,
sways and fades; their warmth trails behind and runs down into the low
ground.
This code is original for AR Sandbox TC, under the GNU General Public
License, version 2 or later.
***********************************************************************/

/* Smooth value noise from the noise texture: one fetch, four independent channels. */
vec4 htNoise4(vec2 p)
{
    vec2 i = floor(p);
    vec2 f = fract(p);
    f = f * f * (3.0 - 2.0 * f);
    return texture(iChannel0, (i + f + 0.5) / 256.0);
}

/* Signed distance-like value of a heart about two units wide, centred on the origin: a circle
   bent by the square root of |x|, which dents the top and draws the bottom to a soft point. */
float htHeart(vec2 p)
{
    p.x = abs(p.x);
    p.y = p.y * 1.12 - 0.62 * sqrt(p.x + 0.015) + 0.30;
    return length(p) - 0.95;
}

/* The pulse: a quick lub and a softer dub, each a fast rise and slower fall. */
float htBump(float x, float w)
{
    x = max(x, 0.0) / w;
    return x * exp(1.0 - x);
}

void mainImage(out vec4 fragColor, in vec2 fragCoord)
{
    vec2 res = max(iResolution.xy, vec2(1.0));
    vec2 uv = fragCoord.xy / res;
    vec2 mouse = iMouse.xy;
    if(length(mouse) < 1.0)
        mouse = 0.5 * res;
    vec2 p = (fragCoord.xy - mouse) / res.y;
    float t = iTime;

    /* The sand: valleys glow warmer, and the trails run downhill. */
    float e = texture(iChannel1, uv).r;
    vec2 o = 6.0 / res;
    vec2 g = vec2(texture(iChannel1, uv + vec2(o.x, 0.0)).r - texture(iChannel1, uv - vec2(o.x, 0.0)).r,
                  texture(iChannel1, uv + vec2(0.0, o.y)).r - texture(iChannel1, uv - vec2(0.0, o.y)).r);

    /* A pulse near 70 a minute whose pace drifts: the phase is time plus slow noise, so it never ticks. */
    vec4 slow = htNoise4(vec2(t * 0.11, 3.5));
    float phase = t * 1.15 + 0.9 * slow.r + 0.45 * htNoise4(vec2(t * 0.37, 9.5)).g;
    float beat = floor(phase);
    float f = phase - beat;
    vec4 bh = texture(iChannel0, (vec2(mod(beat, 256.0), 101.0) + 0.5) / 256.0);
    float pulse = (0.75 + 0.4 * bh.r) * (htBump(f, 0.045) + (0.45 + 0.3 * bh.g) * htBump(f - 0.17, 0.06));
    float breath = slow.g;

    /* The great heart: drifts a little round the gesture point, tilts, and swells on each beat. */
    vec2 wander = (htNoise4(vec2(t * 0.23, 17.5)).rg - 0.5) * 0.03;
    float tilt = (slow.b - 0.5) * 0.25;
    float size = 0.15 * (1.0 + 0.11 * pulse + 0.05 * breath);
    float ct = cos(tilt), st = sin(tilt);
    vec2 q = mat2(ct, st, -st, ct) * (p - wander) / size;
    vec2 m = (htNoise4(q * 1.3 + t * 0.35).rg - 0.5) * 0.12; // a living, uneven membrane
    float d = htHeart(q + m) * size;

    vec4 mn = htNoise4(q * 1.7 - t * 0.21 + 30.0);
    float rimW = (0.00010 + 0.00012 * pulse) * (0.6 + 0.9 * mn.r);
    float rim = exp(-d * d / rimW) * (0.65 + 0.7 * mn.g);
    float inside = smoothstep(0.015, -0.06, d);
    float heartLight = exp(-length(q - vec2(0.0, 0.15)) * 1.6);
    float halo = exp(-max(d, 0.0) * 10.0) * (0.15 + 0.55 * pulse);
    vec3 col = mix(vec3(1.0, 0.10, 0.28), vec3(1.0, 0.45, 0.30), mn.b) * rim * (0.75 + 0.6 * pulse);
    col += mix(vec3(0.22, 0.015, 0.06), vec3(1.0, 0.30, 0.32), heartLight * (0.25 + 0.75 * pulse)) * inside * (0.35 + 0.65 * pulse);
    col += vec3(1.0, 0.75, 0.45) * inside * heartLight * heartLight * pulse * 0.35;
    col += vec3(0.40, 0.04, 0.12) * halo;

    /* One soft blush per beat, swelling outward and dying away; higher sand holds it back. */
    float ripScale = 1.0 + f * (4.2 - 2.0 * e);
    float rd = htHeart(q / ripScale + m * 0.8) * size * ripScale;
    float ripple = exp(-rd * rd / (0.0003 + 0.005 * f)) * (1.0 - f) * (1.0 - f) * smoothstep(0.0, 0.08, f) * (0.6 + 0.4 * bh.r);
    col += vec3(1.0, 0.28, 0.40) * ripple * 0.75;

    /* Small hearts: one blooms each beat and lives six beats, drifting off on a wandering breeze. */
    for(int i = 0; i < 6; ++i)
    {
        float k = beat - mod(beat - float(i), 6.0);
        float age = (phase - k) / 6.0;
        vec4 s = texture(iChannel0, (vec2(mod(k * 7.0, 256.0), 53.0) + 0.5) / 256.0);
        float ang = s.r * 6.2831853;
        vec2 dir = vec2(cos(ang), sin(ang));
        float travel = 0.58 * (1.0 - (1.0 - age) * (1.0 - age)) * (0.7 + 0.5 * s.g);
        vec2 sway = (htNoise4(vec2(age * 2.2 + s.b * 40.0, s.a * 40.0 + 70.0)).rg - 0.5) * 0.22 * age;
        vec2 c = dir * (0.10 + travel) + sway;
        float hs = mix(0.018, 0.055 + 0.03 * s.b, smoothstep(0.0, 0.45, age)) * (1.0 + 0.06 * pulse);
        vec2 dpc = p - c;
        float reach = hs * 1.6 + 0.06;
        if(dot(dpc, dpc) > reach * reach)
            continue; // out of this heart's reach, glow included: most of the picture skips the work
        float ht = (s.a - 0.5) * 0.7 + 0.35 * sin(age * 6.0 + s.g * 6.0);
        float cht = cos(ht), sht = sin(ht);
        vec2 hq = mat2(cht, sht, -sht, cht) * dpc / hs;
        float hd = htHeart(hq) * hs;
        /* Fading out, a heart dissolves into soft fragments that stay bright, not a grey ghost. */
        float fade = smoothstep(0.45, 1.0, age);
        float crumble = smoothstep(fade - 0.12, fade + 0.12, htNoise4(hq * 1.6 + s.rg * 50.0).b);
        float life = smoothstep(0.0, 0.08, age) * crumble * (1.0 - 0.4 * fade);
        vec3 tint = mix(vec3(1.0, 0.18, 0.40), vec3(1.0, 0.50, 0.32), s.g);
        tint = mix(tint, vec3(0.95, 0.20, 0.75), s.b * s.b);
        float body = smoothstep(0.004, -0.006, hd);
        float glow = exp(-max(hd, 0.0) * 60.0);
        col += tint * (body * (0.35 + 0.35 * smoothstep(-0.03, 0.0, hd)) + glow * 0.25) * life;
    }

    /* Warm trails: last picture, carried downhill and on a slow breeze, fading; never stuck on (8-bit). */
    vec2 breeze = (htNoise4(uv * 3.0 + t * 0.05).ba - 0.5) * 2.0;
    vec2 drift = (-g * 3.0 + breeze * 0.6) / res * 60.0 * iTimeDelta;
    vec3 prev = texture(iChannel3, clamp(uv - drift, 0.0, 1.0)).rgb;
    float keep = exp2(iTimeDelta * (60.0 * -0.06642736));
    vec3 carry = max(prev * keep - 0.004, 0.0) * vec3(1.0, 0.82, 0.86);
    col *= 0.85 + 0.35 * smoothstep(0.5, 0.1, e);
    col = max(col, carry);

    fragColor = vec4(min(col, vec3(1.0)), 1.0);
}
