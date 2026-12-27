/***********************************************************************
Surface - Vertex shader of the sand surface, as SurfaceRenderer.cpp
assembles it; the program adds a #define for each piece in use.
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
uniform mat4 depthProjection; // Transformation from depth image space to camera space
uniform mat4 projectionModelviewDepthProjection; // Transformation from depth image space to clip space
uniform vec4 heightColorMapPlaneEq; // Plane equation of the base plane in camera space, scaled for height map textures
uniform vec4 boxClipPlanes[4]; // TC: inward half-space planes (cm) of the calibrated BoxLayout.txt quad
#ifdef WATER
uniform mat4 waterTransform; // Transformation from camera space to water level texture coordinate space
out vec2 waterTexCoord; // Texture coordinate for water level texture
#endif

#ifdef LAYERS
uniform mat4 layerTransform; // TC: camera space to the animation layers' 0-1 coordinates
out vec2 layerTexCoord;
#endif
in vec2 position; // Template vertex in depth image space

out float heightColorMapTexCoord; // Texture coordinate for the height color map
out vec4 boxClipDist; // TC: signed distance in cm inside each calibrated box edge (>= 0 inside)

void main()
	{
	/* Get the vertex' depth image-space z coordinate from the texture: */
	vec4 vertexDic=vec4(position,0.0,1.0);
	/* TC: the depth of the vertex' own camera pixel; the position may have been moved by lens correction: */
	int depthWidth=textureSize(depthSampler).x;
	int depthRow=gl_VertexID/depthWidth;
	vertexDic.z=texelFetch(depthSampler,ivec2(gl_VertexID-depthRow*depthWidth,depthRow)).r;
	
	/* Transform the vertex from depth image space to camera space and normalize it: */
	vec4 vertexCc=depthProjection*vertexDic;
	vertexCc/=vertexCc.w;
	
	/* Plug camera-space vertex into the scaled and offset base plane equation: */
	heightColorMapTexCoord=dot(heightColorMapPlaneEq,vertexCc);
	boxClipDist=vec4(
		dot(boxClipPlanes[0],vertexCc),
		dot(boxClipPlanes[1],vertexCc),
		dot(boxClipPlanes[2],vertexCc),
		dot(boxClipPlanes[3],vertexCc)
	);
	
	#ifdef WATER
	/* Transform the vertex from camera space to water level texture coordinate space: */
	waterTexCoord=(waterTransform*vertexCc).xy;
	#endif
	#ifdef LAYERS
	layerTexCoord=(layerTransform*vertexCc).xy;
	#endif
	
	/* Transform vertex from depth image space to clip space: */
	gl_Position=projectionModelviewDepthProjection*vertexDic;
	}
