/***********************************************************************
SurfaceElevationShader - Shader to render the elevation of a surface
relative to a plane.
Copyright (c) 2012-2025 Oliver Kreylos
Upgraded to GLSL 3.30 core for AR Sandbox TC, 2026; reads each vertex's depth at its own camera pixel.

This file is part of the Augmented Reality Sandbox (SARndbox).

The Augmented Reality Sandbox is free software; you can redistribute it
and/or modify it under the terms of the GNU General Public License as
published by the Free Software Foundation; either version 2 of the
License, or (at your option) any later version.

The Augmented Reality Sandbox is distributed in the hope that it will be
useful, but WITHOUT ANY WARRANTY; without even the implied warranty of
MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the GNU
General Public License for more details.
***********************************************************************/

uniform sampler2DRect depthSampler; // Sampler for the depth image-space elevation texture
uniform vec4 basePlaneDic; // Plane equation of the base plane in depth image space
uniform vec4 weightDic; // Equation to calculate a vertex weight in depth image space
uniform mat4 projectionModelviewDepthProjection; // Combined transformation from depth image space to clip space

in vec2 position; // Template vertex in depth image space

out float elevation; // Elevation relative to base plane

void main()
	{
	/* Get the vertex' depth image-space z coordinate from the texture: */
	vec4 vertexDic=vec4(position,0.0,1.0);
	/* TC: the depth of the vertex' own camera pixel; the position may have been moved by lens correction: */
	int depthWidth=textureSize(depthSampler).x;
	int depthRow=gl_VertexID/depthWidth;
	vertexDic.z=texelFetch(depthSampler,ivec2(gl_VertexID-depthRow*depthWidth,depthRow)).r;
	
	/* Plug depth image-space vertex into the depth image-space base plane equation: */
	elevation=dot(basePlaneDic,vertexDic)/dot(weightDic,vertexDic);
	
	/* Transform vertex directly from depth image space to clip space: */
	gl_Position=projectionModelviewDepthProjection*vertexDic;
	}
