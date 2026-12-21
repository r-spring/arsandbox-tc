/***********************************************************************
ContourFlow.fs - AR-Sandbox toy shader (2026-07-09)

Glowing, slowly-flowing bands that hug the real terrain's elevation
contours, plus cyan rim-light on steep faces. The terrain IS the
coordinate system: the bands are iso-lines of the live sand surface,
so digging or piling instantly re-routes every band.

Technique: domain-warped iso-banding (warp recipe after Inigo Quilez's
domain-warping articles; original implementation for AR-Sandbox).
Channels: iChannel0 = noise (unused), iChannel1 = elevation (.r, 0..1).
Dark background by design: the surface composite keys black to
transparent, so base topography stays readable.
***********************************************************************/

float hash21(vec2 p)
	{
	p=fract(p*vec2(123.34,456.21));
	p+=dot(p,p+45.32);
	return fract(p.x*p.y);
	}

float vnoise(vec2 p)
	{
	vec2 i=floor(p);
	vec2 f=fract(p);
	vec2 u=f*f*(3.0-2.0*f);
	float a=hash21(i);
	float b=hash21(i+vec2(1.0,0.0));
	float c=hash21(i+vec2(0.0,1.0));
	float d=hash21(i+vec2(1.0,1.0));
	return mix(mix(a,b,u.x),mix(c,d,u.x),u.y);
	}

float fbm(vec2 p)
	{
	float v=0.0;
	float amp=0.5;
	for(int i=0;i<4;++i)
		{
		v+=amp*vnoise(p);
		p=p*2.03+vec2(17.0,9.2);
		amp*=0.5;
		}
	return v;
	}

vec3 palette(float t)
	{
	return 0.5+0.5*cos(6.2831853*(t+vec3(0.55,0.35,0.15)));
	}

void mainImage(out vec4 fragColor,in vec2 fragCoord)
	{
	vec2 uv=fragCoord.xy/iResolution.xy;
	vec2 p=(2.0*fragCoord.xy-iResolution.xy)/iResolution.y;

	/* Slow two-stage warp field; it perturbs WHERE we read the terrain,
	   so bands wobble organically while still tracking the sand. */
	vec2 q=vec2(fbm(p*2.2+iTime*0.06),fbm(p*2.2+vec2(5.2,1.3)-iTime*0.05));
	vec2 w=(q-0.5)*0.05;

	float ew=texture2D(iChannel1,uv+w).r;

	/* Iso-bands: a high band count turns tiny elevation differences into
	   visible geometry, auto-amplifying the narrow live range. */
	float band=fract(ew*48.0-iTime*0.10);
	float line=smoothstep(0.05,0.42,band)*smoothstep(0.95,0.58,band);

	/* Slope from neighbor taps -> cyan rim light on steep faces. */
	vec2 px=vec2(3.0)/iResolution.xy;
	float ex=texture2D(iChannel1,uv+vec2(px.x,0.0)).r-texture2D(iChannel1,uv-vec2(px.x,0.0)).r;
	float ey=texture2D(iChannel1,uv+vec2(0.0,px.y)).r-texture2D(iChannel1,uv-vec2(0.0,px.y)).r;
	float slope=clamp(length(vec2(ex,ey))*120.0,0.0,1.0);

	vec3 col=palette(ew*6.0+q.x*0.3+iTime*0.02)*line;
	col+=vec3(0.15,0.9,1.0)*slope*slope*0.8;

	/* Keep flats dark so the composite leaves base topography readable. */
	col*=0.25+0.75*max(line,slope);

	fragColor=vec4(col,1.0);
	}
