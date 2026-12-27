/***********************************************************************
SurfaceAddWaterColor - Shader fragment to modify the base surface color
of a sand surface based on the water level above the surface.
Copyright (c) 2012-2025 Oliver Kreylos
Upgraded to GLSL 3.30 core for AR Sandbox TC, 2026.
Extended with SoA R32F+RG32F sampling and decoupled realistic surface
shading (4-tap cubic B-spline upsampling, flow-advected capillary normal
ripples, Beer-Lambert depth absorption, caustics, shoreline foam, and
Schlick Fresnel specular).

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


#ifdef LAVA
/**********************************************************************
Helper functions to calculate 3D simplex Perlin noise. Code from Ian
McEwan, David Sheets, Stefan Gustavson, and Mark Richardson, according
to their 2012 JGT paper. Code included under MIT license.
**********************************************************************/

vec3 mod289(vec3 x) {
  return x - floor(x * (1.0 / 289.0)) * 289.0;
}

vec4 mod289(vec4 x) {
  return x - floor(x * (1.0 / 289.0)) * 289.0;
}

vec4 permute(vec4 x) {
     return mod289(((x*34.0)+1.0)*x);
}

vec4 taylorInvSqrt(vec4 r)
{
  return 1.79284291400159 - 0.85373472095314 * r;
}

float snoise(vec3 v)
  {
  const vec2 C = vec2(1.0/6.0, 1.0/3.0) ;
  const vec4 D = vec4(0.0, 0.5, 1.0, 2.0);

  vec3 i = floor(v + dot(v, C.yyy) );
  vec3 x0 = v - i + dot(i, C.xxx) ;

  vec3 g = step(x0.yzx, x0.xyz);
  vec3 l = 1.0 - g;
  vec3 i1 = min( g.xyz, l.zxy );
  vec3 i2 = max( g.xyz, l.zxy );

  vec3 x1 = x0 - i1 + C.xxx;
  vec3 x2 = x0 - i2 + C.yyy;
  vec3 x3 = x0 - D.yyy;

  i = mod289(i);
  vec4 p = permute( permute( permute(
             i.z + vec4(0.0, i1.z, i2.z, 1.0 ))
           + i.y + vec4(0.0, i1.y, i2.y, 1.0 ))
           + i.x + vec4(0.0, i1.x, i2.x, 1.0 ));

  float n_ = 0.142857142857;
  vec3 ns = n_ * D.wyz - D.xzx;

  vec4 j = p - 49.0 * floor(p * ns.z * ns.z);

  vec4 x_ = floor(j * ns.z);
  vec4 y_ = floor(j - 7.0 * x_ );

  vec4 x = x_ *ns.x + ns.yyyy;
  vec4 y = y_ *ns.x + ns.yyyy;
  vec4 h = 1.0 - abs(x) - abs(y);

  vec4 b0 = vec4( x.xy, y.xy );
  vec4 b1 = vec4( x.zw, y.zw );

  vec4 s0 = floor(b0)*2.0 + 1.0;
  vec4 s1 = floor(b1)*2.0 + 1.0;
  vec4 sh = -step(h, vec4(0.0));

  vec4 a0 = b0.xzyw + s0.xzyw*sh.xxyy ;
  vec4 a1 = b1.xzyw + s1.xzyw*sh.zzww ;

  vec3 p0 = vec3(a0.xy,h.x);
  vec3 p1 = vec3(a0.zw,h.y);
  vec3 p2 = vec3(a1.xy,h.z);
  vec3 p3 = vec3(a1.zw,h.w);

  vec4 norm = taylorInvSqrt(vec4(dot(p0,p0), dot(p1,p1), dot(p2, p2), dot(p3,p3)));
  p0 *= norm.x;
  p1 *= norm.y;
  p2 *= norm.z;
  p3 *= norm.w;

  vec4 m = max(0.6 - vec4(dot(x0,x0), dot(x1,x1), dot(x2,x2), dot(x3,x3)), 0.0);
  m = m * m;
  return 42.0 * dot( m*m, vec4( dot(p0,x0), dot(p1,x1),
                                dot(p2,x2), dot(p3,x3) ) );
  }
#endif

/**********************
Water shading function:
**********************/

uniform sampler2DRect bathymetrySampler;
uniform sampler2DRect snowSampler;
uniform sampler2DRect quantitySampler;
#ifdef WATER_REALISTIC
uniform sampler2DRect waterMomentumSampler;
uniform sampler2D waterDetailSampler;
#endif
uniform vec2 waterCellSize;
uniform float waterOpacity;
uniform float waterAnimationTime;
uniform vec3 waterColor;
uniform vec3 waterReflectionColor;

