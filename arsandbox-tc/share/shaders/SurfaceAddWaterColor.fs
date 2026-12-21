/***********************************************************************
SurfaceAddWaterColor - Shader fragment to modify the base color of a
surface if the current fragment is under water.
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

// First corner
  vec3 i = floor(v + dot(v, C.yyy) );
  vec3 x0 = v - i + dot(i, C.xxx) ;

// Other corners
  vec3 g = step(x0.yzx, x0.xyz);
  vec3 l = 1.0 - g;
  vec3 i1 = min( g.xyz, l.zxy );
  vec3 i2 = max( g.xyz, l.zxy );

  // x0 = x0 - 0.0 + 0.0 * C.xxx;
  // x1 = x0 - i1 + 1.0 * C.xxx;
  // x2 = x0 - i2 + 2.0 * C.xxx;
  // x3 = x0 - 1.0 + 3.0 * C.xxx;
  vec3 x1 = x0 - i1 + C.xxx;
  vec3 x2 = x0 - i2 + C.yyy; // 2.0*C.x = 1/3 = C.y
  vec3 x3 = x0 - D.yyy; // -1.0+3.0*C.x = -0.5 = -D.y

// Permutations
  i = mod289(i);
  vec4 p = permute( permute( permute(
             i.z + vec4(0.0, i1.z, i2.z, 1.0 ))
           + i.y + vec4(0.0, i1.y, i2.y, 1.0 ))
           + i.x + vec4(0.0, i1.x, i2.x, 1.0 ));

// Gradients: 7x7 points over a square, mapped onto an octahedron.
// The ring size 17*17 = 289 is close to a multiple of 49 (49*6 = 294)
  float n_ = 0.142857142857; // 1.0/7.0
  vec3 ns = n_ * D.wyz - D.xzx;

  vec4 j = p - 49.0 * floor(p * ns.z * ns.z); // mod(p,7*7)

  vec4 x_ = floor(j * ns.z);
  vec4 y_ = floor(j - 7.0 * x_ ); // mod(j,N)

  vec4 x = x_ *ns.x + ns.yyyy;
  vec4 y = y_ *ns.x + ns.yyyy;
  vec4 h = 1.0 - abs(x) - abs(y);

  vec4 b0 = vec4( x.xy, y.xy );
  vec4 b1 = vec4( x.zw, y.zw );

  //vec4 s0 = vec4(lessThan(b0,0.0))*2.0 - 1.0;
  //vec4 s1 = vec4(lessThan(b1,0.0))*2.0 - 1.0;
  vec4 s0 = floor(b0)*2.0 + 1.0;
  vec4 s1 = floor(b1)*2.0 + 1.0;
  vec4 sh = -step(h, vec4(0.0));

  vec4 a0 = b0.xzyw + s0.xzyw*sh.xxyy ;
  vec4 a1 = b1.xzyw + s1.xzyw*sh.zzww ;

  vec3 p0 = vec3(a0.xy,h.x);
  vec3 p1 = vec3(a0.zw,h.y);
  vec3 p2 = vec3(a1.xy,h.z);
  vec3 p3 = vec3(a1.zw,h.w);

//Normalise gradients
  vec4 norm = taylorInvSqrt(vec4(dot(p0,p0), dot(p1,p1), dot(p2, p2), dot(p3,p3)));
  p0 *= norm.x;
  p1 *= norm.y;
  p2 *= norm.z;
  p3 *= norm.w;

// Mix final noise value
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
uniform vec2 waterCellSize;
uniform float waterOpacity;
uniform float waterAnimationTime;
uniform vec3 waterColor; // New uniform for water color
uniform vec3 waterReflectionColor; // New uniform for water reflection color

in vec2 waterTexCoord; // Texture coordinate for water level texture

/* Normalized normalize(vec3(0.075, 0.075, 1.0)). */
const vec3 WATER_LIGHT_DIR=vec3(0.07458165,0.07458165,0.99442202);

/***********************************************************************
Water shading function using a one-component water level texture and
fixed texture coordinates:
***********************************************************************/

