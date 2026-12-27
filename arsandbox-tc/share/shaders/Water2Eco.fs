/***********************************************************************
Water2Eco - Bates et al. (2010) / de Almeida et al. (2012) Local
Inertial shallow-water solver (OpenGL 3.3 Core).
Drops convective acceleration and minmod slope reconstruction for
ultra-low GPU cost while keeping exact closed-box mass conservation
and exact lake-at-rest well-balancing.
Copyright (C) 2026 the AR Sandbox TC authors (GPL 2+).

This program is free software; you can redistribute it and/or modify it
under the terms of the GNU General Public License as published by the
Free Software Foundation; either version 2 of the License, or (at your
option) any later version.
***********************************************************************/

/* PASS_MODE:
   0 = eco_flux      (Update staggered East/North face discharges qx, qy)
   1 = eco_depth     (Continuity height update + optional precip/snow)
   2 = eco_max_depth (8x8 reduction of max water depth for simple CFL)
*/
#ifndef PASS_MODE
#define PASS_MODE 0
#endif
/* EDGE_MODE: 1 = Walls (closed), 2 = Drain (open) */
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

uniform ivec2 bMax;
uniform ivec2 qMax;

float cellBathy(sampler2DRect s, ivec2 p)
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

#if PASS_MODE == 0
uniform vec2 cellSize;
uniform vec2 invCellSize;
uniform float g;
uniform float stepSize;
uniform float attenuation;
uniform sampler2DRect bathymetrySampler;
uniform sampler2DRect surfaceSampler;
uniform sampler2DRect momentumSampler;

layout(location=0) out vec2 outMomentum;

float updateFace(float qPrev, float qL, float qR, float w0, float w1, float b0, float b1, float cs, float invCs)
	{
	float hFlow = max(max(w0, w1) - max(b0, b1), 0.0);
	if (hFlow <= 1.0e-5)
		return 0.0;

	/* de Almeida et al. (2012) spatial averaging (theta = 0.85) suppresses checkerboard modes. */
	float qSmooth = 0.85 * qPrev + 0.075 * (qL + qR);
	float slope = (w1 - w0) * invCs;
	/* Lightweight Manning-like drag term keeps steep slopes stable without killing waves. */
	float drag = 1.0 + g * stepSize * 0.0025 * abs(qSmooth) / pow(max(hFlow, 0.02), 1.6667);
	float qNew = ((qSmooth - g * stepSize * hFlow * slope) / drag) * attenuation;

	/* Strict positivity & wave-speed limiter preserves exact conservation (outflow <= cell volume / 4). */
	float h0 = max(w0 - b0, 0.0);
	float h1 = max(w1 - b1, 0.0);
	float waveCap = sqrt(g * hFlow) * hFlow * 1.25;
	if (qNew > 0.0)
		{
		float maxOut = min(h0 * cs * (0.24 / max(stepSize, 1.0e-6)), waveCap);
		qNew = min(qNew, maxOut);
		}
	else if (qNew < 0.0)
		{
		float maxOut = min(h1 * cs * (0.24 / max(stepSize, 1.0e-6)), waveCap);
		qNew = max(qNew, -maxOut);
		}
	return qNew;
	}

void main()
	{
	ivec2 p = ivec2(gl_FragCoord.xy);
	float wC = texelFetch(surfaceSampler, p).r;
	float bC = cellBathy(bathymetrySampler, p);
	vec2 qC = texelFetch(momentumSampler, p).rg;

	/* East face discharge qx(p) between p and (p.x+1, p.y). */
	float qx = 0.0;
	if (p.x < qMax.x)
		{
		ivec2 pE = ivec2(p.x + 1, p.y);
		float wE = texelFetch(surfaceSampler, pE).r;
		float bE = cellBathy(bathymetrySampler, pE);
		float qW = p.x > 0 ? texelFetch(momentumSampler, ivec2(p.x - 1, p.y)).r : 0.0;
		float qEE = p.x + 1 < qMax.x ? texelFetch(momentumSampler, pE).r : 0.0;
		qx = updateFace(qC.x, qW, qEE, wC, wE, bC, bE, cellSize.x, invCellSize.x);
		}

	/* North face discharge qy(p) between p and (p.x, p.y+1). */
	float qy = 0.0;
	if (p.y < qMax.y)
		{
		ivec2 pN = ivec2(p.x, p.y + 1);
		float wN = texelFetch(surfaceSampler, pN).r;
		float bN = cellBathy(bathymetrySampler, pN);
		float qS = p.y > 0 ? texelFetch(momentumSampler, ivec2(p.x, p.y - 1)).g : 0.0;
		float qNN = p.y + 1 < qMax.y ? texelFetch(momentumSampler, pN).g : 0.0;
		qy = updateFace(qC.y, qS, qNN, wC, wN, bC, bN, cellSize.y, invCellSize.y);
		}

	outMomentum = vec2(qx, qy);
	}

