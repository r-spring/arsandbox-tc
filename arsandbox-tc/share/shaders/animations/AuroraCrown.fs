/***********************************************************************
AuroraCrown.fs
Date: 2026-07-09
High ridgelines crown themselves with terrain-bent green, violet, and pink aurora curtains.
This code is original for AR-Sandbox.
***********************************************************************/

float acNoise(vec2 p)
{
    vec2 i = floor(p);
    vec2 f = fract(p);
    vec2 u = f * f * (3.0 - 2.0 * f);
    return texture2D(iChannel0, (i + u + 53.0) / 256.0).r;
}

float acFbm3(vec2 p)
{
    float v = 0.0;
    float a = 0.5;
    mat2 m = mat2(1.54, 1.17, -1.17, 1.54);

    for(int i = 0; i < 3; ++i)
    {
        v += a * acNoise(p);
        p = m * p + vec2(8.3, 2.1);
        a *= 0.5;
    }

    return v;
}

float acFbm4(vec2 p)
{
    float v = 0.0;
    float a = 0.5;
    mat2 m = mat2(1.72, 0.96, -0.96, 1.72);

    for(int i = 0; i < 4; ++i)
    {
        v += a * acNoise(p);
        p = m * p + vec2(3.8, 6.4);
        a *= 0.5;
    }

    return v;
}

float acHash(vec2 p)
{
    return fract(sin(dot(p, vec2(41.7, 289.3))) * 19341.7317);
}

vec3 acPalette(float core, float fringe, float summit)
{
    vec3 green = vec3(0.05, 1.00, 0.46);
    vec3 cyan = vec3(0.10, 0.78, 1.00);
    vec3 violet = vec3(0.56, 0.16, 1.00);
    vec3 pink = vec3(1.00, 0.18, 0.64);
    vec3 white = vec3(0.86, 1.00, 0.78);

    vec3 col = green * core;
    col += mix(violet, pink, summit) * fringe;
    col += cyan * core * fringe * 0.45;
    col += white * pow(core, 4.0) * (0.25 + summit);
    return col;
}

void mainImage(out vec4 fragColor, in vec2 fragCoord)
{
    vec2 uv = fragCoord.xy / iResolution.xy;
    vec2 p = (2.0 * fragCoord.xy - iResolution.xy) / iResolution.y;
    float e = texture2D(iChannel1, uv).r;
    float eX = texture2D(iChannel1, uv + vec2(1.5 / iResolution.x, 0.0)).r;
    float eY = texture2D(iChannel1, uv + vec2(0.0, 1.5 / iResolution.y)).r;
    vec2 grad = vec2(eX - e, eY - e);

    float t = iTime;
    float high = smoothstep(0.30, 0.75, e);
    float summit = smoothstep(0.74, 1.0, e);
    vec2 tilt = grad * 22.0;

    float warpA = acFbm3(vec2(p.y * 1.7 + t * 0.09, p.x * 0.35 - t * 0.04));
    float warpB = acFbm3(vec2(p.y * 3.1 - t * 0.13 + warpA * 2.2, p.x * 0.55 + t * 0.05));
    float curtainX = p.x + tilt.x * 1.6 + tilt.y * p.y * 0.9;
    curtainX += (warpA - 0.5) * 0.42 + (warpB - 0.5) * 0.19;

    float streakNoise = acFbm4(vec2(curtainX * 9.5, t * 0.27));
    float bars = 0.5 + 0.5 * sin(curtainX * 42.0 + streakNoise * 8.5 + t * 0.9);
    float rays = pow(smoothstep(0.46, 1.0, bars), 3.0);
    /* Veil follows elevation, not screen height: curtains hug every
       ridgeline no matter where it sits in the box. */
    float veil = 0.55 + 0.45 * smoothstep(0.25, 0.90, e);
    float breathe = 0.72 + 0.28 * sin(t * 1.15 + warpB * 6.0);

    float core = rays * high * veil * breathe * (0.72 + summit * 1.35);
    float fringe = smoothstep(0.10, 0.62, rays) * high * veil * (0.35 + summit);
    fringe *= 0.70 + 0.30 * sin(t * 1.7 + curtainX * 17.0);

    vec2 starGrid = floor(uv * vec2(125.0, 95.0));
    vec2 starUv = fract(uv * vec2(125.0, 95.0)) - 0.5;
    float starSeed = acHash(starGrid);
    float below = smoothstep(0.43, 0.25, e);
    float star = smoothstep(0.991, 1.0, starSeed);
    star *= smoothstep(0.026, 0.0, dot(starUv, starUv));
    star *= 0.45 + 0.55 * sin(t * (1.2 + starSeed * 4.0) + starSeed * 9.0);

    vec3 col = acPalette(core, fringe, summit);

    /* Ground shimmer: aurora-green ribbons locked to elevation contours,
       flowing across the mid-ground so the toy reads on every slope. */
    float contour = 0.5 + 0.5 * sin(e * 80.0 - t * 1.2 + warpA * 3.0);
    float ribbon = pow(smoothstep(0.55, 1.0, contour), 3.0);
    ribbon *= smoothstep(0.06, 0.28, e) * (1.0 - summit * 0.6);
    col += vec3(0.10, 0.90, 0.70) * ribbon * (0.40 + high * 0.35);

    col += vec3(0.08, 0.20, 0.42) * below * 0.30;
    col += vec3(0.40, 0.80, 1.00) * star * below * 0.95;
    col *= 0.45 + high * 1.60 + below * 0.55;

    fragColor = vec4(col, 1.0);
}
