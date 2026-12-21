/***********************************************************************
Water2SlopeAndFluxAndDerivativeShader - Shader to compute the temporal
derivative of the conserved quantities directly from spatial partial
derivatives, bypassing the separate partial flux computation.
Optionally fuses the Euler step (STEP_MODE == 1) or the Runge-Kutta +
edge boundary + water/snow update (STEP_MODE == 2) so amortized
sub-steps run in 2 passes total with zero intermediate derivative traffic.
Copyright (c) 2012-2025 Oliver Kreylos
Upgraded to GLSL 3.30 core for AR Sandbox TC, 2026.

This file is part of the Augmented Reality Sandbox (SARndbox).

The Augmented Reality Sandbox is free software; you can redistribute it
and/or modify it under the terms of the GNU General Public License as
published by the Free Software Foundation; either version 2 of the
License, or (at your option) any later version.

The Augmented Reality Sandbox is distributed in the hope that it will be
useful, but WITHOUT ANY WARRANTY; without even the implied warranty of
MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the GNU
General Public License for more details.

You should have received a copy of the GNU General Public License along
with the Augmented Reality Sandbox; if not, write to the Free Software
Foundation, Inc., 59 Temple Place, Suite 330, Boston, MA 02111-1307 USA
***********************************************************************/

/* STEP_MODE: 0 = derivative only (with optional CFL in .a), 1 = fused derivative+Euler, 2 = fused derivative+RK+boundary(+update) */
#ifndef STEP_MODE
#define STEP_MODE 0
#endif
#ifndef MEASURE_STEP
#define MEASURE_STEP 1
#endif
#ifndef EXACT_G1
#define EXACT_G1 0
#endif
/* EDGE_MODE: 0 = CppWalls, 1 = Walls, 2 = Drain (used when STEP_MODE == 2) */
#ifndef EDGE_MODE
#define EDGE_MODE 1
#endif
/* FUSED_UPDATE: 0 = RK + edge boundary only, 1 = fused with water/snow update (used when STEP_MODE == 2) */
#ifndef FUSED_UPDATE
#define FUSED_UPDATE 0
#endif
/* USE_WATER_TEX: 0 = scalar constantPrecip, 1 = sample waterSampler (used when STEP_MODE == 2 && FUSED_UPDATE == 1) */
#ifndef USE_WATER_TEX
#define USE_WATER_TEX 0
#endif

uniform vec2 cellSize;
uniform vec2 halfCellSize;
uniform vec2 invCellSize;
uniform float theta;
uniform float halfTheta;
uniform float g;
uniform float halfG;
uniform float epsilon;
uniform float hDesing;
uniform vec2 maxPropagationSpeed;
uniform ivec2 bMax;
uniform ivec2 qMax;
uniform sampler2DRect bathymetrySampler;
uniform sampler2DRect quantitySampler;

#if STEP_MODE != 0
uniform float stepSize;
uniform float attenuation;
#endif

#if STEP_MODE == 2
uniform sampler2DRect quantityOrigSampler;
#if FUSED_UPDATE
uniform sampler2DRect snowSampler;
uniform float snowLine;
uniform float snowMelt;
#if USE_WATER_TEX
uniform sampler2DRect waterSampler;
#else
uniform float constantPrecip;
#endif
layout(location=0) out vec4 fragData0;
layout(location=1) out vec4 fragData1;
#else
out vec4 fragColor;
#endif
#else
out vec4 fragColor;
#endif

