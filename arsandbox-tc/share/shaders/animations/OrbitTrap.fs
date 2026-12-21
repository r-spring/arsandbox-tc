/***********************************************************************
OrbitTrap.fs
Date: 2026-07-08
Terrain-reactive orbit-trap filaments from a compact 2D iterative map.
Technique note: orbit trap approach inspired by Inigo Quilez's published
articles; this code is an original AR-Sandbox implementation.
***********************************************************************/

mat2 otRot(float a)
{
    float s = sin(a);
    float c = cos(a);
    return mat2(c, -s, s, c);
}

float otHashNoise(vec2 uv)
{
    return texture2D(iChannel0, fract(uv)).r;
}

vec3 otPalette(float glow, float phase, float terrain)
{
    vec3 black = vec3(0.004, 0.002, 0.012);
    vec3 magenta = vec3(1.000, 0.060, 0.780);
    vec3 amber = vec3(1.000, 0.610, 0.050);
    vec3 electric = vec3(0.180, 0.920, 1.000);

    vec3 hot = mix(magenta, amber, smoothstep(0.15, 0.95, phase));
    hot = mix(hot, electric, smoothstep(0.72, 1.0, terrain) * 0.35);
    return mix(black, hot, glow);
}

void mainImage(out vec4 fragColor, in vec2 fragCoord)
{
    vec2 uv = fragCoord.xy / iResolution.xy;
    vec2 p = (2.0 * fragCoord.xy - iResolution.xy) / iResolution.y;

    float terrain = texture2D(iChannel1, uv).r;
    float terrainX = texture2D(iChannel1, uv + vec2(0.005, 0.0)).r;
    float terrainY = texture2D(iChannel1, uv + vec2(0.0, 0.005)).r;
    float ridge = length(vec2(terrainX - terrain, terrainY - terrain));

    vec2 mouseUv = iMouse.xy / max(iResolution.xy, vec2(1.0));
    vec2 mouseDrift = (mouseUv - 0.5) * 0.28;

    float time = iTime * 0.10;
    vec2 z = otRot(time * 0.7) * (p * (1.35 + terrain * 0.22));
    z += vec2(sin(time * 1.7), cos(time * 1.3)) * 0.18 + mouseDrift;
    z += (terrain - 0.5) * vec2(0.45, -0.32);

    float h = 0.040 + terrain * 0.045 + ridge * 0.62;
    float k = 1.15 + 0.52 * sin(time * 0.9) + terrain * 0.70;
    float minPoint = 10.0;
    float minLine = 10.0;
    float accum = 0.0;
    float phase = 0.0;

    for(int i = 0; i < 40; ++i)
    {
        vec2 oldZ = z;
        float ax = clamp(k * z.x, -1.22, 1.22);
        float ay = clamp(k * z.y, -1.22, 1.22);

        z.x = oldZ.x - h * sin(oldZ.y + tan(ay)) + 0.012 * cos(float(i) * 0.37 + time);
        z.y = oldZ.y - h * sin(oldZ.x + tan(ax)) + 0.012 * sin(float(i) * 0.31 - time);
        z = otRot(0.018 + terrain * 0.010) * z;

        float dPoint = length(z - vec2(0.24 * sin(time), 0.18 * cos(time * 1.4)));
        float dLine = abs(z.x + 0.42 * sin(z.y * 2.1 + time));
        float dRing = abs(length(z) - (0.46 + terrain * 0.18));

        minPoint = min(minPoint, dPoint);
        minLine = min(minLine, min(dLine, dRing));
        accum += 0.020 / (0.055 + dPoint + dLine);
        phase += otHashNoise(z * 0.08 + vec2(float(i) * 0.013, time * 0.04)) * 0.006;
    }

    float pointGlow = exp(-18.0 * minPoint);
    float lineGlow = exp(-28.0 * minLine);
    float thread = clamp(pointGlow * 0.90 + lineGlow * 1.25 + accum * 0.075, 0.0, 1.0);
    float darkGate = smoothstep(0.08, 0.64, thread);

    vec3 col = otPalette(darkGate, fract(phase + minPoint * 2.6 + iTime * 0.035), terrain);
    col *= 0.35 + 1.75 * thread;
    col += vec3(1.0, 0.20, 0.82) * pow(lineGlow, 2.0) * (0.50 + terrain);
    col += vec3(1.0, 0.72, 0.08) * pow(pointGlow, 2.0) * (0.35 + ridge * 4.0);

    fragColor = vec4(col, 1.0);
}
