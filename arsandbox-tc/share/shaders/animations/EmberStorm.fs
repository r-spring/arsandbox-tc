/***********************************************************************
EmberStorm.fs
Date: 2026-12-21
Embers flare up on the high ground, ride a gusting, swirling wind that
bends round the hills and drains into the valleys, and cool from gold to
red as they go; coal beds smoulder in the hollows. Water quenches both.
Original-code note: written from scratch for AR Sandbox TC; GNU GPL v2 or
later.
***********************************************************************/

/* Four independent smooth noises in one fetch: iChannel0 holds a random value per texel and channel. */
vec4 esNoise(vec2 p)
{
    vec2 i = floor(p);
    vec2 f = fract(p);
    f = f * f * (3.0 - 2.0 * f);
    return texture2D(iChannel0, (i + f + 0.5) / 256.0);
}

/* Wind with no sources or sinks: the curl of a noise that morphs between its four fields by the weights w. */
vec2 esCurl(vec2 q, vec4 w)
{
    const float h = 0.05;
    float n = dot(esNoise(q + vec2(0.0, h)), w);
    float s = dot(esNoise(q - vec2(0.0, h)), w);
    float e = dot(esNoise(q + vec2(h, 0.0)), w);
    float o = dot(esNoise(q - vec2(h, 0.0)), w);
    return vec2(n - s, o - e) / (2.0 * h);
}