#if EXACT_G1
vec3 calcSlopeDelta(in vec3 q0,in vec3 q1,in vec3 q2,in float cs,in float b0,in float b1)
	{
	/* Calculate the left, central, and right differences (original G1 operation order): */
	vec3 d01=(q1-q0)*(theta/cs);
	vec3 d02=(q2-q0)/(2.0*cs);
	vec3 d12=(q2-q1)*(theta/cs);

	/* Calculate the component-wise intervals: */
	vec3 dMin=min(min(d01,d02),d12);
	vec3 dMax=max(max(d01,d02),d12);

	/* Calculate the minmod-limited slope: */
	vec3 slope;
	slope.x=dMin.x>0.0?dMin.x:dMax.x<0.0?dMax.x:0.0;
	slope.y=dMin.y>0.0?dMin.y:dMax.y<0.0?dMax.y:0.0;
	slope.z=dMin.z>0.0?dMin.z:dMax.z<0.0?dMax.z:0.0;

	/* Check the calculated slope against the left and right face-centered bathymetry values: */
	if(q1.x-slope.x*cs*0.5<b0)
		slope.x=(q1.x-b0)/(cs*0.5);
	if(q1.x+slope.x*cs*0.5<b1)
		slope.x=(b1-q1.x)/(cs*0.5);

	/* Return the half-cell step: */
	return slope*(cs*0.5);
	}
#else
/* Algebraically identical to calcSlope(...)*(cellSize*0.5) with cellSize eliminated. */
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
#endif

vec2 calcUv(inout vec3 q,in float h)
	{
#if EXACT_G1
	/* Calculate velocity using a desingularizing division operator (original G1 order): */
	float h2=h*h;
	float h4=h2*h2;
	vec2 uv=q.yz*(1.41421356237309*h/sqrt(h4+max(h4,epsilon)));
	q.yz=uv*h;
	return uv;
#else
	/* When h^4 >= epsilon, sqrt(2)*h/sqrt(2*h^4) == 1/h and q.yz is unchanged. */
	if(h>=hDesing)
		return q.yz*(1.0/h);
	float h2=h*h;
	float h4=h2*h2;
	vec2 uv=q.yz*(1.41421356237309*h/sqrt(h4+max(h4,epsilon)));
	q.yz=uv*h;
	return uv;
#endif
	}

float calcPartialFluxX(in vec3 qe,in vec3 qw,in float bew,out vec3 fluxX)
	{
	/* Calculate one-sided water column heights: */
	float he=max(qe.x-bew,0.0);
	float hw=max(qw.x-bew,0.0);

	/* Exact dry-face fast path: zero discharge, zero wave speed, zero flux. */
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

	/* Limit propagation speeds to guarantee minimum step size: */
	float ae=clamp(min(uve.x-sghe,uvw.x-sghw),-maxPropagationSpeed.x,0.0); // ae is always <=0.0
	float aw=clamp(max(uve.x+sghe,uvw.x+sghw),0.0,maxPropagationSpeed.x); // aw is always >=0.0

	/* Calculate complete x-direction flux: */
	float diff=aw-ae;
#if EXACT_G1
	fluxX=diff!=0.0?((fe*aw-fw*ae)+(qw-qe)*(aw*ae))/diff:vec3(0.0);
#else
	fluxX=diff!=0.0?((fe*aw-fw*ae)+(qw-qe)*(aw*ae))*(1.0/diff):vec3(0.0);
#endif

#if MEASURE_STEP && STEP_MODE == 0
	float maxA=max(-ae,aw);
	return maxA>0.0?halfCellSize.x/maxA:1.0e30;
#else
	return 1.0e30;
#endif
	}

float calcPartialFluxY(in vec3 qn,in vec3 qs,in float bns,out vec3 fluxY)
	{
	/* Calculate one-sided water column heights: */
	float hn=max(qn.x-bns,0.0);
	float hs=max(qs.x-bns,0.0);

	/* Exact dry-face fast path: zero discharge, zero wave speed, zero flux. */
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

	/* Limit propagation speeds to guarantee minimum step size: */
	float an=clamp(min(uvn.y-sghn,uvs.y-sghs),-maxPropagationSpeed.y,0.0); // an is always <=0.0
	float as=clamp(max(uvn.y+sghn,uvs.y+sghs),0.0,maxPropagationSpeed.y); // as is always >=0.0

	/* Calculate complete y-direction flux: */
	float diff=as-an;
#if EXACT_G1
	fluxY=diff!=0.0?((fn*as-fs*an)+(qs-qn)*(as*an))/diff:vec3(0.0);
#else
	fluxY=diff!=0.0?((fn*as-fs*an)+(qs-qn)*(as*an))*(1.0/diff):vec3(0.0);
#endif

#if MEASURE_STEP && STEP_MODE == 0
	float maxA=max(-an,as);
	return maxA>0.0?halfCellSize.y/maxA:1.0e30;
#else
	return 1.0e30;
#endif
	}

