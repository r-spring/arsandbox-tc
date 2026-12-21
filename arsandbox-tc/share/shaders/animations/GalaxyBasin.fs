/***********************************************************************
GalaxyBasin.fs
Date: 2026-12-21
The low ground becomes a living galaxy: gas and dust stream around each
basin along its contours and spiral slowly inward, arms wind about the
deepest point, the core breathes, and stars twinkle and kindle as the
arms pass over them. On flat low ground the gas wanders on curling
currents; it thins up the shore, leaving a few stars on high ground.
This code is original for AR Sandbox TC, under the GNU General Public
License, version 2 or later.
***********************************************************************/

/* Smooth value noise from the noise texture: one fetch, four independent channels. */
vec4 gbNoise4(vec2 p)
{
    vec2 i = floor(p);
    vec2 f = fract(p);
    f = f * f * (3.0 - 2.0 * f);
    return texture(iChannel0, (i + f + 0.5) / 256.0);
}

float gbFbm(vec2 p)
{
    const mat2 m = mat2(1.62, 1.18, -1.18, 1.62);
    float v = 0.5 * gbNoise4(p).r;
    p = m * p + 7.3;
    v += 0.25 * gbNoise4(p).g;
    p = m * p + 3.1;
    v += 0.125 * gbNoise4(p).b;
    return v * (1.0 / 0.875);
}

/* The gas: fbm warped by a coarser noise, so its clumps curl instead of sitting in a grid. */
vec2 gbGas(vec2 q)
{
    vec4 w = gbNoise4(q * 1.3 + 11.0);
    vec2 r = q * 3.1 + (w.xy - 0.5) * 1.6;
    return vec2(gbFbm(r), gbFbm(r * 1.7 + 4.4 + w.z));
}

/* Stars on a jittered grid: soft dots about two pixels across, so they never alias.
   Returns the star's light and a number of its own, for its colour. */
vec2 gbStars(vec2 q, float density, float t)
{
    vec2 cell = floor(q * 70.0);
    vec4 h = texture(iChannel0, (cell + 0.5) / 256.0);
    if(h.r > density)
        return vec2(0.0);
    vec2 d = (fract(q * 70.0) - 0.2 - 0.6 * h.gb) * (iResolution.y / 70.0);
    float twinkle = 0.55 + 0.45 * sin(t * (0.9 + 2.3 * h.a) + h.a * 60.0) * sin(t * (0.37 + h.g) + h.b * 20.0);
    return vec2(exp(-dot(d, d) * 0.75) * twinkle * (0.4 + 0.6 * h.a), h.g);
}

