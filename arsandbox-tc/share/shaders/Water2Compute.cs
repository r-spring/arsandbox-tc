/***********************************************************************
Water2Compute - OpenGL 4.3+ Compute Shader Kurganov-Petrova RK2 solver:
  - Structure-of-Arrays textures: R32F surface height + RG32F momentum
  - 16x16 workgroups with 2-cell halo (20x21 padded LDS shared memory)
  - Brodtkorb et al. (2012) 3-step cooldown wet/dry tile early exit
  - Zero-stall GPU-side CFL atomicMin reduction + 1x1x1 step resolver
Copyright (C) 2026 the AR Sandbox TC authors. Based on WaterTable2 by
Oliver Kreylos (GPL 2+) and Brodtkorb, Saetra & Altinakar (2012).

This program is free software; you can redistribute it and/or modify it
under the terms of the GNU General Public License as published by the
Free Software Foundation; either version 2 of the License, or (at your
option) any later version.
***********************************************************************/

/* PASS_MODE:
   0 = kp_deriv_cfl   (Stage 1 derivative + GPU atomicMin CFL reduction)
   1 = kp_prepare     (1x1x1 GPU step resolver from atomicMin dt_min_bits)
   2 = kp_euler_apply (Apply Stage 1 derivative using GPU sim.step_size)
   3 = kp_deriv_euler (Amortized fused Stage 1 derivative + Euler in LDS)
   4 = kp_rk_update   (Fused Stage 2 derivative + RK2 + edges + update + tile mask)
   5 = kp_bathy_sync  (Update surface_w after bathymetry change; sync dry slots)
   6 = kp_init_dry    (Initialize surface_w[0..2] = bCenter, momentum[0..2] = 0)
*/
#ifndef PASS_MODE
#define PASS_MODE 0
#endif
/* EDGE_MODE: 0 = CppWalls, 1 = Walls, 2 = Drain */
#ifndef EDGE_MODE
#define EDGE_MODE 1
#endif
#ifndef FUSED_UPDATE
#define FUSED_UPDATE 0
#endif
#ifndef HAS_SNOW
#define HAS_SNOW 0
#endif
#ifndef USE_WATER_TEX
#define USE_WATER_TEX 0
#endif

layout(std430, binding = 0) buffer SimState {
	uint dt_min_bits;       /* IEEE-754 positive float bits updated via atomicMin */
	float step_size;        /* resolved dt for current sub-step */
	float safe_dt;          /* 0.8 * measured dt for amortized sub-steps */
	float remaining_time;   /* remaining frame simulation time */
	float requested_step;   /* upper bound on step 0 (total or total/N) */
	float attenuation;      /* pow(base_atten, step_size) */
	float constant_precip;  /* (deposit + global) * step_size */
	float snow_melt_step;   /* snow_melt * step_size */
	uint any_wet;           /* 1 if any cell has water/momentum/snow after step */
	uint active_tiles;      /* count of active wet tiles (profiling) */
	uint steps_taken;       /* sub-steps with step_size > 0 */
	uint _pad0;
} sim;

#if PASS_MODE == 1
layout(local_size_x = 1, local_size_y = 1, local_size_z = 1) in;

uniform int isFirstStep;
uniform float baseAttenuation;
uniform float precipRate;
uniform float snowMeltRate;
uniform float maxStepLimit;

void main()
	{
	if (sim.remaining_time <= 1.0e-8)
		{
		sim.step_size = 0.0;
		sim.attenuation = 1.0;
		sim.constant_precip = 0.0;
		sim.snow_melt_step = 0.0;
		return;
		}

	float dt;
	if (isFirstStep != 0)
		{
		float cfl = uintBitsToFloat(sim.dt_min_bits);
		cfl = min(cfl, maxStepLimit);
		dt = min(cfl, min(sim.requested_step, sim.remaining_time));
		sim.safe_dt = cfl * 0.8;
		}
	else
		{
		dt = min(sim.safe_dt, sim.remaining_time);
		}
	dt = max(dt, 0.0);
	sim.step_size = dt;
	sim.remaining_time = max(sim.remaining_time - dt, 0.0);
	sim.attenuation = dt > 0.0 ? pow(baseAttenuation, dt) : 1.0;
	sim.constant_precip = precipRate * dt;
	sim.snow_melt_step = snowMeltRate * dt;
	if (dt > 0.0)
		{
		sim.steps_taken += 1u;
		sim.any_wet = 0u;
		sim.active_tiles = 0u;
		}
	}