void addWaterColor(in vec2 fragCoord,inout vec4 baseColor)
	{
	/* Calculate the water column height above this fragment: */
	#if 0
	float b0=texture(bathymetrySampler,vec2(waterTexCoord.x-1.0,waterTexCoord.y-1.0)).r;
	float b1=texture(bathymetrySampler,vec2(waterTexCoord.x,waterTexCoord.y-1.0)).r;
	float b2=texture(bathymetrySampler,vec2(waterTexCoord.x-1.0,waterTexCoord.y)).r;
	float b3=texture(bathymetrySampler,waterTexCoord.xy).r;
	float b=(b0+b1+b2+b3)*0.25;
	#else
	float b=texture(bathymetrySampler,vec2(waterTexCoord.x-0.5,waterTexCoord.y-0.5)).r;
	#endif
	/* Fetch the water surface height w (r channel of the water quantity): */
	float waterLevel=texture(quantitySampler,waterTexCoord).r-b;
	
	/* Retrieve the snow height above this fragment: */
	float snowLevel=texture(snowSampler,waterTexCoord).r;
	
	/* Check if the surface is under water and/or snow: */
	if(snowLevel>1.0e-4)
		{
		/* Calculate the snow color: */
		#if 0
		float sxp=texture(snowSampler,vec2(waterTexCoord.x+1.0,waterTexCoord.y)).r+texture(bathymetrySampler,vec2(waterTexCoord.x+0.5,waterTexCoord.y-0.5)).r;
		float sxm=texture(snowSampler,vec2(waterTexCoord.x-1.0,waterTexCoord.y)).r+texture(bathymetrySampler,vec2(waterTexCoord.x-1.5,waterTexCoord.y-0.5)).r;
		float syp=texture(snowSampler,vec2(waterTexCoord.x,waterTexCoord.y+1.0)).r+texture(bathymetrySampler,vec2(waterTexCoord.x-0.5,waterTexCoord.y+0.5)).r;
		float sym=texture(snowSampler,vec2(waterTexCoord.x,waterTexCoord.y-1.0)).r+texture(bathymetrySampler,vec2(waterTexCoord.x-0.5,waterTexCoord.y-1.5)).r;
		vec3 sn=normalize(vec3((sxm-sxp)*waterCellSize.y,(sym-syp)*waterCellSize.x,2.0*waterCellSize.x*waterCellSize.y));
		float colorS=pow(dot(sn,WATER_LIGHT_DIR),100.0)*0.25+0.75;
		
		vec4 snowColor=vec4(colorS,colorS,colorS,1.0);
		#else
		vec4 snowColor=vec4(1.0,1.0,1.0,1.0);
		#endif
		
		/* Mix the snow color with the base surface color based on the snow level: */
		baseColor=mix(baseColor,snowColor,min(snowLevel*waterOpacity*2.0,1.0));
		}
	
	if(waterLevel>snowLevel+1.0e-4)
		{
		/* Effective water color / specular, possibly modified by the lava effect below
		   (an exact no-op for a non-red waterColor, compiled out when !LAVA). */
		vec3 effectiveWaterColor=waterColor;
		float effectiveSpecular=0.0;

		#ifdef LAVA
		/*******************************************************************
		Living Lava gate: a red-dominant configured waterColor switches the
		water into lava mode. Derived purely from existing uniforms.
		*******************************************************************/
		float lavaness=smoothstep(0.15,0.35,waterColor.r-max(waterColor.g,waterColor.b));
		if(lavaness<1.0)
		#endif
			{
			float dx=(texture(quantitySampler,vec2(waterTexCoord.x-1.0,waterTexCoord.y)).r-
			          texture(quantitySampler,vec2(waterTexCoord.x+1.0,waterTexCoord.y)).r)*waterCellSize.y;
			float dy=(texture(quantitySampler,vec2(waterTexCoord.x,waterTexCoord.y-1.0)).r-
			          texture(quantitySampler,vec2(waterTexCoord.x,waterTexCoord.y+1.0)).r)*waterCellSize.x;
			float dz=2.0*waterCellSize.x*waterCellSize.y;
			float invLen=inversesqrt(dx*dx+dy*dy+dz*dz);
			/* Clamp to avoid undefined pow(negative, 100.0) on steep wave backfaces; 100 = 64 + 32 + 4. */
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
		/*******************************************************************
		Feature 2: Living Lava - dark crust with incandescent cracks,
		driven by slowly drifting turbulence. Contributes nothing when
		lavaness==0.
		*******************************************************************/
		if(lavaness>0.0)
			{
			/* TUNE: 0.06 = crack pattern scale, 0.05 = slow crust drift speed: */
			vec3 lavaPos=vec3(waterTexCoord*0.06,waterAnimationTime*0.05);
			/* Two octaves of 1/f |noise| turbulence (cheap version of turb()): */
			float crackNoise=abs(snoise(lavaPos))+abs(snoise(lavaPos*2.0))*0.5;
			/* Incandescent veins where the turbulence folds toward zero.
			   TUNE: 0.05..0.45 = noise band separating cracks from crust: */
			float incandescence=1.0-smoothstep(0.05,0.45,crackNoise);

			/* Crack THROB: breathing brightness modulated by slow sine.
			   Spatial phase derived from lavaPos (no extra snoise) so
			   different cracks breathe at different offsets.
			   TUNE: 0.8 = breath frequency, 4.7 = spatial phase scale. */
			if(incandescence>0.0)
				{
				float spatialPhase=dot(lavaPos.xy,vec2(4.7,3.1));
				float throb=0.75+0.25*sin(waterAnimationTime*0.8+spatialPhase);
				incandescence*=throb;
				}

			/* Dark basalt crust vs. emissive molten core: */
			vec3 crustColor=vec3(0.15,0.02,0.0); /* TUNE: near-black red crust */
			vec3 coreColor=mix(waterColor,waterReflectionColor,0.5);
			vec3 lavaColor=mix(crustColor,coreColor,incandescence);

			/* Ember sparks: hash-driven orange-white twinkles on dark crust.
			   Hash entirely from texcoord + time bin so no extra snoise call.
			   TUNE: 47.0 = cell grid density, 0.97 = sparsity threshold. */
			vec2 emberCell=floor(waterTexCoord*47.0);
			float timeBin=floor(waterAnimationTime*4.0);
			/* Three-step hash (Wang hash style, stays in [0,1]): */
			float h=fract(sin(dot(emberCell,vec2(127.1,311.7))+timeBin*19.3)*43758.5453);
			if(h>=0.97)
				{
				float h2=fract(sin(h*923.4+timeBin*7.7)*38491.2);
				/* Color: mix orange to white by a per-spark brightness roll: */
				vec3 emberColor=mix(vec3(1.0,0.4,0.05),vec3(1.0,0.95,0.8),h2);
				lavaColor=mix(lavaColor,emberColor,1.0-incandescence);
				}

			/* Shore glow: hot incandescent rim where lava pool is shallow.
			   waterLevel small -> lava edge glows orange-white against sand.
			   TUNE: 0.0..0.12 = thin-sheet depth range for the rim effect. */
			float shoreGlow=1.0-smoothstep(0.0,0.12,waterLevel);
			vec3 shoreColor=mix(waterColor*2.5,vec3(1.0,0.8,0.3),0.6);
			lavaColor=mix(lavaColor,shoreColor,shoreGlow*lavaness);

			effectiveWaterColor=mix(effectiveWaterColor,lavaColor,lavaness);
			/* Lava is matte - suppress the specular glint proportionally: */
			effectiveSpecular*=1.0-lavaness;
			}
		#endif

		/* Apply water color as base with colored specular highlights */
		vec4 finalWaterColor=vec4(effectiveWaterColor + waterReflectionColor * effectiveSpecular, 1.0);
		
		/* Mix the water color with the base surface color based on the water level: */
		baseColor=mix(baseColor,finalWaterColor,min((waterLevel-snowLevel)*waterOpacity,1.0));
		}
	}
