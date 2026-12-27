/***********************************************************************
Surface - Fragment shader main function of the sand surface, as
SurfaceRenderer.cpp assembles it. The pieces SurfaceAddContourLines.fs and
SurfaceAddWaterColor.fs come before it when in use, and TC's
SurfaceAddLayers.fs.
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
***********************************************************************/

#ifndef LAYERS // SurfaceAddLayers.fs declares them
uniform sampler1D heightColorMapSampler;

in float heightColorMapTexCoord; // Texture coordinate for the height color map
#endif

in vec4 boxClipDist; // TC: signed distance in cm inside each calibrated box edge (>= 0 inside)

out vec4 fragColor;

void main()
	{
	#ifndef LAYERS
	/* TC: discard outside the calibrated BoxLayout.txt quad; keep a 1e-4 cm outward tolerance for float rounding: */
	if(any(lessThan(boxClipDist,vec4(-1.0e-4))))
		discard;
	#endif
	/* Get the fragment's color from the height color map: */
	vec4 baseColor=texture(heightColorMapSampler,heightColorMapTexCoord);
	
	#ifdef LAYERS
	/* TC: the animation layers, before the lines and the water so both stay on top: */
	addLayers(baseColor);
	/* Keep discard after addLayers so fwidth() runs in uniform control flow: */
	if(any(lessThan(boxClipDist,vec4(-1.0e-4))))
		discard;
	#endif
	
	#ifdef CONTOUR_LINES
	/* Modulate the base color by contour line color: */
	addContourLines(gl_FragCoord.xy,baseColor);
	#endif
	
	#ifdef WATER
	/* Modulate the base color with water color: */
	addWaterColor(gl_FragCoord.xy,baseColor);
	#endif
	
	/* Assign the final color to the fragment: */
	fragColor=baseColor;
	}