#else

layout(local_size_x = 16, local_size_y = 16, local_size_z = 1) in;

layout(std430, binding = 1) readonly buffer TileCoolPrev {
	uint coolPrev[];
};

layout(std430, binding = 2) buffer TileCoolNext {
	uint coolNext[];
};

uniform ivec2 qMax;
uniform ivec2 bMax;
uniform ivec2 tileGrid;

#if PASS_MODE == 5
uniform sampler2DRect oldBathymetrySampler;
uniform sampler2DRect newBathymetrySampler;
uniform sampler2DRect surfaceSampler;
layout(r32f, binding = 0) writeonly uniform image2DRect outSurfaceDst;
layout(r32f, binding = 1) writeonly uniform image2DRect outSurfaceScratch;

shared uint s_tile_wake;

float sampleCenter(sampler2DRect s, ivec2 p)
	{
	int xm1 = max(p.x - 1, 0);
	int x0 = min(p.x, bMax.x);
	int ym1 = max(p.y - 1, 0);
	int y0 = min(p.y, bMax.y);
	return (texelFetch(s, ivec2(xm1, ym1)).r +
	        texelFetch(s, ivec2(x0, ym1)).r +
	        texelFetch(s, ivec2(xm1, y0)).r +
	        texelFetch(s, ivec2(x0, y0)).r) * 0.25;
	}

void main()
	{
	if (gl_LocalInvocationIndex == 0u)
		s_tile_wake = 0u;
	barrier();

	ivec2 p = ivec2(gl_GlobalInvocationID.xy);
	if (p.x <= qMax.x && p.y <= qMax.y)
		{
		float bOld = sampleCenter(oldBathymetrySampler, p);
		float bNew = sampleCenter(newBathymetrySampler, p);
		float wOld = texelFetch(surfaceSampler, p).r;
		float h = max(wOld - bOld, 0.0);
		float wNew = h + bNew;
		imageStore(outSurfaceDst, p, vec4(wNew, 0.0, 0.0, 0.0));
		imageStore(outSurfaceScratch, p, vec4(wNew, 0.0, 0.0, 0.0));
		if (h > 1.0e-5 || abs(bNew - bOld) > 1.0e-6)
			atomicOr(s_tile_wake, 1u);
		}
	barrier();
	if (gl_LocalInvocationIndex == 0u)
		{
		int tid = int(gl_WorkGroupID.y) * tileGrid.x + int(gl_WorkGroupID.x);
		if (s_tile_wake != 0u)
			coolNext[tid] = 3u;
		}
	}

#elif PASS_MODE == 6
uniform sampler2DRect bathymetrySampler;
layout(r32f, binding = 0) writeonly uniform image2DRect outSurface0;
layout(r32f, binding = 1) writeonly uniform image2DRect outSurface1;
layout(r32f, binding = 2) writeonly uniform image2DRect outSurface2;
layout(rg32f, binding = 3) writeonly uniform image2DRect outMomentum0;
layout(rg32f, binding = 4) writeonly uniform image2DRect outMomentum1;
layout(rg32f, binding = 5) writeonly uniform image2DRect outMomentum2;

