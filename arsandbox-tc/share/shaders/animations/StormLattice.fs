/***********************************************************************
StormLattice.fs
Date: 2026-12-21
A storm over the sand: cloud rolls past, a lattice of faint charge crawls
over the high ground, and every so often branching lightning grows out of
a high point, flickers with its return strokes, lights up the cloud and
leaves violet scars drifting on the wind. Over water the flash spreads
and the water glitters.
Original-code note: written from scratch for AR Sandbox TC; GNU GPL v2 or
later.
***********************************************************************/

/* Four independent smooth noises in one fetch: iChannel0 holds a random value per texel and channel. */
vec4 slNoise(vec2 p)
{
    vec2 i = floor(p);
    vec2 f = fract(p);
    f = f * f * (3.0 - 2.0 * f);
    return texture2D(iChannel0, (i + f + 0.5) / 256.0);
}

/* The same, interpolated here: the texture unit's coarse filter weights would make fwidth speckle. */
vec4 slNoiseFine(vec2 p)
{
    vec2 i = floor(p);
    vec2 f = fract(p);
    f = f * f * (3.0 - 2.0 * f);
    ivec2 c = ivec2(i) & 255;
    vec4 a = texelFetch(iChannel0, c, 0);
    vec4 b = texelFetch(iChannel0, (c + ivec2(1, 0)) & 255, 0);
    vec4 d = texelFetch(iChannel0, (c + ivec2(0, 1)) & 255, 0);
    vec4 g = texelFetch(iChannel0, (c + ivec2(1, 1)) & 255, 0);
    return mix(mix(a, b, f.x), mix(d, g, f.x), f.y);
}

/* Four random numbers for strike number n. */
vec4 slRandom(float n)
{
    return texelFetch(iChannel0, ivec2(int(mod(n * 37.0, 256.0)), int(mod(n * 11.0 + 91.0, 256.0))), 0);
}

float slHash(float n)
{
    return fract(sin(n * 12.9898) * 43758.5453);
}

/* One lightning strike in its own rhythm: x = bolt core, y = its glow, z = the flash it throws on the cloud.
   It strikes the highest of three random points, grows out of it in about a tenth of a second, flickers
   with a few return strokes and dies; some cycles have no strike. */