void mainImage(out vec4 fragColor, in vec2 fragCoord)
{
    vec2 uv = fragCoord.xy / iResolution.xy;
    vec2 p = fragCoord.xy / iResolution.y;
    float t = iTime;

    /* The sand and its slope, sampled wide so the swirl follows whole basins rather than grain. */
    vec2 o = 12.0 / iResolution.xy;
    float e = texture(iChannel1, uv).r;
    vec2 g = vec2(texture(iChannel1, uv + vec2(o.x, 0.0)).r - texture(iChannel1, uv - vec2(o.x, 0.0)).r,
                  texture(iChannel1, uv + vec2(0.0, o.y)).r - texture(iChannel1, uv - vec2(0.0, o.y)).r);
    float basin = smoothstep(0.36, 0.22, e);
    vec3 col = vec3(0.0);
    float clump = 0.0;
    float arm = 0.0;

    if (basin > 0.0)
    {
        float slope = length(g);
        vec2 up = g / max(slope, 1.0e-5); // points away from the basin's deepest point
        float onSlope = smoothstep(0.002, 0.014, slope);
        float depth = smoothstep(0.36, 0.01, e);

        /* Slow, irregular breathing: noise in time, never a single sine. */
        vec4 br = gbNoise4(vec2(t * 0.06, 5.5));
        float breath = 0.65 + 0.55 * br.r;

        /* Currents: round each basin along its contours and slightly inward (a spiral), faster deeper;
           where the low ground is flat, the curl of a slow noise. */
        vec2 cq = p * 1.4 + vec2(t * 0.011, -t * 0.007);
        float n0 = gbNoise4(cq).r;
        vec2 curl = vec2(gbNoise4(cq + vec2(0.0, 0.08)).r - n0, n0 - gbNoise4(cq + vec2(0.08, 0.0)).r) * 12.5;
        vec2 swirl = (vec2(-up.y, up.x) - 0.35 * up) * mix(0.012, 0.032, depth);
        vec2 v = mix(curl * 0.014, swirl, onSlope);

        /* Flow map: two copies of the gas carried along the current, each restarting while the other
           shows, so it streams for ever without winding into stripes. */
        const float period = 4.0;
        float ph = t * (1.0 / period);
        float a = fract(ph);
        float b = fract(ph + 0.5);
        float wa = 1.0 - abs(2.0 * a - 1.0);
        vec2 qa = p - v * (a * period) + fract(floor(ph) * vec2(0.371, 0.613)) * 9.0;
        vec2 qb = p - v * (b * period) + fract(floor(ph + 0.5) * vec2(0.529, 0.287)) * 9.0 + 4.0;
        vec2 gas = mix(gbGas(qb), gbGas(qa), wa);

        /* Arms: use double-angle identity on unit vector `up` to avoid atan(up.y, up.x). */
        float cos2t = up.x * up.x - up.y * up.y;
        float sin2t = 2.0 * up.x * up.y;
        float armRest = e * 30.0 - t * 0.16 - 1.4 * br.g + (gas.x - 0.5) * 3.2;
        arm = 0.5 + 0.5 * (cos2t * cos(armRest) - sin2t * sin(armRest));
        arm = arm * arm * arm * onSlope * smoothstep(0.004, 0.05, e);
        clump = 0.3 + 0.7 * smoothstep(0.32, 0.72, gas.x);
        float knots = smoothstep(0.60, 0.78, gas.x) * (0.3 + 0.7 * arm);
        float lane = smoothstep(0.52, 0.78, gas.y) * arm;
        float core = exp(-e * 38.0) * (0.70 + 0.45 * br.b) * (0.55 + 0.6 * gas.x);

        float wisp = smoothstep(0.48, 0.72, gas.x) * (1.0 - onSlope);
        float disk = (0.06 + 0.55 * wisp + 1.5 * arm) * clump * breath * (1.0 - 0.7 * lane);

        /* Colour drifts along the gas: blue and violet arms, rose knots where gas gathers, gold toward the core. */
        vec3 armCol = mix(vec3(0.30, 0.50, 1.00), vec3(0.62, 0.32, 1.00), smoothstep(0.35, 0.70, gas.y + 0.2 * br.a));
        armCol = mix(armCol, vec3(1.00, 0.36, 0.66), knots);
        armCol = mix(armCol, vec3(1.00, 0.78, 0.50), smoothstep(0.6, 1.0, depth) * 0.7);
        col = armCol * disk;
        col += vec3(0.12, 0.05, 0.24) * smoothstep(0.35, 0.75, gas.y); // faint nebula haze between the arms
        col += mix(vec3(0.85, 0.30, 0.45), vec3(1.0, 0.70, 0.40), core) * core + vec3(1.0, 0.95, 0.85) * core * core * core;
        col *= basin;
    }

    /* Stars kindle where the arms and gas pass over them; a few faint ones on high ground. */
    vec2 star = gbStars(p, 0.012 + 0.22 * basin, t);
    float stars = star.x;
    vec3 starCol = mix(vec3(0.75, 0.85, 1.0), vec3(1.0, 0.85, 0.6), star.y);
    col += starCol * stars * (basin * (0.5 + 1.6 * clump * (0.25 + arm)) + (1.0 - basin) * 1.2);

    fragColor = vec4(col, 1.0);
}
