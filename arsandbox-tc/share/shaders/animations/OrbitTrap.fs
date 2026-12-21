/***********************************************************************
OrbitTrap.fs
Date: 2026-12-21
An orbit-trap fractal that grows over the sand like a living web: each
point's orbit under a fold, an inversion and a small turn is watched for
passes near a breathing ring and a wandering point, which light pink
filaments and gold blooms. The map's shift and turn wander on their own
slow clocks and the plane is warped by drifting noise, so the tendrils
curl, regrow and retract rather than drift as rigid shapes. Height
nudges the map, the slope bends it, and the web gathers in the low
ground and thins on the peaks. Filaments finer than a pixel fade out
instead of aliasing into moire.
Technique note: orbit traps as described in Inigo Quilez's published
articles; this code is an original AR Sandbox TC implementation, under
the GNU General Public License, version 2 or later.
***********************************************************************/

/* Smooth value noise from the noise texture: one fetch, four independent channels. */
vec4 otNoise4(vec2 p)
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
    vec4 s1 = otNoise4(vec2(t * 0.061, 2.5));
    vec4 s2 = otNoise4(vec2(t * 0.023, 8.5));

    /* The plane breathes, turns unevenly, is warped by drifting noise and bent down the slope
       (saturated, so the box's steep walls cannot fling it about). */
    float turn = t * 0.02 + 2.5 * s2.r;
    float ct = cos(turn), st = sin(turn);
    mat2 r = mat2(ct, st, -st, ct);
    float zoom = 0.70 + 0.18 * s1.g + 0.20 * e;
    vec2 w = otNoise4(p * 0.8 + vec2(t * 0.045, -t * 0.033)).rg - 0.5;
    float gl = length(g);
    vec2 z = r * p * zoom + w * 0.25 - g / (0.02 + gl) * min(gl, 0.03) * 4.0;
    float span = zoom * 2.0 / iResolution.y; // one pixel, measured in the orbit's plane

    /* Fold into one quadrant, invert in the unit circle, turn a little and shift: the shift and the
       turn wander, and height nudges the shift, so the web regrows differently over the sand. */
    vec2 c = vec2(-0.80, -0.56) + 0.16 * (vec2(s2.g, s1.b) - 0.5) + vec2(0.05, -0.08) * e;
    float spin = 0.22 + 0.22 * s2.b;
    float cs = cos(spin), ss = sin(spin);
    mat2 sr = mat2(cs, ss, -ss, cs);

    /* Traps: a breathing ring and a wandering point. Each pass of the orbit near one lights a curve;
       a curve thinner than about a pixel fades out, so nothing aliases. */
    float ringR = 0.55 + 0.30 * s2.a;
    vec2 trapP = vec2(0.35, 0.25) + 0.5 * (vec2(s1.a, s2.r) - 0.5);
    float pinkPhase = 5.0 * s1.r + e * 4.0;
    float goldPhase = 4.0 * s2.r;
    vec3 col = vec3(0.0);
    float wgt = 1.0;
    for(int i = 0; i < 8; ++i)
    {
        float m = max(dot(z, z), 1.0e-4);
        z = sr * (abs(z) / m) + c;
        span /= m;
        float ringFade = smoothstep(0.07, 0.02, span);
        float pointFade = smoothstep(0.20, 0.06, span);
        if (ringFade > 0.0 || pointFade > 0.0)
        {
            float fi = float(i);
            vec3 add = vec3(0.0);
            if (ringFade > 0.0)
            {
                float ring = exp(-26.0 * abs(length(z) - ringR)) * ringFade;
                vec3 pink = mix(vec3(1.0, 0.12, 0.55), vec3(0.72, 0.20, 1.0), 0.5 + 0.5 * sin(fi * 0.9 + pinkPhase));
                add += pink * ring * 0.9;
            }
            if (pointFade > 0.0)
            {
                float point = exp(-7.0 * length(z - trapP)) * pointFade;
                vec3 gold = mix(vec3(1.0, 0.48, 0.06), vec3(1.0, 0.84, 0.40), 0.5 + 0.5 * sin(fi * 1.3 + goldPhase));
                add += gold * point * point * 1.6;
            }
            col += add * wgt;
        }
        wgt *= 0.74;
    }

    /* The web gathers in patches that wax and wane, more in the low ground, thinner on the peaks. */
    vec4 pn = otNoise4(p * 1.1 + vec2(-t * 0.021, t * 0.017) + w * 0.8);
    col *= 0.12 + 0.88 * smoothstep(0.25, 0.70, pn.b + 0.5 * (0.32 - e) + 0.15 * s1.g);
    col = col / (1.0 + 0.3 * col); // soft shoulder: crowded filaments glow, never clip flat

    fragColor = vec4(col, 1.0);
}
