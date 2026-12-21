/***********************************************************************
VoidPortal.fs
Date: 2026-07-09
Deep digs open alien iris portals with violent depth-driven vortex motion.
This code is original for AR-Sandbox.
***********************************************************************/

float vpNoise(vec2 p)
{
    vec2 i = floor(p);
    vec2 f = fract(p);
    vec2 u = f * f * (3.0 - 2.0 * f);
    return texture2D(iChannel0, (i + u + 91.0) / 256.0).r;
}

float vpFbm(vec2 p)
{
    float v = 0.0;
    float a = 0.5;
    mat2 m = mat2(1.58, 1.24, -1.24, 1.58);

    for(int i = 0; i < 4; ++i)
    {
        v += a * vpNoise(p);
        p = m * p + vec2(2.9, 7.6);
        a *= 0.5;
    }

    return v;
}

float vpHash(vec2 p)
{
    return fract(sin(dot(p, vec2(318.3, 74.7))) * 27183.1828);
}

vec2 vpRotate(vec2 p, float a)
{
    float s = sin(a);
    float c = cos(a);
    return vec2(c * p.x - s * p.y, s * p.x + c * p.y);
}

vec3 vpPalette(float acid, float violet, float whiteHot)
{
    vec3 black = vec3(0.0, 0.0, 0.0);
    vec3 deep = vec3(0.02, 0.00, 0.06);
    vec3 green = vec3(0.20, 1.00, 0.18);
    vec3 purple = vec3(0.72, 0.08, 1.00);
    vec3 bone = vec3(0.86, 1.00, 0.58);

    vec3 col = mix(black, deep, 0.55);
    col += green * acid;
    col += purple * violet;
    col += bone * whiteHot;
    return col;
}

void mainImage(out vec4 fragColor, in vec2 fragCoord)
{
    vec2 uv = fragCoord.xy / iResolution.xy;
    vec2 p = (2.0 * fragCoord.xy - iResolution.xy) / iResolution.y;
    float e = texture2D(iChannel1, uv).r;
    float t = iTime;

    float depth = clamp((0.32 - e) / 0.32, 0.0, 1.0);
    float edgeWarp = (vpFbm(p * 4.4 + vec2(t * 0.06, -t * 0.04)) - 0.5) * 0.075;
    float portal = smoothstep(0.32 + edgeWarp, 0.07 + edgeWarp * 0.25, e);
    portal *= smoothstep(0.0, 0.18, depth);

    float r = clamp(e / 0.32, 0.0, 1.0);
    float centerPull = 1.0 - r;
    float violence = 0.35 + depth * 1.65;
    vec2 warpedP = p + (vpFbm(p * 2.7 + vec2(-t * 0.05, t * 0.07)) - 0.5) * 0.18;
    float ang = atan(warpedP.y, warpedP.x);
    ang += centerPull * centerPull * (2.4 + 3.6 * depth) * sin(t * 0.45 * violence);

    float ringA = 0.5 + 0.5 * sin(r * 44.0 + ang * 4.0 + t * 1.45 * violence);
    float ringB = 0.5 + 0.5 * sin(r * 27.0 - ang * 6.0 - t * 1.05 * violence);
    float iris = pow(smoothstep(0.42, 1.0, ringA), 2.2);
    iris += pow(smoothstep(0.50, 1.0, ringB), 3.0) * 0.70;
    iris *= 0.35 + centerPull * 1.45;

    float maw = smoothstep(0.28, 0.02, e) * (0.65 + 0.35 * sin(t * 2.2 * violence + ang * 5.0));
    float edgeLine = 1.0 - smoothstep(0.012, 0.082, abs(e - (0.32 + edgeWarp)));
    float tendrilPhase = 0.5 + 0.5 * sin(ang * 11.0 + vpFbm(p * 7.5 - t * 0.12) * 8.0 - t * 1.4);
    float tendrils = edgeLine * smoothstep(0.35, 1.0, tendrilPhase);

    vec3 col = vpPalette(iris * portal * 1.10 + tendrils * 0.55,
                         ringB * portal * 0.60 + tendrils * 0.80,
                         maw * portal * 0.80);
    col += vec3(0.11, 0.90, 0.30) * tendrils * (0.35 + depth);

    /* Void energy field on the land above the portals: violet rings
       locked to elevation contours, crawling with the same fbm warp, so
       the toy visibly tracks the terrain everywhere. */
    float eRing = 0.5 + 0.5 * sin(e * 70.0 - t * 1.6 + vpFbm(p * 5.0 + t * 0.03) * 4.0);
    float field = pow(smoothstep(0.60, 1.0, eRing), 2.5);
    field *= smoothstep(0.30, 0.45, e);
    col += vec3(0.55, 0.12, 0.95) * field * 0.55;
    col += vec3(0.16, 0.95, 0.30) * field * field * 0.25;

    vec2 sporeGrid = floor(uv * vec2(88.0, 66.0) + vec2(t * 0.10, -t * 0.05));
    vec2 sporeUv = fract(uv * vec2(88.0, 66.0) + vec2(t * 0.10, -t * 0.05)) - 0.5;
    float sporeSeed = vpHash(sporeGrid);
    float spore = smoothstep(0.993, 1.0, sporeSeed);
    spore *= smoothstep(0.025, 0.0, dot(sporeUv, sporeUv));
    col += vec3(0.10, 0.85, 0.42) * spore * (1.0 - portal) * 0.60;

    vec2 prevUv = 0.5 + vpRotate(uv - 0.5, 0.012 + depth * 0.028);
    vec3 prev = texture2D(iChannel3, prevUv).rgb;
    float prevLive = smoothstep(0.015, 0.10, dot(prev, vec3(0.3333)));
    col = mix(col, mix(col, prev * 1.12 + col * 0.35, 0.20), portal * prevLive);

    fragColor = vec4(col, 1.0);
}
