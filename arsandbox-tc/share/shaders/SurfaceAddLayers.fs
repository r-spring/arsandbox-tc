/***********************************************************************
SurfaceAddLayers - Shader fragment that blends the animation layers over
the sand colour: up to 8 layers, each with its own opacity, blend mode
and band of heights. AR Sandbox TC, after SurfaceAddShadertoy.fs, our C++
addition to Dr. Oliver Kreylos's AR Sandbox, https://github.com/vrui-vr/arsandbox.
Copyright (c) 2026 Oliver Kreylos / AR-Sandbox contributors
Copyright (c) 2026 the AR Sandbox TC authors
Distributed under the GNU General Public License v2 or later, as part of
the Augmented Reality Sandbox (SARndbox).
***********************************************************************/

/* Declared here, before Surface.fs uses them, because the warp mode reads
   the height colour map too: */
uniform sampler1D heightColorMapSampler;
in float heightColorMapTexCoord;

uniform sampler2DArray layerSampler;
uniform vec2 layerSize; // Size of one layer picture in pixels
uniform int layerCount;
uniform vec4 layerParams[8]; // Opacity, blend mode, lowest and highest height as colour map coordinates
in vec2 layerTexCoord;

vec3 screenBlend(vec3 base,vec3 layer)
	{
	return 1.0-(1.0-base)*(1.0-layer);
	}

void addLayers(inout vec4 baseColor)
	{
	vec2 uv=clamp(layerTexCoord,vec2(0.0),vec2(1.0));
	/* Outside the loop: derivatives are only defined in uniform control flow. */
	float slope=fwidth(heightColorMapTexCoord);
	vec3 lw=vec3(0.2126,0.7152,0.0722);
	for(int i=0;i<layerCount;++i)
		{
		vec4 p=layerParams[i];
		/* The band of heights, with soft edges over 1% of the colour map: */
		float band=smoothstep(p.z-0.01,p.z,heightColorMapTexCoord)*(1.0-smoothstep(p.w,p.w+0.01,heightColorMapTexCoord));
		float opacity=p.x*band;
		if(opacity<=0.0)
			continue;
		float layer=float(i);
		vec3 toy=texture(layerSampler,vec3(uv,layer)).rgb;
		/* Black is mostly transparent, so dark backgrounds do not muddy the sand: */
		float luminance=dot(toy,lw);
		float alpha=opacity*smoothstep(0.02,0.20,luminance);
		int mode=int(p.y+0.5);
		if(mode==0)
			baseColor.rgb+=toy*alpha; // Add
		else if(mode==1)
			baseColor.rgb=mix(baseColor.rgb,screenBlend(baseColor.rgb,toy),alpha); // Screen
		else if(mode==2)
			baseColor.rgb=mix(baseColor.rgb,toy,alpha); // Mix
		else if(mode==3)
			baseColor.rgb=mix(baseColor.rgb,baseColor.rgb*toy,alpha); // Multiply
		else if(mode==5)
			{
			/* Soft light, tone-mapped so bright cores cannot clip the sand to white: */
			vec3 tm=toy/(1.0+luminance);
			vec3 soft=baseColor.rgb*(baseColor.rgb+2.0*tm*(vec3(1.0)-baseColor.rgb));
			baseColor.rgb=mix(baseColor.rgb,soft,alpha);
			}
		else if(mode==6)
			{
			/* Warp: the pattern's slope moves the colour map lookup, so the bands bend with it;
			   damped on steep sand, where many bands share a pixel: */
			vec2 d=vec2(5.0)/layerSize;
			float lpx=dot(texture(layerSampler,vec3(uv+vec2(d.x,0.0),layer)).rgb,lw);
			float lmx=dot(texture(layerSampler,vec3(uv-vec2(d.x,0.0),layer)).rgb,lw);
			float lpy=dot(texture(layerSampler,vec3(uv+vec2(0.0,d.y),layer)).rgb,lw);
			float lmy=dot(texture(layerSampler,vec3(uv-vec2(0.0,d.y),layer)).rgb,lw);
			float w=((lpx-lmx)+(lpy-lmy))*0.18+(luminance-0.5)*0.07;
			w*=opacity;
			w/=1.0+slope*60.0;
			float k=min(smoothstep(0.003,0.045,abs(w)),0.85);
			vec3 warped=texture(heightColorMapSampler,clamp(heightColorMapTexCoord+w,0.0,1.0)).rgb;
			baseColor.rgb=mix(baseColor.rgb,warped,k);
			}
		else
			{
			/* Portal: bright parts of the pattern are windows onto it. */
			float portal=smoothstep(0.25,0.65,luminance);
			baseColor.rgb=mix(baseColor.rgb,toy,alpha*portal);
			}
		}
	}
