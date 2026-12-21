/***********************************************************************
Water2MaxStepSizeShader - Shader to compute the maximum step size for a
subsequent Runge-Kutta integration step by reducing the maximum step
size texture (8x8 tile reduction per pass; pass 0 reads derivative.a).
Copyright (c) 2012 Oliver Kreylos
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

#ifndef FROM_DERIVATIVE
#define FROM_DERIVATIVE 0
#endif

uniform ivec2 maxCoord;
uniform sampler2DRect maxStepSizeSampler;

out vec4 fragColor;

float sampleStep(ivec2 c)
	{
#if FROM_DERIVATIVE
	return texelFetch(maxStepSizeSampler,c).a;
#else
	return texelFetch(maxStepSizeSampler,c).r;
#endif
	}

void main()
	{
	/* Calculate the base position of an 8x8 tile of pixels: */
	ivec2 base=ivec2(gl_FragCoord.xy)*8;

	/* Accumulate the minimum value of the 8x8 tile: */
	float maxStepSize=1.0e30;
	if(base.x+7<=maxCoord.x&&base.y+7<=maxCoord.y)
		{
		for(int dy=0;dy<8;++dy)
			{
			int y=base.y+dy;
			float r0=min(min(sampleStep(ivec2(base.x,y)),sampleStep(ivec2(base.x+1,y))),
			             min(sampleStep(ivec2(base.x+2,y)),sampleStep(ivec2(base.x+3,y))));
			float r1=min(min(sampleStep(ivec2(base.x+4,y)),sampleStep(ivec2(base.x+5,y))),
			             min(sampleStep(ivec2(base.x+6,y)),sampleStep(ivec2(base.x+7,y))));
			maxStepSize=min(maxStepSize,min(r0,r1));
			}
		}
	else
		{
		for(int dy=0;dy<8;++dy)
			{
			int y=min(base.y+dy,maxCoord.y);
			for(int dx=0;dx<8;++dx)
				maxStepSize=min(maxStepSize,sampleStep(ivec2(min(base.x+dx,maxCoord.x),y)));
			}
		}

	fragColor=vec4(maxStepSize,0.0,0.0,0.0);
	}