void main()
	{
	ivec2 p = ivec2(gl_GlobalInvocationID.xy);
	if (p.x <= qMax.x && p.y <= qMax.y)
		{
		int xm1 = max(p.x - 1, 0);
		int x0 = min(p.x, bMax.x);
		int ym1 = max(p.y - 1, 0);
		int y0 = min(p.y, bMax.y);
		float b = (texelFetch(bathymetrySampler, ivec2(xm1, ym1)).r +
		           texelFetch(bathymetrySampler, ivec2(x0, ym1)).r +
		           texelFetch(bathymetrySampler, ivec2(xm1, y0)).r +
		           texelFetch(bathymetrySampler, ivec2(x0, y0)).r) * 0.25;
		vec4 wv = vec4(b, 0.0, 0.0, 0.0);
		vec4 mv = vec4(0.0);
		imageStore(outSurface0, p, wv);
		imageStore(outSurface1, p, wv);
		imageStore(outSurface2, p, wv);
		imageStore(outMomentum0, p, mv);
		imageStore(outMomentum1, p, mv);
		imageStore(outMomentum2, p, mv);
		}
	if (gl_LocalInvocationIndex == 0u)
		{
		int tid = int(gl_WorkGroupID.y) * tileGrid.x + int(gl_WorkGroupID.x);
		coolNext[tid] = 0u;
		}
	}

#elif PASS_MODE == 2
uniform sampler2DRect surfaceSampler;
uniform sampler2DRect momentumSampler;
uniform sampler2DRect derivWSampler;
uniform sampler2DRect derivMSampler;
layout(r32f, binding = 0) writeonly uniform image2DRect outSurface;
layout(rg32f, binding = 1) writeonly uniform image2DRect outMomentum;

bool tileActiveCross()
	{
	int tx = int(gl_WorkGroupID.x);
	int ty = int(gl_WorkGroupID.y);
	int w = tileGrid.x;
	int h = tileGrid.y;
	uint m = coolPrev[ty * w + tx];
	if (tx > 0)     m |= coolPrev[ty * w + (tx - 1)];
	if (tx + 1 < w) m |= coolPrev[ty * w + (tx + 1)];
	if (ty > 0)     m |= coolPrev[(ty - 1) * w + tx];
	if (ty + 1 < h) m |= coolPrev[(ty + 1) * w + tx];
	return m != 0u;
	}

void main()
	{
	if (!tileActiveCross())
		return;
	ivec2 p = ivec2(gl_GlobalInvocationID.xy);
	if (p.x > qMax.x || p.y > qMax.y)
		return;
	float dt = sim.step_size;
	float w = texelFetch(surfaceSampler, p).r;
	vec2 m = texelFetch(momentumSampler, p).rg;
	if (dt > 0.0)
		{
		float dw = texelFetch(derivWSampler, p).r;
		vec2 dm = texelFetch(derivMSampler, p).rg;
		w = w + dw * dt;
		m = (m + dm * dt) * sim.attenuation;
		}
	imageStore(outSurface, p, vec4(w, 0.0, 0.0, 0.0));
	imageStore(outMomentum, p, vec4(m, 0.0, 0.0));
	}

#else

/* PASS_MODE 0 (deriv+cfl), 3 (deriv+euler), 4 (deriv+rk+update+mask) */
uniform vec2 halfCellSize;
uniform vec2 invCellSize;
uniform float halfTheta;
uniform float g;
uniform float halfG;
uniform float epsilon;
uniform float hDesing;
uniform vec2 maxPropagationSpeed;
uniform sampler2DRect bathymetrySampler;
uniform sampler2DRect surfaceSampler;
uniform sampler2DRect momentumSampler;

#if PASS_MODE == 4
uniform sampler2DRect surfaceOrigSampler;
uniform sampler2DRect momentumOrigSampler;
#if FUSED_UPDATE
#if HAS_SNOW
uniform sampler2DRect snowSampler;
uniform float snowLine;
layout(r32f, binding = 2) writeonly uniform image2DRect outSnow;
#endif
#if USE_WATER_TEX
uniform sampler2DRect waterSampler;
uniform ivec4 rainTileBounds;
#endif
#endif
#endif

layout(r32f, binding = 0) writeonly uniform image2DRect outSurface;
layout(rg32f, binding = 1) writeonly uniform image2DRect outMomentum;

/* 16x16 active tile + 2-cell halo = 20x20, padded to 21 to minimize bank conflicts. */
shared float s_w[20][21];
shared vec2  s_m[20][21];
shared float s_b[20][21];

#if PASS_MODE == 0
shared float s_dt[256];
#endif
#if PASS_MODE == 4
shared uint s_wet;
#endif

