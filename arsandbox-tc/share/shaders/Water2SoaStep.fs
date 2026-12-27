/***********************************************************************
Water2SoaStep - Structure-of-Arrays (R32F surface + RG32F momentum)
Kurganov-Petrova RK2 shallow-water fragment shader (OpenGL 3.3 Core).
Eliminates the unused RGBA32F alpha channel (-25% traffic), drops snow
MRT when snow is inactive, reads local rain rate once per frame, and
outputs CFL step size into a 4-byte R32F target on step 0.
Copyright (C) 2026 the AR Sandbox TC authors. Based on
Water2SlopeAndFluxAndDerivativeShader.fs by Oliver Kreylos (GPL 2+).

This file is part of AR Sandbox TC.

This program is free software; you can redistribute it and/or modify it
under the terms of the GNU General Public License as published by the
Free Software Foundation; either version 2 of the License, or (at your
option) any later version.
***********************************************************************/

/* STEP_MODE:
   0 = derivative + CFL (outputs: loc0 derivW R32F, loc1 derivM RG32F, loc2 dt R32F)
   1 = fused derivative + Euler (outputs: loc0 newW R32F, loc1 newM RG32F)
   2 = fused derivative + RK2 + edge boundary (+ optional precip/snow)
   3 = standalone Euler from derivW/derivM (outputs: loc0 newW, loc1 newM)
   4 = bathymetry update (outputs: loc0 newW R32F only)
   5 = init dry surface (outputs: loc0 bCenter R32F, loc1 vec2(0) RG32F)
*/
#ifndef STEP_MODE
#define STEP_MODE 0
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

uniform ivec2 bMax;
uniform ivec2 qMax;

#if STEP_MODE == 4
uniform sampler2DRect oldBathymetrySampler;
uniform sampler2DRect newBathymetrySampler;
uniform sampler2DRect surfaceSampler;
layout(location=0) out float outSurface;

float cellBathy(sampler2DRect s, ivec2 p)
	{
	int xm1=max(p.x-1,0);
	int x0=min(p.x,bMax.x);
	int ym1=max(p.y-1,0);
	int y0=min(p.y,bMax.y);
	return (texelFetch(s,ivec2(xm1,ym1)).r+
	        texelFetch(s,ivec2(x0,ym1)).r+
	        texelFetch(s,ivec2(xm1,y0)).r+
	        texelFetch(s,ivec2(x0,y0)).r)*0.25;
	}

void main()
	{
	ivec2 p=ivec2(gl_FragCoord.xy);
	float bOld=cellBathy(oldBathymetrySampler,p);
	float bNew=cellBathy(newBathymetrySampler,p);
	float wOld=texelFetch(surfaceSampler,p).r;
	outSurface=max(wOld-bOld,0.0)+bNew;
	}

#elif STEP_MODE == 5
uniform sampler2DRect bathymetrySampler;
layout(location=0) out float outSurface;
layout(location=1) out vec2 outMomentum;

void main()
	{
	ivec2 p=ivec2(gl_FragCoord.xy);
	int xm1=max(p.x-1,0);
	int x0=min(p.x,bMax.x);
	int ym1=max(p.y-1,0);
	int y0=min(p.y,bMax.y);
	float b=(texelFetch(bathymetrySampler,ivec2(xm1,ym1)).r+
	         texelFetch(bathymetrySampler,ivec2(x0,ym1)).r+
	         texelFetch(bathymetrySampler,ivec2(xm1,y0)).r+
	         texelFetch(bathymetrySampler,ivec2(x0,y0)).r)*0.25;
	outSurface=b;
	outMomentum=vec2(0.0);
	}

#elif STEP_MODE == 3
uniform float stepSize;
uniform float attenuation;
uniform sampler2DRect surfaceSampler;
uniform sampler2DRect momentumSampler;
uniform sampler2DRect derivWSampler;
uniform sampler2DRect derivMSampler;

layout(location=0) out float outSurface;
layout(location=1) out vec2 outMomentum;

void main()
	{
	ivec2 p=ivec2(gl_FragCoord.xy);
	float w=texelFetch(surfaceSampler,p).r;
	vec2 m=texelFetch(momentumSampler,p).rg;
	float dw=texelFetch(derivWSampler,p).r;
	vec2 dm=texelFetch(derivMSampler,p).rg;
	outSurface=w+dw*stepSize;
	outMomentum=(m+dm*stepSize)*attenuation;
	}

