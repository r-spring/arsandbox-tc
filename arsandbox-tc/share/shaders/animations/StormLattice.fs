/***********************************************************************
StormLattice.fs
Date: 2026-07-09
Electric filaments crawl terrain ridges and leave blue-violet feedback scars.
Original-code note: written from scratch for the AR-Sandbox Shadertoy adapter.
***********************************************************************/

float slHash(vec2 p)
{
    return fract(sin(dot(p, vec2(269.5, 183.3))) * 43897.127);
}

float slNoise(vec2 p)
{
    vec2 i = floor(p);
    vec2 f = fract(p);
    vec2 u = f * f * (3.0 - 2.0 * f);
    return mix(mix(slHash(i), slHash(i + vec2(1.0, 0.0)), u.x),
               mix(slHash(i + vec2(0.0, 1.0)), slHash(i + vec2(1.0, 1.0)), u.x),
               u.y);
}

float slFbm(vec2 p)
{
    float v = 0.0;
    float a = 0.5;
    mat2 m = mat2(1.48, 1.21, -1.21, 1.48);

    for(int i = 0; i < 4; ++i)
    {
        v += a * slNoise(p);
        p = m * p + vec2(4.3, 1.9);
        a *= 0.5;
    }

    return v;
}

float slRidgeField(vec2 p, vec2 slope, float elev)
{
    vec2 warp = vec2(slFbm(p * 1.8 + vec2(iTime * 0.07, 2.0)),
                     slFbm(p * 1.8 + vec2(-3.0, iTime * 0.05))) - 0.5;
    vec2 q = p * 6.2 + warp * 2.6 + slope * 95.0;
    float a = sin(q.x * 1.25 + q.y * 0.82 + elev * 7.5);
    float b = sin(q.x * -0.72 + q.y * 1.58 + slFbm(q * 0.22) * 4.0);
    return a * 0.62 + b * 0.38;
}

void mainImage(out vec4 fragColor, in vec2 fragCoord)
{
    vec2 uv = fragCoord.xy / iResolution.xy;
    vec2 p = (2.0 * fragCoord.xy - iResolution.xy) / iResolution.y;
    vec2 texel = 1.0 / iResolution.xy;

    float elev = texture2D(iChannel1, uv).r;
    float ex = texture2D(iChannel1, uv + vec2(texel.x * 2.0, 0.0)).r;
    float ey = texture2D(iChannel1, uv + vec2(0.0, texel.y * 2.0)).r;
    vec4 waterTex = texture2D(iChannel2, uv);
    float water = waterTex.r;
    vec2 flow = waterTex.gb - 0.5;
    vec2 slope = vec2(ex - elev, ey - elev);
    float slopeMag = length(slope);

    float high = smoothstep(0.50, 0.86, elev);
    float wetDrag = mix(1.0, 0.42, smoothstep(0.035, 0.18, water));
    float shoreCharge = smoothstep(0.006, 0.034, water) * (1.0 - smoothstep(0.044, 0.115, water));
    float ridgeZone = smoothstep(0.006, 0.060, slopeMag) * high * (wetDrag + shoreCharge * 0.55);
    float field = slRidgeField(p, slope, elev);
    float filament = (1.0 - smoothstep(0.010, 0.060, abs(field))) * ridgeZone;

    float flashCell = floor(iTime * 4.0);
    float flashHash = slHash(vec2(flashCell, floor(elev * 9.0)));
    float strobe = step(0.48, flashHash) * smoothstep(0.15, 0.95, sin(iTime * 24.0 + flashHash * 20.0) * 0.5 + 0.5);
    float branch = smoothstep(0.58, 0.86, slNoise(p * 22.0 + flashCell));
    float strike = filament * strobe * (0.72 + 0.55 * branch);

    vec2 scarDrift = texel * vec2(0.25 * sin(iTime * 1.7 + elev * 11.0), 0.18) - flow * texel * 2.5;
    vec3 prev = texture2D(iChannel3, uv + scarDrift).rgb;
    vec3 violetMemory = prev * vec3(0.72, 0.56, 1.0) * 0.90;
    violetMemory = max(violetMemory - vec3(0.0015, 0.0020, 0.0010), vec3(0.0));

    float shimmer = ridgeZone * (0.035 + 0.045 * slNoise(p * 15.0 + vec2(0.0, iTime * 0.8)));
    shimmer *= 1.0 - strobe * 0.25;

    vec3 emission = vec3(0.10, 0.02, 0.28) * shimmer;
    emission += vec3(0.40, 0.08, 1.00) * filament * 0.075;
    emission += vec3(0.05, 0.65, 1.00) * shoreCharge * ridgeZone * 0.16;
    emission += vec3(0.35, 0.92, 1.00) * strike * 0.95;
    emission += vec3(1.00, 1.00, 0.92) * pow(strike, 2.2) * 0.85;

    vec3 col = max(emission, violetMemory);
    col = min(col, vec3(0.82, 0.96, 1.0));
    fragColor = vec4(col, 1.0);
}
