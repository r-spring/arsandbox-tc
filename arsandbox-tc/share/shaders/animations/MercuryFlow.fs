/***********************************************************************
MercuryFlow.fs
Date: 2026-07-09
Liquid mercury water glows with flow-advected feedback wakes and cyan eddies.
Original-code note: written from scratch for the AR-Sandbox Shadertoy adapter.
***********************************************************************/

float mfHash(vec2 p)
{
    return fract(sin(dot(p, vec2(113.7, 241.9))) * 43141.5926);
}

float mfNoise(vec2 p)
{
    vec2 i = floor(p);
    vec2 f = fract(p);
    vec2 u = f * f * (3.0 - 2.0 * f);
    return mix(mix(mfHash(i), mfHash(i + vec2(1.0, 0.0)), u.x),
               mix(mfHash(i + vec2(0.0, 1.0)), mfHash(i + vec2(1.0, 1.0)), u.x),
               u.y);
}

float mfFbm(vec2 p)
{
    float v = 0.0;
    float a = 0.5;
    mat2 m = mat2(1.52, 1.12, -1.12, 1.52);

    for(int i = 0; i < 4; ++i)
    {
        v += a * mfNoise(p);
        p = m * p + vec2(6.2, 2.8);
        a *= 0.5;
    }

    return v;
}

void mainImage(out vec4 fragColor, in vec2 fragCoord)
{
    vec2 uv = fragCoord.xy / iResolution.xy;
    vec2 p = (2.0 * fragCoord.xy - iResolution.xy) / iResolution.y;
    vec2 texel = 1.0 / iResolution.xy;

    vec4 waterTex = texture2D(iChannel2, uv);
    float depth = waterTex.r;
    vec2 flow = waterTex.gb - 0.5;
    float speed = length(flow);
    float wet = smoothstep(0.018, 0.060, depth);

    vec2 advect = flow * texel * 6.0;
    vec2 swirl = vec2(-flow.y, flow.x) * texel * (2.0 + 12.0 * speed);
    vec3 prev = texture2D(iChannel3, uv - advect + swirl).rgb;
    vec3 carry = max(prev * 0.96 - vec3(0.0014, 0.0018, 0.0022), vec3(0.0)) * wet;

    float bands = sin((p.x * 5.8 + p.y * 2.2) + depth * 18.0 + iTime * 0.55);
    bands += sin((p.x * -2.4 + p.y * 7.5) + mfFbm(p * 3.0 + flow * 18.0) * 5.5 - iTime * 0.38) * 0.55;
    float ripple = 0.5 + 0.5 * bands / 1.55;
    float grain = texture2D(iChannel0, uv * 3.0 + flow * 3.0 + vec2(iTime * 0.018, -iTime * 0.014)).r;
    float spec = pow(smoothstep(0.50, 0.96, ripple + grain * 0.22), 4.0);

    float flowWake = smoothstep(0.006, 0.085, speed) * wet;
    float eddy = smoothstep(0.55, 0.92, mfFbm(p * 8.5 - flow * 28.0 + vec2(iTime * 0.16, -iTime * 0.11)));
    float freshWake = flowWake * (0.12 + 0.52 * eddy);

    float edge = smoothstep(0.006, 0.032, depth) * (1.0 - smoothstep(0.038, 0.105, depth));
    float shallow = 1.0 - smoothstep(0.08, 0.34, depth);
    float deep = smoothstep(0.14, 0.55, depth);

    vec3 ink = vec3(0.002, 0.010, 0.045);
    vec3 silver = vec3(0.70, 0.82, 0.84);
    vec3 cyan = vec3(0.04, 0.95, 1.00);
    vec3 surface = mix(silver, ink, deep);
    surface += vec3(0.55, 0.95, 1.00) * spec * (0.22 + 0.55 * shallow);
    surface += cyan * edge * 0.34;

    vec3 emission = surface * wet * (0.10 + 0.45 * spec);
    emission += cyan * freshWake * (0.45 + speed * 4.0);
    emission += vec3(0.65, 0.90, 1.0) * edge * 0.08;

    vec3 col = max(emission, carry);
    col *= wet + edge * 0.85;
    col = min(col, vec3(0.82, 0.97, 1.0));
    fragColor = vec4(col, 1.0);
}