in vec2 waterTexCoord;

/* Normalized normalize(vec3(0.075, 0.075, 1.0)). */
const vec3 WATER_LIGHT_DIR=vec3(0.07458165,0.07458165,0.99442202);

#ifdef WATER_REALISTIC
/* 4-bilinear-tap cubic B-spline upsample (GPU Gems 2 / Sigg & Hadwiger 2005) returning
   (smoothHeight, dw/dx_texel, dw/dy_texel) in the same 4 texture taps as a central difference. */
vec3 sampleBicubicSurfaceAndGrad(vec2 coord)
	{
	vec2 tc=coord-0.5;
	vec2 i=floor(tc);
	vec2 f=tc-i;
	vec2 f2=f*f;
	vec2 f3=f2*f;
	vec2 w0=(1.0/6.0)*(-f3+3.0*f2-3.0*f+1.0);
	vec2 w1=(1.0/6.0)*(3.0*f3-6.0*f2+4.0);
	vec2 w2=(1.0/6.0)*(-3.0*f3+3.0*f2+3.0*f+1.0);
	vec2 w3=(1.0/6.0)*f3;
	vec2 s0=w0+w1;
	vec2 s1=w2+w3;
	vec2 f0=w1/s0;
	vec2 f1=w3/s1;
	vec2 t0=i-0.5+f0;
	vec2 t1=i+1.5+f1;

	float v00=texture(quantitySampler,vec2(t0.x,t0.y)).r;
	float v10=texture(quantitySampler,vec2(t1.x,t0.y)).r;
	float v01=texture(quantitySampler,vec2(t0.x,t1.y)).r;
	float v11=texture(quantitySampler,vec2(t1.x,t1.y)).r;

	float h=mix(mix(v00,v10,s1.x),mix(v01,v11,s1.x),s1.y);
	vec2 span=max(t1-t0,vec2(0.5));
	float gx=mix(v10-v00,v11-v01,s1.y)/span.x;
	float gy=mix(v01-v00,v11-v10,s1.x)/span.y;
	return vec3(h,gx,gy);
	}
#endif