#else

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

#if STEP_MODE != 0
uniform float stepSize;
uniform float attenuation;
#endif

#if STEP_MODE == 2
uniform sampler2DRect surfaceOrigSampler;
uniform sampler2DRect momentumOrigSampler;
#if FUSED_UPDATE
#if HAS_SNOW
uniform sampler2DRect snowSampler;
uniform float snowLine;
uniform float snowMelt;
#endif
#if USE_WATER_TEX
uniform sampler2DRect waterSampler;
#else
uniform float constantPrecip;
#endif
#endif
#endif

layout(location=0) out float outSurface;
layout(location=1) out vec2 outMomentum;
#if STEP_MODE == 0
layout(location=2) out float outCfl;
#elif STEP_MODE == 2 && FUSED_UPDATE && HAS_SNOW
layout(location=2) out float outSnow;
#endif

vec3 fetchQ(ivec2 c)
	{
	return vec3(texelFetch(surfaceSampler,c).r, texelFetch(momentumSampler,c).rg);
	}

vec3 calcSlopeDelta(in vec3 q0,in vec3 q1,in vec3 q2,in float b0,in float b1)
	{
	vec3 d01=(q1-q0)*halfTheta;
	vec3 d02=(q2-q0)*0.25;
	vec3 d12=(q2-q1)*halfTheta;

	vec3 dMin=min(min(d01,d02),d12);
	vec3 dMax=max(max(d01,d02),d12);

	vec3 delta;
	delta.x=dMin.x>0.0?dMin.x:dMax.x<0.0?dMax.x:0.0;
	delta.y=dMin.y>0.0?dMin.y:dMax.y<0.0?dMax.y:0.0;
	delta.z=dMin.z>0.0?dMin.z:dMax.z<0.0?dMax.z:0.0;

	if(q1.x-delta.x<b0)
		delta.x=q1.x-b0;
	if(q1.x+delta.x<b1)
		delta.x=b1-q1.x;

	return delta;
	}

vec2 calcUv(inout vec3 q,in float h)
	{
	if(h>=hDesing)
		return q.yz*(1.0/h);
	float h2=h*h;
	float h4=h2*h2;
	vec2 uv=q.yz*(1.41421356237309*h/sqrt(h4+max(h4,epsilon)));
	q.yz=uv*h;
	return uv;
	}

float calcPartialFluxX(in vec3 qe,in vec3 qw,in float bew,out vec3 fluxX)
	{
	float he=max(qe.x-bew,0.0);
	float hw=max(qw.x-bew,0.0);
	if(he==0.0&&hw==0.0)
		{
		fluxX=vec3(0.0);
		return 1.0e30;
		}

	vec2 uve=vec2(0.0);
	vec3 fe=vec3(0.0);
	float sghe=0.0;
	if(he>0.0)
		{
		uve=calcUv(qe,he);
		fe=vec3(qe.y,uve.x*qe.y+halfG*he*he,uve.y*qe.y);
		sghe=sqrt(g*he);
		}
	else
		qe.yz=vec2(0.0);

	vec2 uvw=vec2(0.0);
	vec3 fw=vec3(0.0);
	float sghw=0.0;
	if(hw>0.0)
		{
		uvw=calcUv(qw,hw);
		fw=vec3(qw.y,uvw.x*qw.y+halfG*hw*hw,uvw.y*qw.y);
		sghw=sqrt(g*hw);
		}
	else
		qw.yz=vec2(0.0);

	float ae=clamp(min(uve.x-sghe,uvw.x-sghw),-maxPropagationSpeed.x,0.0);
	float aw=clamp(max(uve.x+sghe,uvw.x+sghw),0.0,maxPropagationSpeed.x);

	float diff=aw-ae;
	fluxX=diff!=0.0?((fe*aw-fw*ae)+(qw-qe)*(aw*ae))*(1.0/diff):vec3(0.0);

#if STEP_MODE == 0
	float maxA=max(-ae,aw);
	return maxA>0.0?halfCellSize.x/maxA:1.0e30;
#else
	return 1.0e30;
#endif
	}