vec3 calcSlopeDelta(in vec3 q0, in vec3 q1, in vec3 q2, in float b0, in float b1)
	{
	vec3 d01 = (q1 - q0) * halfTheta;
	vec3 d02 = (q2 - q0) * 0.25;
	vec3 d12 = (q2 - q1) * halfTheta;

	vec3 dMin = min(min(d01, d02), d12);
	vec3 dMax = max(max(d01, d02), d12);

	vec3 delta;
	delta.x = dMin.x > 0.0 ? dMin.x : dMax.x < 0.0 ? dMax.x : 0.0;
	delta.y = dMin.y > 0.0 ? dMin.y : dMax.y < 0.0 ? dMax.y : 0.0;
	delta.z = dMin.z > 0.0 ? dMin.z : dMax.z < 0.0 ? dMax.z : 0.0;

	if (q1.x - delta.x < b0)
		delta.x = q1.x - b0;
	if (q1.x + delta.x < b1)
		delta.x = b1 - q1.x;

	return delta;
	}

vec2 calcUv(inout vec3 q, in float h)
	{
	if (h >= hDesing)
		return q.yz * (1.0 / h);
	float h2 = h * h;
	float h4 = h2 * h2;
	vec2 uv = q.yz * (1.41421356237309 * h / sqrt(h4 + max(h4, epsilon)));
	q.yz = uv * h;
	return uv;
	}

float calcPartialFluxX(in vec3 qe, in vec3 qw, in float bew, out vec3 fluxX)
	{
	float he = max(qe.x - bew, 0.0);
	float hw = max(qw.x - bew, 0.0);
	if (he == 0.0 && hw == 0.0)
		{
		fluxX = vec3(0.0);
		return 1.0e30;
		}

	vec2 uve = vec2(0.0);
	vec3 fe = vec3(0.0);
	float sghe = 0.0;
	if (he > 0.0)
		{
		uve = calcUv(qe, he);
		fe = vec3(qe.y, uve.x * qe.y + halfG * he * he, uve.y * qe.y);
		sghe = sqrt(g * he);
		}
	else
		qe.yz = vec2(0.0);

	vec2 uvw = vec2(0.0);
	vec3 fw = vec3(0.0);
	float sghw = 0.0;
	if (hw > 0.0)
		{
		uvw = calcUv(qw, hw);
		fw = vec3(qw.y, uvw.x * qw.y + halfG * hw * hw, uvw.y * qw.y);
		sghw = sqrt(g * hw);
		}
	else
		qw.yz = vec2(0.0);

	float ae = clamp(min(uve.x - sghe, uvw.x - sghw), -maxPropagationSpeed.x, 0.0);
	float aw = clamp(max(uve.x + sghe, uvw.x + sghw), 0.0, maxPropagationSpeed.x);

	float diff = aw - ae;
	fluxX = diff != 0.0 ? ((fe * aw - fw * ae) + (qw - qe) * (aw * ae)) * (1.0 / diff) : vec3(0.0);

#if PASS_MODE == 0
	float maxA = max(-ae, aw);
	return maxA > 0.0 ? halfCellSize.x / maxA : 1.0e30;
#else
	return 1.0e30;
#endif
	}

float calcPartialFluxY(in vec3 qn, in vec3 qs, in float bns, out vec3 fluxY)
	{
	float hn = max(qn.x - bns, 0.0);
	float hs = max(qs.x - bns, 0.0);
	if (hn == 0.0 && hs == 0.0)
		{
		fluxY = vec3(0.0);
		return 1.0e30;
		}

	vec2 uvn = vec2(0.0);
	vec3 fn = vec3(0.0);
	float sghn = 0.0;
	if (hn > 0.0)
		{
		uvn = calcUv(qn, hn);
		fn = vec3(qn.z, uvn.x * qn.z, uvn.y * qn.z + halfG * hn * hn);
		sghn = sqrt(g * hn);
		}
	else
		qn.yz = vec2(0.0);

	vec2 uvs = vec2(0.0);
	vec3 fs = vec3(0.0);
	float sghs = 0.0;
	if (hs > 0.0)
		{
		uvs = calcUv(qs, hs);
		fs = vec3(qs.z, uvs.x * qs.z, uvs.y * qs.z + halfG * hs * hs);
		sghs = sqrt(g * hs);
		}
	else
		qs.yz = vec2(0.0);

	float an = clamp(min(uvn.y - sghn, uvs.y - sghs), -maxPropagationSpeed.y, 0.0);
	float as = clamp(max(uvn.y + sghn, uvs.y + sghs), 0.0, maxPropagationSpeed.y);

	float diff = as - an;
	fluxY = diff != 0.0 ? ((fn * as - fs * an) + (qs - qn) * (as * an)) * (1.0 / diff) : vec3(0.0);

#if PASS_MODE == 0
	float maxA = max(-an, as);
	return maxA > 0.0 ? halfCellSize.y / maxA : 1.0e30;
#else
	return 1.0e30;
#endif
	}