void mainImage(out vec4 fragColor, in vec2 fragCoord)
{
    vec2 res = iResolution.xy;
    vec2 uv = fragCoord / res;
    vec2 p = (fragCoord - 0.5 * res) / res.y;
    float t = iTime;
    float dt = clamp(iTimeDelta, 0.0, 0.1);
    float k = dt * 30.0; // frames' worth of cooling at 30 frames a second

    /* The sand over 14 px either side (its heights are 8-bit, so nearer samples only see terraces):
       slope, and how hollow (> 0, valleys) or crested (< 0, ridges) it is. */
    vec2 d = 14.0 / res;
    float e = texture2D(iChannel1, uv).r;
    float ex1 = texture2D(iChannel1, uv + vec2(d.x, 0.0)).r;
    float ex0 = texture2D(iChannel1, uv - vec2(d.x, 0.0)).r;
    float ey1 = texture2D(iChannel1, uv + vec2(0.0, d.y)).r;
    float ey0 = texture2D(iChannel1, uv - vec2(0.0, d.y)).r;
    vec2 grad = vec2(ex1 - ex0, ey1 - ey0) * (res.y / 28.0);
    float hollow = (ex1 + ex0 + ey1 + ey0) * 0.25 - e;
    float slope = length(grad);

    /* Water: depth in red, flow in green and blue around 0.5. Dry sand reads up to about 0.07 deep (the depth
       is the difference of two grids), so wet starts above that. */
    vec4 wat = texture2D(iChannel2, uv);
    float wet = smoothstep(0.08, 0.25, wat.r);
    vec2 flow = (wat.gb - 0.5) * wet;

    /* Wind: a slowly veering prevailing wind, plus curl noise at two scales morphing on unrelated clocks,
       gusting in broad bands that sweep across the box. */
    float veer = 0.8 + 0.9 * sin(t * 0.047) + 0.5 * sin(t * 0.083 + 1.3);
    vec4 w1 = vec4(cos(t * 0.23), sin(t * 0.23), cos(t * 0.17 + 1.0), sin(t * 0.17 + 1.0)) * 0.7;
    vec4 w2 = vec4(cos(t * 0.41 + 2.0), sin(t * 0.41 + 2.0), cos(t * 0.53), sin(t * 0.53)) * 0.7;
    vec2 wind = vec2(cos(veer), sin(veer)) * 0.035;
    wind += esCurl(p * 1.6 + vec2(t * 0.021, -t * 0.013), w1) * 0.040;
    wind += esCurl(p * 3.7 + vec2(-t * 0.034, t * 0.027) + 9.0, w2) * 0.016;
    float gust = smoothstep(0.30, 0.80, esNoise(p * 0.8 + vec2(t * 0.05, t * 0.031) + 40.0).a);
    wind *= 0.6 + 0.9 * gust;

    /* The sand steers it: round the hills along the contours, and down into the valleys. */
    vec2 n = grad / (slope + 0.6);
    vec2 vel = wind + vec2(-n.y, n.x) * 0.030 - n * 0.030 + flow * 0.25;

    /* Last frame's embers, carried by the wind; each colour fades at its own rate, so they cool from
       gold through orange to deep red before going out. Water puts them out. */
    vec3 prev = texture2D(iChannel3, uv - vel * dt * vec2(res.y / res.x, 1.0)).rgb;
    vec3 carry = prev * exp2(k * vec3(-0.04394335, -0.20091269, -0.51457317)) - (3.5 / 255.0) * k;
    carry = max(carry, vec3(0.0)) * (1.0 - wet);

    /* Fuel: high ground and crests burn, hollows smoulder; the walls of a dig are too steep to hold either.
       Patches flare up and die down over tens of seconds, each region on its own beat. */
    float high = smoothstep(0.14, 0.45, e);
    float crest = smoothstep(0.004, 0.02, -hollow);
    float bed = smoothstep(0.004, 0.016, hollow) + 0.35 * smoothstep(0.30, 0.14, e) * smoothstep(0.02, 0.12, e);
    float fuel = max(high * (0.7 + 0.3 * crest), min(bed, 1.0) * 0.8) * (1.0 - smoothstep(1.5, 4.0, slope));
    vec4 wb = vec4(cos(t * 0.11), sin(t * 0.11), cos(t * 0.07 + 2.0), sin(t * 0.07 + 2.0));
    float glowing = smoothstep(-0.18, 0.16, dot(esNoise(p * 1.4 + 23.0) - 0.5, wb));
    float heat = fuel * glowing * (0.6 + 0.4 * gust) * (1.0 - wet);

    vec3 coalCol = vec3(0.0);
    vec3 sparkCol = vec3(0.0);
    if (heat > 0.0)
    {
        /* Glowing cracks in the ash: a level line of noise nudged by the wind, each stretch flickering. */
        vec2 cq = p * 5.5 + wind * 5.0;
        vec4 c1 = esNoise(cq + 3.0);
        vec4 c2 = esNoise(cq * 2.3 + 17.0);
        float cv = c1.r + 0.45 * c2.g;
        /* Widths in the noise's own units, about 1.5 to 3 px here (fwidth of this warped noise would speckle). */
        float dc = cv - 0.72;
        float crack = exp(-abs(dc) * (1.0 / 0.06));
        float z = dc * 25.0;
        float core = exp(-z * z);
        float flicker = 0.65 + 0.35 * sin(t * 1.9 + c1.b * 6.2832) * sin(t * 1.13 + c2.a * 6.2832);
        float coal = heat * flicker;
        coalCol = vec3(1.0, 0.16, 0.0) * crack * coal * 0.9 + vec3(1.0, 0.55, 0.10) * core * min(coal * 1.6, 1.0);

        /* Sparks: peaks of a noise that slides and morphs, born along the cracks, so each flares once and is
           carried off by the wind. */
        vec4 sn = esNoise(fragCoord * 0.2 + vec2(t * 1.3, -t * 0.9));
        vec4 ws = vec4(cos(t * 2.9), sin(t * 2.9), cos(t * 4.3 + 1.7), sin(t * 4.3 + 1.7));
        float flare = dot(sn - 0.5, ws);
        float spark = smoothstep(0.38, 0.54, flare + 0.12 * crack) * min(heat * 1.5, 1.0) * (0.4 + 0.6 * crack);
        sparkCol = mix(vec3(1.0, 0.45, 0.06), vec3(1.0, 0.85, 0.50), spark) * min(spark * 3.0, 1.0);
    }

    /* Embers reaching the water's edge hiss into pale steam (keyed on warmth, which steam lacks, so it
       does not feed itself). */
    vec3 steam = vec3(0.40, 0.44, 0.50) * smoothstep(0.05, 0.4, prev.r - prev.b) * wet * (1.0 - wet) * 4.0;

    vec3 col = max(carry, max(sparkCol, coalCol)) + steam;
    fragColor = vec4(min(col, vec3(1.0)), 1.0);
}
