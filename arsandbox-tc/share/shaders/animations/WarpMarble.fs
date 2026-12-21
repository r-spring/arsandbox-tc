/***********************************************************************
WarpMarble.fs
Date: 2026-07-08
Domain-warped fbm marble whose luminous veins bend around sculpted terrain.
Technique note: domain warping approach inspired by Inigo Quilez's
published articles; this code is an original AR-Sandbox implementation.
***********************************************************************/

float wmNoise(vec2 p)
{
    vec2 i = floor(p);
    vec2 f = fract(p);
    vec2 u = f * f * (3.0 - 2.0 * f);

    vec2 uv = (i + u + 37.0) / 256.0;
    return texture2D(iChannel0, uv).r;
}

float wmFbm(vec2 p)
{
    float v = 0.0;
    float a = 0.5;
    mat2 m = mat2(1.62, 1.18, -1.18, 1.62);

    for(int i = 0; i < 5; ++i)
    {
        v += a * wmNoise(p);
        p = m * p + vec2(7.13, 3.71);
        a *= 0.5;
    }

    return v;
}

vec2 wmWarp(vec2 p, float t)
{
    float x = wmFbm(p + vec2(0.0, t));
    float y = wmFbm(p + vec2(5.2 - t * 0.41, 1.3 + t * 0.27));
    return vec2(x, y) * 2.0 - 1.0;
}

vec3 wmPalette(float vein, float shell, float lift)
{
    vec3 darkViolet = vec3(0.015, 0.004, 0.045);
    vec3 blueInk = vec3(0.030, 0.020, 0.130);
    vec3 cyan = vec3(0.000, 0.900, 1.000);
    vec3 violet = vec3(0.730, 0.110, 1.000);
    vec3 whiteHot = vec3(1.000, 0.940, 0.760);

    vec3 col = mix(darkViolet, blueInk, shell);
    col = mix(col, violet, smoothstep(0.58, 0.86, vein) * 0.75);
    col = mix(col, cyan, smoothstep(0.76, 0.97, vein));
    col = mix(col, whiteHot, smoothstep(0.965, 1.0, vein) * (0.45 + lift));
    return col;
}

void mainImage(out vec4 fragColor, in vec2 fragCoord)
{
    vec2 uv = fragCoord.xy / iResolution.xy;
    vec2 p = (2.0 * fragCoord.xy - iResolution.xy) / iResolution.y;
    vec2 mouseUv = iMouse.xy / max(iResolution.xy, vec2(1.0));
    vec2 mouseCenter = (mouseUv - 0.5) * vec2(iResolution.x / iResolution.y, 1.0);

    float terrain = texture2D(iChannel1, uv).r;
    float terrainN = texture2D(iChannel1, uv + vec2(0.004, 0.0)).r;
    float terrainE = texture2D(iChannel1, uv + vec2(0.0, 0.004)).r;
    vec2 slope = vec2(terrainN - terrain, terrainE - terrain);

    float t = iTime * 0.055;
    vec2 qBase = p * 1.18 - mouseCenter * 0.22;
    qBase += slope * 7.5;
    qBase += (terrain - 0.5) * vec2(0.95, -0.62);

    vec2 q = wmWarp(qBase + vec2(t * 0.8, -t * 0.35), t);
    vec2 r = wmWarp(qBase * 1.72 + q * 2.25 + vec2(-t, t * 0.63), t + 2.0);

    float phase = p.x * 2.45 + p.y * 0.46 + q.x * 3.3 + r.y * 4.8;
    phase += terrain * 5.8 + iTime * 0.22;
    float marble = 0.5 + 0.5 * sin(phase);
    float vein = pow(smoothstep(0.58, 1.0, marble), 5.5);

    float warpGlow = smoothstep(0.30, 1.42, length(q)) * 0.35;
    warpGlow += smoothstep(0.34, 1.10, length(r)) * 0.40;
    float ridgeLight = smoothstep(0.012, 0.095, length(slope)) * 0.45;
    float shell = clamp(wmFbm(qBase * 0.85 + r * 0.35), 0.0, 1.0);

    vec3 col = wmPalette(vein + warpGlow * 0.38 + ridgeLight * 0.22, shell, terrain);
    float mask = smoothstep(0.035, 0.34, vein + warpGlow + ridgeLight);
    col *= mask;
    col += vec3(0.0, 0.50, 0.95) * vein * (0.18 + terrain * 0.45);

    fragColor = vec4(col, 1.0);
}
