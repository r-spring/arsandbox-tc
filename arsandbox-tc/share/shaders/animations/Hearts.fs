/***********************************************************************
Hearts.fs
Date: 2026-07-10
Four-fist celebration: expanding implicit-heart ripples bloom from iMouse,
with soft feedback afterglow drifting upward.
Original-code note: written from scratch for the AR-Sandbox Shadertoy adapter.
***********************************************************************/

void mainImage(out vec4 fragColor, in vec2 fragCoord)
{
    vec2 res = max(iResolution.xy, vec2(1.0));
    vec2 uv = fragCoord.xy / res;
    vec2 texel = 1.0 / res;

    vec2 mouse = iMouse.xy;
    if(length(mouse) < 1.0)
        mouse = 0.5 * res;

    float terrain = texture2D(iChannel1, uv).r;
    vec3 prev = texture2D(iChannel3, clamp(uv - vec2(0.0, 1.55) * texel, vec2(0.0), vec2(1.0))).rgb;
    vec3 carry = max(prev * 0.93 - vec3(0.0045, 0.0030, 0.0020), vec3(0.0));

    vec2 p = (fragCoord.xy - mouse) / res.y;
    float beat = iTime / 2.5;
    float glow = 0.0;
    float hot = 0.0;
    float gold = 0.0;

    for(int i = 0; i < 3; ++i)
    {
        float offset = float(i) / 3.0;
        float phase = fract(beat + offset);
        float scale = mix(0.10, 1.42, phase);
        vec2 h = p / max(scale, 0.035);
        h.y += 0.12;
        h.x *= 0.86;

        float x2 = h.x * h.x;
        float y2 = h.y * h.y;
        float a = x2 + y2 - 1.0;
        float f = a * a * a - x2 * h.y * y2;
        float af = abs(f);

        float width = mix(0.030, 0.090, phase);
        float contour = 1.0 - smoothstep(0.0, width, af);
        float echo = 1.0 - smoothstep(0.0, width * 1.35, abs(af - 0.16));
        float soft = exp(-af * 2.8) * 0.10;
        float fade = smoothstep(0.00, 0.10, phase) * (1.0 - smoothstep(0.72, 1.00, phase));
        float pulse = 0.82 + 0.18 * sin(6.2831853 * phase);
        float layer = (contour * 0.80 + echo * 0.22 + soft) * fade * pulse;

        glow += layer;
        hot += contour * fade;
        gold += (1.0 - smoothstep(0.0, width * 0.34, af)) * fade;
    }

    glow = clamp(glow, 0.0, 1.0);
    hot = clamp(hot, 0.0, 1.0);
    gold = clamp(gold, 0.0, 1.0);

    vec3 deepRose = vec3(0.15, 0.006, 0.035);
    vec3 hotPink = vec3(1.00, 0.045, 0.36);
    vec3 whiteGold = vec3(1.00, 0.83, 0.42);
    vec3 col = deepRose * glow * 0.85;
    col = mix(col, hotPink * (0.42 + 0.78 * glow), smoothstep(0.10, 0.88, hot));
    col += whiteGold * gold * 0.62;
    col += vec3(0.050, 0.010, 0.028) * smoothstep(0.18, 0.88, terrain);
    col = max(col, carry);
    col = clamp(col, vec3(0.0), vec3(0.96, 0.72, 0.50));

    fragColor = vec4(col, 1.0);
}
