/***********************************************************************
SurfaceElevationShader - Shader to render the elevation of a surface
relative to a plane.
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

in float elevation; // Elevation relative to base plane

out vec4 fragColor;

void main()
	{
	/* Write the elevation directly into the frame buffer: */
	fragColor=vec4(elevation,0.0,0.0,1.0);
	}