#elif PASS_MODE == 1
uniform vec2 invCellSize;
uniform float stepSize;
uniform sampler2DRect bathymetrySampler;
uniform sampler2DRect surfaceSampler;
uniform sampler2DRect momentumSampler;
#if FUSED_UPDATE
#if HAS_SNOW
uniform sampler2DRect snowSampler;
uniform float snowLine;
uniform float snowMelt;
layout(location=1) out float outSnow;
#endif
#if USE_WATER_TEX
uniform sampler2DRect waterSampler;
#else
uniform float constantPrecip;
#endif
#endif

layout(location=0) out float outSurface;

void main()
	{
	ivec2 p = ivec2(gl_FragCoord.xy);
	float bC = cellBathy(bathymetrySampler, p);

#if EDGE_MODE == 2
	if (p.x == 0 || p.y == 0 || p.x == qMax.x || p.y == qMax.y)
		{
		outSurface = bC;
#if FUSED_UPDATE && HAS_SNOW
		outSnow = 0.0;
#endif
		return;
		}
#endif

	float wOld = texelFetch(surfaceSampler, p).r;
	float hOld = max(wOld - bC, 0.0);

	vec2 qEN = texelFetch(momentumSampler, p).rg;
	float qW = p.x > 0 ? texelFetch(momentumSampler, ivec2(p.x - 1, p.y)).r : 0.0;
	float qS = p.y > 0 ? texelFetch(momentumSampler, ivec2(p.x, p.y - 1)).g : 0.0;
	float qE = p.x < qMax.x ? qEN.x : 0.0;
	float qN = p.y < qMax.y ? qEN.y : 0.0;

	float hNew = max(hOld + stepSize * ((qW - qE) * invCellSize.x + (qS - qN) * invCellSize.y), 0.0);

#if FUSED_UPDATE
#if USE_WATER_TEX
	float precip = texelFetch(waterSampler, p).r * stepSize;
#else
	float precip = constantPrecip;
#endif
	float dWater = precip;
#if HAS_SNOW
	float s = texelFetch(snowSampler, p).r;
	float dSnow = precip * 4.0;
	if (precip > 0.0)
		{
		float waterSnowFactor = smoothstep(snowLine - 0.25, snowLine + 0.25, bC);
		dWater = dWater * (1.0 - waterSnowFactor);
		dSnow = dSnow * waterSnowFactor;
		}
	float snowMeltAmount = min(snowMelt, s);
	dSnow = dSnow - snowMeltAmount;
	dWater = dWater + snowMeltAmount * 0.25;
	s = max(s + dSnow, 0.0);
	outSnow = s;
#endif
	hNew = max(hNew + dWater, 0.0);
#endif

	outSurface = bC + hNew;
	}

#else
/* PASS_MODE == 2: 8x8 max-depth reduction for CFL dt = 0.7 * min(dx, dy) / sqrt(g * maxH). */
uniform ivec2 maxCoord;
uniform sampler2DRect bathymetrySampler;
uniform sampler2DRect surfaceSampler;
uniform int fromSurface;

layout(location=0) out float outMaxH;

void main()
	{
	ivec2 base = ivec2(gl_FragCoord.xy) * 8;
	float maxH = 0.0;
	for (int dy = 0; dy < 8; ++dy)
		{
		int y = min(base.y + dy, maxCoord.y);
		for (int dx = 0; dx < 8; ++dx)
			{
			ivec2 c = ivec2(min(base.x + dx, maxCoord.x), y);
			float v;
			if (fromSurface != 0)
				v = max(texelFetch(surfaceSampler, c).r - cellBathy(bathymetrySampler, c), 0.0);
			else
				v = texelFetch(surfaceSampler, c).r;
			maxH = max(maxH, v);
			}
		}
	outMaxH = maxH;
	}
#endif