vec3 slStrike(vec2 p, float t, float period, float slot, vec2 res)
{
    float c = t / period + slot * 0.37;
    float n = floor(c) + slot * 173.0;
    vec4 r = slRandom(n);
    vec4 r2 = slRandom(n + 61.0);
    float age = (fract(c) - r.x * 0.4) * period;
    if(r.y < 0.22 || age < 0.0 || age > 1.1)
        return vec3(0.0);

    vec2 a = 0.12 + 0.76 * r2.xy;
    vec2 b = 0.12 + 0.76 * r2.zw;
    vec2 m = 0.12 + 0.76 * r.zw;
    float ha = texture2D(iChannel1, a).r;
    float hb = texture2D(iChannel1, b).r;
    float hm = texture2D(iChannel1, m).r;
    vec2 s = hb > ha ? b : a;
    s = hm > max(ha, hb) ? m : s;
    vec2 lp = p - (s - 0.5) * vec2(res.x / res.y, 1.0);
    float rr = length(lp);
    float reachMax = 0.14 + 0.16 * r2.x;
    float boltCore = 0.0;
    float boltGlow = 0.0;
    if (rr < reachMax * 1.2)
    {
        /* Arms: level lines of the angle round the strike point, wandering more the further out they go, with
           a jagged jitter of a few pixels; a branch peels off each arm at its own distance and side. */
        float arms = 3.0 + floor(r.z * 3.0);
        vec4 wa = slNoise(lp * 4.5 + r.xy * 211.0);
        /* Read straight through the texture's linear filter, this noise has kinks: lightning zigzags. */
        vec4 wb = texture2D(iChannel0, (lp * 22.0 + r.zw * 197.0) / 256.0);
        vec4 wj = texture2D(iChannel0, (lp * 61.0 + r.xy * 151.0) / 256.0);
        float ang = atan(lp.y, lp.x);
        /* Unevenly spaced arms: the angle is bent by two slow waves round the point (never folding back). */
        float ang1 = ang + r2.y * 6.2832;
        float ang2 = 2.0 * ang + r2.w * 6.2832;
        float bend = 1.0 + 0.55 * cos(ang1) + 0.44 * cos(ang2);
        ang += 0.55 * sin(ang1) + 0.22 * sin(ang2);
        float wobble = (wa.r - 0.5) * 2.2 * min(rr * 18.0, 1.0)
                     + ((wb.g - 0.5) * 0.060 + (wj.b - 0.5) * 0.020) / max(rr, 0.03);
        float F = (ang + wobble) * arms * (1.0 / 6.2832);
        /* Arm widths from the angle alone: fwidth of the kinked jitter would jump at its texels. */
        float perPx = arms * (1.0 / 6.2832) * bend / (res.y * max(rr, 0.004)) * 1.3;

        float reach = reachMax * (1.0 - exp(-age * 22.0)) * (0.8 + 0.4 * wa.a);
        float tip = 1.0 - smoothstep(reach * 0.55, reach, rr);
        if (tip > 0.0)
        {
            float dArm = abs(fract(F + 0.5) - 0.5) / perPx;
            float id = floor(F + 0.5) + n * 7.0;
            float r0 = reachMax * (0.2 + 0.45 * slHash(id));
            float side = slHash(id + 3.1) > 0.5 ? 1.0 : -1.0;
            float Fb = F - side * (0.55 + 0.5 * slHash(id + 7.7)) * max(rr - r0, 0.0) * arms / (6.2832 * max(rr, 0.004));
            float dBranch = abs(fract(Fb + 0.5) - 0.5) / perPx;
            float branchOn = smoothstep(r0, r0 + 0.01, rr) * 0.6;

            float rn = clamp(rr / reachMax, 0.0, 1.0);
            float width = mix(1.7, 0.7, rn);
            float invW2 = 1.0 / (width * width);
            float core = exp(-dArm * dArm * invW2) + branchOn * exp(-dBranch * dBranch * (2.0 * invW2));
            float glow = exp(-dArm / (3.0 + 5.0 * tip)) + branchOn * exp(-dBranch * (1.0 / 3.0)) * 0.6;
            float fade = pow(1.0 - rn, 0.6) * tip;
            boltCore = core * fade;
            boltGlow = glow * fade;
        }
    }

    /* The stroke, then return strokes at random moments, all fading within a second. */
    float a2 = 0.10 + 0.18 * r2.z;
    float a3 = a2 + 0.08 + 0.20 * r2.w;
    float da2 = (age - a2) * 26.0;
    float da3 = (age - a3) * 30.0;
    float stroke = exp(-age * 6.0) + 0.9 * exp(-da2 * da2) + 0.7 * exp(-da3 * da3);
    stroke *= smoothstep(0.0, 0.02, age);

    return vec3(boltCore, boltGlow, exp(-rr / (0.08 + 0.06 * r2.y))) * stroke;
}