float calcPartialFluxY(in vec3 qn,in vec3 qs,in float bns,out vec3 fluxY)
	{
	float hn=max(qn.x-bns,0.0);
	float hs=max(qs.x-bns,0.0);
	if(hn==0.0&&hs==0.0)
		{
		fluxY=vec3(0.0);
		return 1.0e30;
		}

	vec2 uvn=vec2(0.0);
	vec3 fn=vec3(0.0);
	float sghn=0.0;
	if(hn>0.0)
		{
		uvn=calcUv(qn,hn);
		fn=vec3(qn.z,uvn.x*qn.z,uvn.y*qn.z+halfG*hn*hn);
		sghn=sqrt(g*hn);
		}
	else
		qn.yz=vec2(0.0);

	vec2 uvs=vec2(0.0);
	vec3 fs=vec3(0.0);
	float sghs=0.0;
	if(hs>0.0)
		{
		uvs=calcUv(qs,hs);
		fs=vec3(qs.z,uvs.x*qs.z,uvs.y*qs.z+halfG*hs*hs);
		sghs=sqrt(g*hs);
		}
	else
		qs.yz=vec2(0.0);

	float an=clamp(min(uvn.y-sghn,uvs.y-sghs),-maxPropagationSpeed.y,0.0);
	float as=clamp(max(uvn.y+sghn,uvs.y+sghs),0.0,maxPropagationSpeed.y);

	float diff=as-an;
	fluxY=diff!=0.0?((fn*as-fs*an)+(qs-qn)*(as*an))*(1.0/diff):vec3(0.0);

#if STEP_MODE == 0
	float maxA=max(-an,as);
	return maxA>0.0?halfCellSize.y/maxA:1.0e30;
#else
	return 1.0e30;
#endif
	}

