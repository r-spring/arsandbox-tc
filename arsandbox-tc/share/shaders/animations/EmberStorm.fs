/***********************************************************************
EmberStorm.fs
Date: 2026-07-09
Firestorm embers ignite on peaks, drift through feedback, and smolder in low crevices.
Original-code note: written from scratch for the AR-Sandbox Shadertoy adapter.
***********************************************************************/

float esHash(vec2 p)
{
    return fract(sin(dot(p, vec2(127.1, 311.7))) * 43758.5453);
}

float esNoise(vec2 p)
{
    vec2 i = floor(p);
    vec2 f = fract(p);
    vec2 u = f * f * (3.0 - 2.0 * f);
    return mix(mix(esHash(i), esHash(i + vec2(1.0, 0.0)), u.x),
               mix(esHash(i + vec2(0.0, 1.0)), esHash(i + vec2(1.0, 1.0)), u.x),
               u.y);
}

float esFbm(vec2 p)
{
    float v = 0.0;
    float a = 0.5;
    mat2 m = mat2(1.57, 1.04, -1.04, 1.57);

    for(int i = 0; i < 4; ++i)
    {
        v += a * esNoise(p);
        p = m * p + vec2(2.7, 5.1);
        a *= 0.5;
    }

    return v;
}

vec3 esFirePalette(float x)
{
    vec3 coal = vec3(0.0, 0.0, 0.0);
    vec3 red = vec3(0.42, 0.035, 0.0);
    vec3 orange = vec3(1.0, 0.30, 0.025);
    vec3 gold = vec3(1.0, 0.68, 0.10);
    vec3 whiteHot = vec3(1.0, 0.93, 0.62);

    vec3 col = mix(coal, red, smoothstep(0.00, 0.30, x));
    col = mix(col, orange, smoothstep(0.24, 0.62, x));
    col = mix(col, gold, smoothstep(0.55, 0.86, x));
    col = mix(col, whiteHot, smoothstep(0.86, 1.00, x));
    return col;
}

void mainImage(out vec4 fragColor, in vec2 fragCoord)
{
    vec2 uv = fragCoord.xy / iResolution.xy;
    vec2 p = (2.0 * fragCoord.xy - iResolution.xy) / iResolution.y;
    vec2 texel = 1.0 / iResolution.xy;

    float elev = texture2D(iChannel1, uv).r;
    float water = texture2D(iChannel2, uv).r;
    float ridge = smoothstep(0.58, 0.88, elev);
    float low = 1.0 - smoothstep(0.18, 0.52, elev);

    float windWobble = esFbm(vec2(iTime * 0.16, elev * 3.7));
    vec2 wind = texel * vec2(mix(-1.45, 1.45, windWobble), 2.15 + ridge * 1.55);
    vec3 prev = texture2D(iChannel3, uv + wind).rgb;
    vec3 carry = max(prev * 0.94 - vec3(0.006, 0.003, 0.001), vec3(0.0));
    carry *= mix(0.985, 0.72, smoothstep(0.34, 0.08, elev));
    carry *= 1.0 - smoothstep(0.01, 0.09, water) * 0.75;

    vec2 cell = floor(uv * vec2(92.0, 68.0));
    vec2 local = fract(uv * vec2(92.0, 68.0)) - 0.5;
    float seed = esHash(cell);
    float gate = step(0.972, seed + ridge * 0.036);
    float twinkle = smoothstep(0.80, 1.0, sin(iTime * (5.5 + seed * 5.0) + seed * 18.0) * 0.5 + 0.5);
    float sparkCore = exp(-dot(local, local) * 70.0);
    float sparks = gate * twinkle * sparkCore * ridge * (1.0 - smoothstep(0.0, 0.07, water));

    float creviceNoise = texture2D(iChannel0, uv * 2.0 + vec2(iTime * 0.012, -iTime * 0.009)).r;
    float cracks = smoothstep(0.66, 0.93, esFbm(p * 2.2 + vec2(0.0, iTime * 0.035)));
    float smolder = low * (0.16 + 0.24 * creviceNoise) * cracks;
    smolder *= 1.0 - smoothstep(0.0, 0.05, water);

    float emberTrail = smoothstep(0.48, 0.86, ridge + esFbm(p * 1.4 + vec2(iTime * 0.04, 0.0)) * 0.42);
    float fresh = smolder * 0.42 + sparks * 1.35 + emberTrail * ridge * 0.045;
    vec3 emission = esFirePalette(clamp(fresh, 0.0, 1.0)) * fresh;
    emission += vec3(1.0, 0.50, 0.08) * sparks * 1.15;

    vec3 col = max(emission, carry);
    col = min(col, vec3(1.00, 0.82, 0.46));
    fragColor = vec4(col, 1.0);
}