void mainImage(out vec4 fragColor, in vec2 fragCoord)
{
    vec2 res = iResolution.xy;
    vec2 uv = fragCoord / res;
    vec2 p = (fragCoord - 0.5 * res) / res.y;
    float t = iTime;
    float dt = clamp(iTimeDelta, 0.0, 0.1);
    float k = dt * 30.0;

    /* The sand over 14 px either side (its heights are 8-bit): height and crests (ridges). */
    vec2 d = 14.0 / res;
    float e = texture2D(iChannel1, uv).r;
    float ring = texture2D(iChannel1, uv + vec2(d.x, 0.0)).r + texture2D(iChannel1, uv - vec2(d.x, 0.0)).r
               + texture2D(iChannel1, uv + vec2(0.0, d.y)).r + texture2D(iChannel1, uv - vec2(0.0, d.y)).r;
    float crest = smoothstep(0.003, 0.018, e - ring * 0.25);
    float high = smoothstep(0.12, 0.45, e);

    /* Water (dry sand reads up to about 0.07 deep: the depth is the difference of two grids). */
    vec4 wat = texture2D(iChannel2, uv);
    float wet = smoothstep(0.08, 0.25, wat.r);
    vec2 flow = (wat.gb - 0.5) * wet;

    /* Cloud: noise warped by noise, morphing on slow clocks and rolling on a wind that swings about a
       steady drift (its distance in closed form, so the speed stays bounded however long it runs). */
    vec2 drift = vec2(-0.03, 0.035) * t + vec2(0.35 * sin(t * 0.061), 0.30 * cos(t * 0.083 + 1.0));
    vec2 wind = vec2(-0.03, 0.035) + vec2(0.35 * 0.061 * cos(t * 0.061), -0.30 * 0.083 * sin(t * 0.083 + 1.0));
    vec4 wc = vec4(cos(t * 0.13), sin(t * 0.13), cos(t * 0.19 + 1.4), sin(t * 0.19 + 1.4));
    vec2 cp = (p - drift) * 1.9;
    vec2 cw = slNoiseFine(cp * 0.55 + 31.0).rg - 0.5;
    vec2 cq = cp + cw * 1.8;
    float cloud = 0.5 + 0.9 * dot(slNoise(cq) - 0.5, wc * 0.7) + 0.45 * dot(slNoise(cq * 2.3 + 5.0) - 0.5, wc.yxwz * 0.7);
    cloud = smoothstep(0.25, 0.85, cloud);

    /* The lattice: thin level lines of a fast-morphing noise, crawling over the high ground and ridges and
       along the shore, swelling and fading in waves. */
    vec4 wl = vec4(cos(t * 1.3), sin(t * 1.3), cos(t * 0.9 + 2.0), sin(t * 0.9 + 2.0));
    vec2 lq = p * 8.0 + cw * 3.0;
    float lv = dot(slNoiseFine(lq) - 0.5, wl);
    float lineD = abs(lv) / max(fwidth(lv), 1e-4);
    float surge = 0.5 + 0.5 * sin(t * 0.7 + cloud * 5.0 + e * 9.0);
    float shore = wet * (1.0 - wet) * 4.0;
    float lattice = (exp(-lineD * lineD * 0.5) + 0.25 * exp(-abs(lv) / 0.03)) * (high * (0.4 + 0.6 * crest) + shore) * (0.3 + 0.7 * surge * surge);

    /* Two strike rhythms that never fall into step. */
    vec3 s1 = slStrike(p, t, 1.37, 0.0, res);
    vec3 s2 = slStrike(p, t, 2.11, 1.0, res);
    vec3 bolt = s1 + s2;
    float flash = bolt.z;

    /* Over water the flash runs further and the surface glitters. */
    vec4 gn = slNoise(fragCoord * 0.21 + vec2(t * 3.0, t * 2.1));
    float glitter = smoothstep(0.80, 0.95, gn.r) * wet * min(flash * 3.0 + 0.1, 1.0);

    vec3 col = vec3(0.10, 0.075, 0.26) * cloud * cloud;
    col += vec3(0.42, 0.50, 1.0) * flash * (0.10 + 0.90 * cloud) * (0.45 + 0.8 * wet);
    col += vec3(0.42, 0.55, 1.0) * lattice * (0.85 + 1.5 * flash);
    col += vec3(0.40, 0.30, 1.0) * bolt.y * 0.55;
    col += vec3(0.85, 0.93, 1.0) * min(bolt.x, 1.0) * 1.2;
    col += vec3(0.55, 0.95, 1.0) * glitter;

    /* Scars: last frame, drifting on the wind (and the water's flow), its blue fading slowest. */
    vec3 prev = texture2D(iChannel3, uv - (wind * 0.6 + flow * 0.3) * dt * vec2(res.y / res.x, 1.0)).rgb;
    vec3 scar = max(prev * exp2(k * vec3(-0.23446525, -0.28630419, -0.09696173)) - (1.0 / 255.0) * k, vec3(0.0));

    fragColor = vec4(min(max(col, scar), vec3(1.0)), 1.0);
}