void addWaterColor(in vec2 fragCoord,inout vec4 baseColor)
	{
	float b=texture(bathymetrySampler,vec2(waterTexCoord.x-0.5,waterTexCoord.y-0.5)).r;
	float waterLevel=texture(quantitySampler,waterTexCoord).r-b;

	#ifdef WATER_HAS_SNOW
	float snowLevel=texture(snowSampler,waterTexCoord).r;
	if(snowLevel>1.0e-4)
		{
		vec4 snowColor=vec4(1.0,1.0,1.0,1.0);
		baseColor=mix(baseColor,snowColor,min(snowLevel*waterOpacity*2.0,1.0));
		}
	#else
	const float snowLevel=0.0;
	#endif

	if(waterLevel>snowLevel+1.0e-4)
		{
		float depth=waterLevel-snowLevel;

		#ifdef LAVA
		float lavaness=smoothstep(0.15,0.35,waterColor.r-max(waterColor.g,waterColor.b));
		#endif

		#ifdef WATER_REALISTIC
		vec3 sandColor=baseColor.rgb;
		vec3 realisticRgb=waterColor;
		#ifdef LAVA
		if(lavaness<1.0)
		#endif
			{
			/* 1. Smooth C2 bicubic macro wave gradient (4 bilinear taps, L2-resident R32F). */
			vec3 sg=sampleBicubicSurfaceAndGrad(waterTexCoord);
			vec2 grad=sg.yz/max(waterCellSize,vec2(1.0e-3));

			/* 2. Flow velocity from momentum texture (cm/s, softly clamped for stable UV advection). */
			#ifdef WATER_PACKED_QUANTITY
			vec2 mom=texture(quantitySampler,waterTexCoord).gb;
			#else
			vec2 mom=texture(waterMomentumSampler,waterTexCoord).rg;
			#endif
			vec2 vel=mom/max(depth,0.18);
			float speed2=dot(vel,vel);
			float invSpeed=speed2>1.0e-6?inversesqrt(speed2):0.0;
			float speed=speed2*invSpeed;
			vec2 flowDir=vel*invSpeed;
			float flowMag=min(speed,18.0);

			/* 3. Non-repeating rotated dual-octave flow-advected detail map (2 taps, 128x128 RGBA8). */
			vec2 worldCm=waterTexCoord*waterCellSize;
			const mat2 ROT37=mat2(0.80,-0.60,0.60,0.80);
			float t=waterAnimationTime;
			float p0=fract(t*0.24);
			float p1=fract(t*0.24+0.5);
			float blend=abs(2.0*p0-1.0);
			vec2 flowShift=flowDir*(flowMag*0.015);
			vec2 uv0=worldCm*0.048-flowShift*p0+vec2(0.024,0.017)*t;
			vec2 uv1=(ROT37*worldCm)*0.079-(ROT37*flowShift)*p1+vec2(-0.021,0.029)*t+vec2(0.37,0.61);
			vec4 d0=texture(waterDetailSampler,uv0);
			vec4 d1=texture(waterDetailSampler,uv1);

			/* Subtle capillary micro-ripples riding atop the smooth C2 bicubic physics waves. */
			vec2 rippleN=(d0.rg-0.5)+(ROT37*(d1.rg-0.5));
			float rippleScale=smoothstep(0.06,0.35,depth)*(0.016+0.040*smoothstep(1.5,16.0,flowMag));
			vec3 n=normalize(vec3(-grad.x+rippleN.x*rippleScale,-grad.y+rippleN.y*rippleScale,1.0));

			/* 4. Spectral Beer-Lambert depth absorption (clear turquoise shallows -> deep glossy basins). */
			float od=depth*waterOpacity;
			vec3 kRgb=vec3(1.45,0.92,0.58)*(1.15-0.35*waterColor);
			vec3 transmit=exp(-od*kRgb);
			vec3 deepColor=waterColor*mix(0.72,1.0,transmit.b);

			/* 5. Organic underwater caustic filaments on clear shallow submerged sand. */
			float causticWeb=smoothstep(0.18,0.85,d0.b*d1.b*2.2);
			float causticEnv=smoothstep(0.03,0.22,depth)*transmit.g;
			vec3 litSand=sandColor+mix(vec3(0.75,0.95,1.0),waterReflectionColor,0.5)*(causticWeb*causticEnv*0.30);
			vec3 col=mix(deepColor,litSand,transmit);

			/* 6. Selective lacy shoreline & breaking-crest foam (excludes steep dry-slope runoff / box walls). */
			float slopeMag=length(grad);
			float gentleShore=1.0-smoothstep(0.28,0.62,slopeMag);
			float shoreBand=smoothstep(0.015,0.05,depth)*(1.0-smoothstep(0.06,0.18,depth))*smoothstep(1.2,5.0,flowMag)*gentleShore;
			float crestBand=smoothstep(0.45,1.05,slopeMag)*smoothstep(0.22,0.60,depth);
			float foamNoise=smoothstep(0.48,0.86,mix(d0.a,d1.a,blend)*0.65+d1.a*0.35);
			float foamMask=clamp((shoreBand*0.35+crestBand*0.58)*foamNoise,0.0,0.58);
			col=mix(col,mix(vec3(0.92,0.97,1.0),waterReflectionColor,0.5),foamMask);

			/* 7. Crisp liquid specular highlight (pow 100) + steep-crest grazing Fresnel. */
			float ndl=max(dot(n,WATER_LIGHT_DIR),0.0);
			float s2=ndl*ndl;
			float s4=s2*s2;
			float s8=s4*s4;
			float s16=s8*s8;
			float s32=s16*s16;
			float s64=s32*s32;
			float spec=s64*s32*s4;
			float f=clamp(1.0-n.z,0.0,1.0);
			float f2=f*f;
			float fresnel=f2*f2*0.24;
			float edgeFade=smoothstep(0.0,0.08,depth);
			realisticRgb=col+waterReflectionColor*((spec*0.95+fresnel)*edgeFade);
			}

		#ifdef LAVA
		if(lavaness>0.0)
			{
			vec3 lavaPos=vec3(waterTexCoord*0.06,waterAnimationTime*0.05);
			float crackNoise=abs(snoise(lavaPos))+abs(snoise(lavaPos*2.0))*0.5;
			float incandescence=1.0-smoothstep(0.05,0.45,crackNoise);
			if(incandescence>0.0)
				{
				float spatialPhase=dot(lavaPos.xy,vec2(4.7,3.1));
				float throb=0.75+0.25*sin(waterAnimationTime*0.8+spatialPhase);
				incandescence*=throb;
				}
			vec3 crustColor=vec3(0.15,0.02,0.0);
			vec3 coreColor=mix(waterColor,waterReflectionColor,0.5);
			vec3 lavaColor=mix(crustColor,coreColor,incandescence);
			vec2 emberCell=floor(waterTexCoord*47.0);
			float timeBin=floor(waterAnimationTime*4.0);
			float h=fract(sin(dot(emberCell,vec2(127.1,311.7))+timeBin*19.3)*43758.5453);
			if(h>=0.97)
				{
				float h2=fract(sin(h*923.4+timeBin*7.7)*38491.2);
				vec3 emberColor=mix(vec3(1.0,0.4,0.05),vec3(1.0,0.95,0.8),h2);
				lavaColor=mix(lavaColor,emberColor,1.0-incandescence);
				}
			float shoreGlow=1.0-smoothstep(0.0,0.12,waterLevel);
			vec3 shoreColor=mix(waterColor*2.5,vec3(1.0,0.8,0.3),0.6);
			lavaColor=mix(lavaColor,shoreColor,shoreGlow*lavaness);
			vec3 lavaBlended=mix(sandColor,lavaColor,min(depth*waterOpacity,1.0));
			realisticRgb=mix(realisticRgb,lavaBlended,lavaness);
			}
		#endif
		baseColor=vec4(realisticRgb,baseColor.a);

		#else
		/* Classic SARndbox shading path (exact G1 parity when compiled with WATER_HAS_SNOW). */
		vec3 effectiveWaterColor=waterColor;
		float effectiveSpecular=0.0;

		#ifdef LAVA
		if(lavaness<1.0)
		#endif
			{
			float dx=(texture(quantitySampler,vec2(waterTexCoord.x-1.0,waterTexCoord.y)).r-
			          texture(quantitySampler,vec2(waterTexCoord.x+1.0,waterTexCoord.y)).r)*waterCellSize.y;
			float dy=(texture(quantitySampler,vec2(waterTexCoord.x,waterTexCoord.y-1.0)).r-
			          texture(quantitySampler,vec2(waterTexCoord.x,waterTexCoord.y+1.0)).r)*waterCellSize.x;
			float dz=2.0*waterCellSize.x*waterCellSize.y;
			float invLen=inversesqrt(dx*dx+dy*dy+dz*dz);
			float ndl=max((dx*WATER_LIGHT_DIR.x+dy*WATER_LIGHT_DIR.y+dz*WATER_LIGHT_DIR.z)*invLen,0.0);
			float s2=ndl*ndl;
			float s4=s2*s2;
			float s8=s4*s4;
			float s16=s8*s8;
			float s32=s16*s16;
			float s64=s32*s32;
			effectiveSpecular=s64*s32*s4;
			}

		#ifdef LAVA
		if(lavaness>0.0)
			{
			vec3 lavaPos=vec3(waterTexCoord*0.06,waterAnimationTime*0.05);
			float crackNoise=abs(snoise(lavaPos))+abs(snoise(lavaPos*2.0))*0.5;
			float incandescence=1.0-smoothstep(0.05,0.45,crackNoise);
			if(incandescence>0.0)
				{
				float spatialPhase=dot(lavaPos.xy,vec2(4.7,3.1));
				float throb=0.75+0.25*sin(waterAnimationTime*0.8+spatialPhase);
				incandescence*=throb;
				}
			vec3 crustColor=vec3(0.15,0.02,0.0);
			vec3 coreColor=mix(waterColor,waterReflectionColor,0.5);
			vec3 lavaColor=mix(crustColor,coreColor,incandescence);
			vec2 emberCell=floor(waterTexCoord*47.0);
			float timeBin=floor(waterAnimationTime*4.0);
			float h=fract(sin(dot(emberCell,vec2(127.1,311.7))+timeBin*19.3)*43758.5453);
			if(h>=0.97)
				{
				float h2=fract(sin(h*923.4+timeBin*7.7)*38491.2);
				vec3 emberColor=mix(vec3(1.0,0.4,0.05),vec3(1.0,0.95,0.8),h2);
				lavaColor=mix(lavaColor,emberColor,1.0-incandescence);
				}
			float shoreGlow=1.0-smoothstep(0.0,0.12,waterLevel);
			vec3 shoreColor=mix(waterColor*2.5,vec3(1.0,0.8,0.3),0.6);
			lavaColor=mix(lavaColor,shoreColor,shoreGlow*lavaness);
			effectiveWaterColor=mix(effectiveWaterColor,lavaColor,lavaness);
			effectiveSpecular*=1.0-lavaness;
			}
		#endif

		vec4 finalWaterColor=vec4(effectiveWaterColor+waterReflectionColor*effectiveSpecular,1.0);
		baseColor=mix(baseColor,finalWaterColor,min(depth*waterOpacity,1.0));
		#endif
		}
	}
