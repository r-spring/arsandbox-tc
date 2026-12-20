/***********************************************************************
Water2WaterAddShader - Shader to render water-adding objects.
Copyright (c) 2012-2023 Oliver Kreylos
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

in float scaledWaterAmount;

out vec4 fragColor;

void main()
	{
	/* Update the water texture: */
	fragColor=vec4(scaledWaterAmount);
	}