void main()
	{
	int tx = int(gl_WorkGroupID.x);
	int ty = int(gl_WorkGroupID.y);
	int tw = tileGrid.x;
	int th = tileGrid.y;
	int tileIdx = ty * tw + tx;

	uint prevSelf = coolPrev[tileIdx];
	uint crossMask = prevSelf;
	if (tx > 0)      crossMask |= coolPrev[tileIdx - 1];
	if (tx + 1 < tw) crossMask |= coolPrev[tileIdx + 1];
	if (ty > 0)      crossMask |= coolPrev[tileIdx - tw];
	if (ty + 1 < th) crossMask |= coolPrev[tileIdx + tw];

	uint tid = gl_LocalInvocationIndex;
	ivec2 tileBase = ivec2(tx * 16, ty * 16);
	ivec2 p = tileBase + ivec2(gl_LocalInvocationID.xy);
	bool inBounds = (p.x <= qMax.x && p.y <= qMax.y);

#if PASS_MODE == 0 || PASS_MODE == 3
	if (crossMask == 0u)
		return;
#if PASS_MODE == 3
	float dt = sim.step_size;
	if (dt <= 0.0)
		{
		if (inBounds)
			{
			imageStore(outSurface, p, vec4(texelFetch(surfaceSampler, p).r, 0.0, 0.0, 0.0));
			imageStore(outMomentum, p, vec4(texelFetch(momentumSampler, p).rg, 0.0, 0.0));
			}
		return;
		}
#endif
#elif PASS_MODE == 4
	bool hasPrecip = false;
#if FUSED_UPDATE
#if USE_WATER_TEX
	ivec2 wg = ivec2(gl_WorkGroupID.xy);
	bool inRain = (wg.x >= rainTileBounds.x && wg.x <= rainTileBounds.z &&
	               wg.y >= rainTileBounds.y && wg.y <= rainTileBounds.w);
	hasPrecip = (sim.constant_precip > 0.0) || inRain;
#else
	hasPrecip = (sim.constant_precip > 0.0);
#endif
#endif
	if (crossMask == 0u && !hasPrecip)
		{
		if (tid == 0u)
			coolNext[tileIdx] = 0u;
		return;
		}
	float dt = sim.step_size;
	if (dt <= 0.0)
		{
		if (inBounds)
			{
			imageStore(outSurface, p, vec4(texelFetch(surfaceOrigSampler, p).r, 0.0, 0.0, 0.0));
			imageStore(outMomentum, p, vec4(texelFetch(momentumOrigSampler, p).rg, 0.0, 0.0));
#if FUSED_UPDATE && HAS_SNOW
			imageStore(outSnow, p, vec4(texelFetch(snowSampler, p).r, 0.0, 0.0, 0.0));
#endif
			}
		if (tid == 0u)
			{
			coolNext[tileIdx] = prevSelf;
			}
		return;
		}
	if (tid == 0u)
		s_wet = 0u;
#endif

	/* Cooperative 20x20 halo load into shared memory (400 elements across 256 threads). */
	for (uint idx = tid; idx < 400u; idx += 256u)
		{
		int sy = int(idx / 20u);
		int sx = int(idx - uint(sy) * 20u);
		ivec2 gp = tileBase + ivec2(sx - 2, sy - 2);
		ivec2 qp = clamp(gp, ivec2(0), qMax);
		ivec2 bp = clamp(gp, ivec2(0), bMax);
		s_w[sy][sx] = texelFetch(surfaceSampler, qp).r;
		s_m[sy][sx] = texelFetch(momentumSampler, qp).rg;
		s_b[sy][sx] = texelFetch(bathymetrySampler, bp).r;
		}
	barrier();

	float cellDt = 1.0e30;
	if (inBounds)
		{
		int cx = int(gl_LocalInvocationID.x) + 2;
		int cy = int(gl_LocalInvocationID.y) + 2;

		float b00 = s_b[cy - 1][cx - 1];
		float b10 = s_b[cy - 1][cx    ];
		float b01 = s_b[cy    ][cx - 1];
		float b11 = s_b[cy    ][cx    ];
		float b0 = (s_b[cy - 2][cx - 1] + s_b[cy - 2][cx    ]) * 0.5;
		float b1 = (b00 + b10) * 0.5;
		float b2 = (s_b[cy - 1][cx - 2] + s_b[cy    ][cx - 2]) * 0.5;
		float b3 = (b00 + b01) * 0.5;
		float b4 = (b10 + b11) * 0.5;
		float b5 = (s_b[cy - 1][cx + 1] + s_b[cy    ][cx + 1]) * 0.5;
		float b6 = (b01 + b11) * 0.5;
		float b7 = (s_b[cy + 1][cx - 1] + s_b[cy + 1][cx    ]) * 0.5;

		vec3 q0 = vec3(s_w[cy - 2][cx    ], s_m[cy - 2][cx    ]);
		vec3 q1 = vec3(s_w[cy - 1][cx    ], s_m[cy - 1][cx    ]);
		vec3 q2 = vec3(s_w[cy    ][cx - 2], s_m[cy    ][cx - 2]);
		vec3 q3 = vec3(s_w[cy    ][cx - 1], s_m[cy    ][cx - 1]);
		vec3 q4 = vec3(s_w[cy    ][cx    ], s_m[cy    ][cx    ]);
		vec3 q5 = vec3(s_w[cy    ][cx + 1], s_m[cy    ][cx + 1]);
		vec3 q6 = vec3(s_w[cy    ][cx + 2], s_m[cy    ][cx + 2]);
		vec3 q7 = vec3(s_w[cy + 1][cx    ], s_m[cy + 1][cx    ]);
		vec3 q8 = vec3(s_w[cy + 2][cx    ], s_m[cy + 2][cx    ]);

		vec3 q1n = q1 + calcSlopeDelta(q0, q1, q4, b0, b1);
		vec3 q3e = q3 + calcSlopeDelta(q2, q3, q4, b2, b3);
		vec3 q4x = calcSlopeDelta(q3, q4, q5, b3, b4);
		vec3 q4y = calcSlopeDelta(q1, q4, q7, b1, b6);
		vec3 q5w = q5 - calcSlopeDelta(q4, q5, q6, b4, b5);
		vec3 q7s = q7 - calcSlopeDelta(q4, q7, q8, b6, b7);
		vec3 q4w = q4 - q4x;
		vec3 q4e = q4 + q4x;
		vec3 q4s = q4 - q4y;
		vec3 q4n = q4 + q4y;

		vec3 fluxXw, fluxXe, fluxYs, fluxYn;
		float dtW = calcPartialFluxX(q3e, q4w, b3, fluxXw);
		float dtE = calcPartialFluxX(q4e, q5w, b4, fluxXe);
		float dtS = calcPartialFluxY(q1n, q4s, b1, fluxYs);
		float dtN = calcPartialFluxY(q4n, q7s, b6, fluxYn);
		cellDt = min(min(dtW, dtE), min(dtS, dtN));

		float bCenter = (b3 + b4) * 0.5;
		float h = max(q4.x - bCenter, 0.0);

		vec3 deriv = -((fluxXe - fluxXw) * invCellSize.x + (fluxYn - fluxYs) * invCellSize.y);
		if (h > 0.0)
			deriv += vec3(0.0, -g * h * (b4 - b3) * invCellSize.x, -g * h * (b6 - b1) * invCellSize.y);

#if PASS_MODE == 0
		imageStore(outSurface, p, vec4(deriv.x, 0.0, 0.0, 0.0));
		imageStore(outMomentum, p, vec4(deriv.yz, 0.0, 0.0));
#elif PASS_MODE == 3
		vec3 newQ = q4 + deriv * dt;
		newQ.yz *= sim.attenuation;
		imageStore(outSurface, p, vec4(newQ.x, 0.0, 0.0, 0.0));
		imageStore(outMomentum, p, vec4(newQ.yz, 0.0, 0.0));
#elif PASS_MODE == 4
		vec3 qOrig = vec3(texelFetch(surfaceOrigSampler, p).r, texelFetch(momentumOrigSampler, p).rg);
		vec3 newQ = (qOrig + q4 + deriv * dt) * 0.5;
		newQ.yz *= sim.attenuation;

#if EDGE_MODE == 1
		if (p.x == 0 || p.y == 0 || p.x == qMax.x || p.y == qMax.y)
			newQ.yz = vec2(0.0);
#elif EDGE_MODE == 2
		if (p.x == 0 || p.y == 0 || p.x == qMax.x || p.y == qMax.y)
			newQ = vec3(bCenter, 0.0, 0.0);
#endif

		float snowVal = 0.0;
#if FUSED_UPDATE
		float hOld = newQ.x - bCenter;
#if USE_WATER_TEX
		float precip = texelFetch(waterSampler, p).r * dt;
#else
		float precip = sim.constant_precip;
#endif
		float dWater = precip;
#if HAS_SNOW
		float s = texelFetch(snowSampler, p).r;
		float dSnow = precip * 4.0;
		if (precip > 0.0)
			{
			float waterSnowFactor = smoothstep(snowLine - 0.25, snowLine + 0.25, bCenter);
			dWater = dWater * (1.0 - waterSnowFactor);
			dSnow = dSnow * waterSnowFactor;
			}
		float snowMeltAmount = min(sim.snow_melt_step, s);
		dSnow = dSnow - snowMeltAmount;
		dWater = dWater + snowMeltAmount * 0.25;
		s = max(s + dSnow, 0.0);
		snowVal = s;
		imageStore(outSnow, p, vec4(s, 0.0, 0.0, 0.0));
#endif
		if (dWater >= 0.0)
			{
			newQ.x = (hOld + dWater) + bCenter;
			}
		else
			{
			float hNew = max(hOld + dWater, 0.0);
			newQ.x = hNew + bCenter;
			newQ.yz = hOld > 0.0 ? newQ.yz * (hNew / hOld) : vec2(0.0, 0.0);
			}
#endif
		imageStore(outSurface, p, vec4(newQ.x, 0.0, 0.0, 0.0));
		imageStore(outMomentum, p, vec4(newQ.yz, 0.0, 0.0));

		float depthOut = newQ.x - bCenter;
		if (depthOut > 1.0e-5 || abs(newQ.y) + abs(newQ.z) > 1.0e-5 || snowVal > 1.0e-5)
			atomicOr(s_wet, 1u);
#endif
		}

#if PASS_MODE == 0
	s_dt[tid] = cellDt;
	barrier();
	for (uint stride = 128u; stride > 0u; stride >>= 1u)
		{
		if (tid < stride)
			s_dt[tid] = min(s_dt[tid], s_dt[tid + stride]);
		barrier();
		}
	if (tid == 0u && s_dt[0] < 1.0e29)
		{
		atomicMin(sim.dt_min_bits, floatBitsToUint(max(s_dt[0], 1.0e-7)));
		}
#elif PASS_MODE == 4
	barrier();
	if (tid == 0u)
		{
		uint nextCool = (s_wet != 0u) ? 3u : (prevSelf > 0u ? prevSelf - 1u : 0u);
		coolNext[tileIdx] = nextCool;
		if (s_wet != 0u)
			{
			atomicOr(sim.any_wet, 1u);
			atomicAdd(sim.active_tiles, 1u);
			}
		}
#endif
	}
#endif
#endif
