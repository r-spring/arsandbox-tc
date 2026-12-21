/***********************************************************************
GalaxyBasin.fs
Date: 2026-07-09
Deep dug basins ignite as contour-wrapped spiral galaxies with sparse stars above.
This code is original for AR-Sandbox.
***********************************************************************/

float gbNoise(vec2 p)
{
    vec2 i = floor(p);
    vec2 f = fract(p);
    vec2 u = f * f * (3.0 - 2.0 * f);
    return texture2D(iChannel0, (i + u + 17.0) / 256.0).r;
}

float gbFbm(vec2 p)
{
    float v = 0.0;
    float a = 0.5;
    mat2 m = mat2(1.61, 1.21, -1.21, 1.61);

    for(int i = 0; i < 4; ++i)
    {
        v += a * gbNoise(p);
        p = m * p + vec2(4.7, 9.2);
        a *= 0.5;
    }

    return v;
}

float gbHash(vec2 p)
{
    return fract(sin(dot(p, vec2(127.1, 311.7))) * 43758.5453123);
}

vec3 gbGalaxyPalette(float core, float arm, float dust, float haze)
{
    vec3 black = vec3(0.0, 0.0, 0.0);
    vec3 violet = vec3(0.24, 0.04, 0.52);
    vec3 blue = vec3(0.04, 0.20, 0.88);
    vec3 rose = vec3(0.95, 0.20, 0.65);
    vec3 amber = vec3(1.00, 0.58, 0.18);
    vec3 white = vec3(1.00, 0.92, 0.62);

    vec3 col = mix(black, violet, haze * 0.35);
    col += mix(blue, rose, dust) * arm * 0.82;
    col += amber * core * 1.45;
    col += white * pow(core, 3.0) * 1.9;
    return col;
}

void mainImage(out vec4 fragColor, in vec2 fragCoord)
{
    vec2 uv = fragCoord.xy / iResolution.xy;
    vec2 p = (2.0 * fragCoord.xy - iResolution.xy) / iResolution.y;
    float e = texture2D(iChannel1, uv).r;

    float t = iTime;
    float basin = smoothstep(0.39, 0.19, e);
    float shore = smoothstep(0.28, 0.39, e) * smoothstep(0.57, 0.40, e);

    float radial = clamp((e - 0.035) / 0.34, 0.0, 1.0);
    float depth = 1.0 - radial;
    vec2 dustUv = p * 3.2 + vec2(t * 0.025, -t * 0.018);
    float dust = gbFbm(dustUv + radial * vec2(2.6, -1.8));
    float angle = atan(p.y, p.x);
    angle += (dust - 0.5) * 1.55;
    angle += t * (0.12 + depth * 0.22);

    float spiralPhase = angle * 3.0 + log(max(radial, 0.035)) * 8.4;
    float arms = 0.5 + 0.5 * sin(spiralPhase);
    arms = pow(smoothstep(0.47, 1.0, arms), 2.6);
    float dustLanes = smoothstep(0.18, 0.92, dust) * (1.0 - smoothstep(0.80, 1.0, radial));
    float armGlow = arms * (0.25 + 1.25 * depth) * (0.35 + dustLanes);

    float core = smoothstep(0.25, 0.045, e) * (0.78 + 0.22 * sin(t * 1.4 + dust * 5.0));
    float haze = gbFbm(p * 1.15 + vec2(-t * 0.018, t * 0.012));
    float nebula = shore * smoothstep(0.42, 0.86, haze) * 0.28;

    vec2 cell = floor(uv * vec2(150.0, 112.0));
    vec2 cellUv = fract(uv * vec2(150.0, 112.0)) - 0.5;
    float starSeed = gbHash(cell);
    float starPin = smoothstep(0.985, 1.0, starSeed);
    float starShape = smoothstep(0.030, 0.0, dot(cellUv, cellUv));
    float twinkle = 0.45 + 0.55 * sin(t * (2.0 + starSeed * 5.0) + starSeed * 18.0);
    float stars = starPin * starShape * twinkle;
    float above = smoothstep(0.39, 0.55, e);

    vec3 col = gbGalaxyPalette(core, armGlow * basin, dust, nebula);
    col += vec3(0.34, 0.10, 0.72) * nebula;
    col += vec3(0.75, 0.88, 1.00) * stars * (0.35 + above * 0.80);
    col += vec3(1.00, 0.74, 0.42) * stars * basin * 0.75;
    col *= basin + above * 0.42 + shore * 0.65;

    fragColor = vec4(col, 1.0);
}