void main()
	{
	ivec2 p=ivec2(gl_FragCoord.xy);

	/* Clamped integer coordinates matching CLAMP_TO_EDGE on the vertex-centred bathymetry grid: */
	int bxm2=max(p.x-2,0);
	int bxm1=max(p.x-1,0);
	int bx0=min(p.x,bMax.x);
	int bxp1=min(p.x+1,bMax.x);
	int bym2=max(p.y-2,0);
	int bym1=max(p.y-1,0);
	int by0=min(p.y,bMax.y);
	int byp1=min(p.y+1,bMax.y);

	/* Calculate face-centered bathymetry elevations required for partial flux computations: */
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

	/* Clamped integer coordinates for the cell-centred quantity grid: */
	int qxm2=max(p.x-2,0);
	int qxm1=max(p.x-1,0);
	int qxp1=min(p.x+1,qMax.x);
	int qxp2=min(p.x+2,qMax.x);
	int qym2=max(p.y-2,0);
	int qym1=max(p.y-1,0);
	int qyp1=min(p.y+1,qMax.y);
	int qyp2=min(p.y+2,qMax.y);

	/* Get quantities required for partial flux computations: */
	vec3 q0=texelFetch(quantitySampler,ivec2(p.x,qym2)).rgb;
	vec3 q1=texelFetch(quantitySampler,ivec2(p.x,qym1)).rgb;
	vec3 q2=texelFetch(quantitySampler,ivec2(qxm2,p.y)).rgb;
	vec3 q3=texelFetch(quantitySampler,ivec2(qxm1,p.y)).rgb;
	vec3 q4=texelFetch(quantitySampler,p).rgb;
	vec3 q5=texelFetch(quantitySampler,ivec2(qxp1,p.y)).rgb;
	vec3 q6=texelFetch(quantitySampler,ivec2(qxp2,p.y)).rgb;
	vec3 q7=texelFetch(quantitySampler,ivec2(p.x,qyp1)).rgb;
	vec3 q8=texelFetch(quantitySampler,ivec2(p.x,qyp2)).rgb;

	/* Calculate one-sided quantities required for partial flux computations: */
#if EXACT_G1
	vec3 q1n=q1+calcSlopeDelta(q0,q1,q4,cellSize.y,b0,b1);
	vec3 q3e=q3+calcSlopeDelta(q2,q3,q4,cellSize.x,b2,b3);
	vec3 q4x=calcSlopeDelta(q3,q4,q5,cellSize.x,b3,b4);
	vec3 q4y=calcSlopeDelta(q1,q4,q7,cellSize.y,b1,b6);
	vec3 q5w=q5-calcSlopeDelta(q4,q5,q6,cellSize.x,b4,b5);
	vec3 q7s=q7-calcSlopeDelta(q4,q7,q8,cellSize.y,b6,b7);
#else
	vec3 q1n=q1+calcSlopeDelta(q0,q1,q4,b0,b1);
	vec3 q3e=q3+calcSlopeDelta(q2,q3,q4,b2,b3);
	vec3 q4x=calcSlopeDelta(q3,q4,q5,b3,b4);
	vec3 q4y=calcSlopeDelta(q1,q4,q7,b1,b6);
	vec3 q5w=q5-calcSlopeDelta(q4,q5,q6,b4,b5);
	vec3 q7s=q7-calcSlopeDelta(q4,q7,q8,b6,b7);
#endif
	vec3 q4w=q4-q4x;
	vec3 q4e=q4+q4x;
	vec3 q4s=q4-q4y;
	vec3 q4n=q4+q4y;

	/* Calculate partial fluxes across the cell's faces and the maximum possible step size for this cell: */
	vec3 fluxXw,fluxXe,fluxYs,fluxYn;
	float dtW=calcPartialFluxX(q3e,q4w,b3,fluxXw);
	float dtE=calcPartialFluxX(q4e,q5w,b4,fluxXe);
	float dtS=calcPartialFluxY(q1n,q4s,b1,fluxYs);
	float dtN=calcPartialFluxY(q4n,q7s,b6,fluxYn);

	/* Calculate the water column height at the cell center: */
	float h=max(q4.x-(b3+b4)*0.5,0.0);

#if EXACT_G1
	vec3 source=vec3(0.0,-g*h*(b4-b3)/cellSize.x,-g*h*(b6-b1)/cellSize.y);
	vec3 deriv=source-(fluxXe-fluxXw)/cellSize.x-(fluxYn-fluxYs)/cellSize.y;
#else
	vec3 deriv=-((fluxXe-fluxXw)*invCellSize.x+(fluxYn-fluxYs)*invCellSize.y);
	if(h>0.0)
		deriv+=vec3(0.0,-g*h*(b4-b3)*invCellSize.x,-g*h*(b6-b1)*invCellSize.y);
#endif

#if STEP_MODE == 0
#if MEASURE_STEP
	/* Pack the cell's maximum stable step size into derivative.a (unused by Euler/RK). */
	fragColor=vec4(deriv,min(min(dtW,dtE),min(dtS,dtN)));
#else
	fragColor=vec4(deriv,0.0);
#endif
#elif STEP_MODE == 1
	/* Fused derivative + Euler step (amortized sub-steps where stepSize is already known). */
	vec3 newQ=q4+deriv*stepSize;
	newQ.yz*=attenuation;
	fragColor=vec4(newQ,0.0);
#else
	/* Fused derivative + Runge-Kutta step + edge boundary (+ optional water/snow update). */
	vec3 qOrig=texelFetch(quantityOrigSampler,p).rgb;
	vec3 newQ=(qOrig+q4+deriv*stepSize)*0.5;
	newQ.yz*=attenuation;

#if EDGE_MODE == 1
	if(p.x==0||p.y==0||p.x==qMax.x||p.y==qMax.y)
		newQ.yz=vec2(0.0);
#elif EDGE_MODE == 2
	float bBorder=(b00+b10+b01+b11)*0.25;
	if(p.x==0||p.y==0||p.x==qMax.x||p.y==qMax.y)
		newQ=vec3(bBorder,0.0,0.0);
#endif

#if FUSED_UPDATE
	float b=(b00+b10+b01+b11)*0.25;
	float s=texelFetch(snowSampler,p).r;
	float hOld=newQ.x-b;

#if USE_WATER_TEX
	float precip=texelFetch(waterSampler,p).r;
#else
	float precip=constantPrecip;
#endif
	float dWater=precip;
	float dSnow=precip*4.0; // Snow is four times fluffier than water

	if(precip>0.0)
		{
		float waterSnowFactor=smoothstep(snowLine-0.25,snowLine+0.25,b);
		dWater=dWater*(1.0-waterSnowFactor);
		dSnow=dSnow*waterSnowFactor;
		}

	float snowMeltAmount=min(snowMelt,s);
	dSnow=dSnow-snowMeltAmount;
	dWater=dWater+snowMeltAmount/4.0;

	s=max(s+dSnow,0.0);

	if(dWater>=0.0)
		{
		newQ.x=(hOld+dWater)+b;
		}
	else
		{
		float hNew=max(hOld+dWater,0.0);
		newQ.x=hNew+b;
		newQ.yz=hOld>0.0?newQ.yz*(hNew/hOld):vec2(0.0,0.0);
		}

	fragData0=vec4(newQ,0.0);
	fragData1=vec4(s,0.0,0.0,0.0);
#else
	fragColor=vec4(newQ,0.0);
#endif
#endif
	}