void main()
	{
	ivec2 p=ivec2(gl_FragCoord.xy);

	int bxm2=max(p.x-2,0);
	int bxm1=max(p.x-1,0);
	int bx0=min(p.x,bMax.x);
	int bxp1=min(p.x+1,bMax.x);
	int bym2=max(p.y-2,0);
	int bym1=max(p.y-1,0);
	int by0=min(p.y,bMax.y);
	int byp1=min(p.y+1,bMax.y);

	float b00=texelFetch(bathymetrySampler,ivec2(bxm1,bym1)).r;
	float b10=texelFetch(bathymetrySampler,ivec2(bx0,bym1)).r;
	float b01=texelFetch(bathymetrySampler,ivec2(bxm1,by0)).r;
	float b11=texelFetch(bathymetrySampler,ivec2(bx0,by0)).r;
	float b0=(texelFetch(bathymetrySampler,ivec2(bxm1,bym2)).r+texelFetch(bathymetrySampler,ivec2(bx0,bym2)).r)*0.5;
	float b1=(b00+b10)*0.5;
	float b2=(texelFetch(bathymetrySampler,ivec2(bxm2,bym1)).r+texelFetch(bathymetrySampler,ivec2(bxm2,by0)).r)*0.5;
	float b3=(b00+b01)*0.5;
	float b4=(b10+b11)*0.5;
	float b5=(texelFetch(bathymetrySampler,ivec2(bxp1,bym1)).r+texelFetch(bathymetrySampler,ivec2(bxp1,by0)).r)*0.5;
	float b6=(b01+b11)*0.5;
	float b7=(texelFetch(bathymetrySampler,ivec2(bxm1,byp1)).r+texelFetch(bathymetrySampler,ivec2(bx0,byp1)).r)*0.5;

	int qxm2=max(p.x-2,0);
	int qxm1=max(p.x-1,0);
	int qxp1=min(p.x+1,qMax.x);
	int qxp2=min(p.x+2,qMax.x);
	int qym2=max(p.y-2,0);
	int qym1=max(p.y-1,0);
	int qyp1=min(p.y+1,qMax.y);
	int qyp2=min(p.y+2,qMax.y);

	vec3 q0=fetchQ(ivec2(p.x,qym2));
	vec3 q1=fetchQ(ivec2(p.x,qym1));
	vec3 q2=fetchQ(ivec2(qxm2,p.y));
	vec3 q3=fetchQ(ivec2(qxm1,p.y));
	vec3 q4=fetchQ(p);
	vec3 q5=fetchQ(ivec2(qxp1,p.y));
	vec3 q6=fetchQ(ivec2(qxp2,p.y));
	vec3 q7=fetchQ(ivec2(p.x,qyp1));
	vec3 q8=fetchQ(ivec2(p.x,qyp2));

	vec3 q1n=q1+calcSlopeDelta(q0,q1,q4,b0,b1);
	vec3 q3e=q3+calcSlopeDelta(q2,q3,q4,b2,b3);
	vec3 q4x=calcSlopeDelta(q3,q4,q5,b3,b4);
	vec3 q4y=calcSlopeDelta(q1,q4,q7,b1,b6);
	vec3 q5w=q5-calcSlopeDelta(q4,q5,q6,b4,b5);
	vec3 q7s=q7-calcSlopeDelta(q4,q7,q8,b6,b7);
	vec3 q4w=q4-q4x;
	vec3 q4e=q4+q4x;
	vec3 q4s=q4-q4y;
	vec3 q4n=q4+q4y;

	vec3 fluxXw,fluxXe,fluxYs,fluxYn;
	float dtW=calcPartialFluxX(q3e,q4w,b3,fluxXw);
	float dtE=calcPartialFluxX(q4e,q5w,b4,fluxXe);
	float dtS=calcPartialFluxY(q1n,q4s,b1,fluxYs);
	float dtN=calcPartialFluxY(q4n,q7s,b6,fluxYn);

	float bCenter=(b3+b4)*0.5;
	float h=max(q4.x-bCenter,0.0);

	vec3 deriv=-((fluxXe-fluxXw)*invCellSize.x+(fluxYn-fluxYs)*invCellSize.y);
	if(h>0.0)
		deriv+=vec3(0.0,-g*h*(b4-b3)*invCellSize.x,-g*h*(b6-b1)*invCellSize.y);

#if STEP_MODE == 0
	outSurface=deriv.x;
	outMomentum=deriv.yz;
	outCfl=min(min(dtW,dtE),min(dtS,dtN));
#elif STEP_MODE == 1
	vec3 newQ=q4+deriv*stepSize;
	newQ.yz*=attenuation;
	outSurface=newQ.x;
	outMomentum=newQ.yz;
#else
	vec3 qOrig=vec3(texelFetch(surfaceOrigSampler,p).r, texelFetch(momentumOrigSampler,p).rg);
	vec3 newQ=(qOrig+q4+deriv*stepSize)*0.5;
	newQ.yz*=attenuation;

#if EDGE_MODE == 1
	if(p.x==0||p.y==0||p.x==qMax.x||p.y==qMax.y)
		newQ.yz=vec2(0.0);
#elif EDGE_MODE == 2
	if(p.x==0||p.y==0||p.x==qMax.x||p.y==qMax.y)
		newQ=vec3(bCenter,0.0,0.0);
#endif

#if FUSED_UPDATE
	float hOld=newQ.x-bCenter;
#if USE_WATER_TEX
	/* waterSampler stores precipitation rate in cm/s (drawn once per frame). */
	float precip=texelFetch(waterSampler,p).r*stepSize;
#else
	float precip=constantPrecip;
#endif
	float dWater=precip;
#if HAS_SNOW
	float s=texelFetch(snowSampler,p).r;
	float dSnow=precip*4.0;
	if(precip>0.0)
		{
		float waterSnowFactor=smoothstep(snowLine-0.25,snowLine+0.25,bCenter);
		dWater=dWater*(1.0-waterSnowFactor);
		dSnow=dSnow*waterSnowFactor;
		}
	float snowMeltAmount=min(snowMelt,s);
	dSnow=dSnow-snowMeltAmount;
	dWater=dWater+snowMeltAmount*0.25;
	s=max(s+dSnow,0.0);
#endif
	if(dWater>=0.0)
		{
		newQ.x=(hOld+dWater)+bCenter;
		}
	else
		{
		float hNew=max(hOld+dWater,0.0);
		newQ.x=hNew+bCenter;
		newQ.yz=hOld>0.0?newQ.yz*(hNew/hOld):vec2(0.0,0.0);
		}
	outSurface=newQ.x;
	outMomentum=newQ.yz;
#if HAS_SNOW
	outSnow=s;
#endif
#else
	outSurface=newQ.x;
	outMomentum=newQ.yz;
#endif
#endif
	}
#endif
