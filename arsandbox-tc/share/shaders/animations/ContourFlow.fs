/***********************************************************************
ContourFlow.fs - AR-Sandbox toy shader (2026-12-21)

Threads of light glide along the real terrain's height contours, like
currents circling every hill. The terrain is the coordinate system:
each lane is a band of heights, so digging or piling re-routes it at
once. Lanes slide at their own speeds (some against the rest), their
threads gather, stretch and fade, and the colour follows the height.

Technique: lane noise read in (screen, height) coordinates, so it is
long along the contours and narrow across them, carried along the
contour direction by a two-phase flow map. Original code for
AR-Sandbox (GPL 2 or later).
Channels: iChannel0 = noise, iChannel1 = height (.r, 0..1).
Dark background by design: the composite keys black to transparent.
***********************************************************************/

/* Smooth value noise from the fixed noise texture: one fetch, four
   independent fields. */
vec4 cfNoise(vec2 x)
	{
	vec2 i=floor(x);
	vec2 f=fract(x);
	f=f*f*(3.0-2.0*f);
	return texture2D(iChannel0,(i+f+0.5)/256.0);
	}

/* Three random numbers per lane, from arithmetic (no texture fetch). */
vec3 cfHash(float n)
	{
	vec3 p=fract(vec3(n)*vec3(0.1031,0.1030,0.0973)+0.37);
	p+=dot(p,p.yzx+33.33);
	return fract((p.xxy+p.yzz)*p.zyx);
	}

/* Thread colours by height, chosen to stand out on the sand's own
   colour map: aqua over the water, gold on the lowlands, rose and violet
   up high. */
vec3 heightColour(float h)
	{
	vec3 c=mix(vec3(0.30,0.85,1.00),vec3(0.55,1.00,0.90),smoothstep(0.05,0.22,h));
	c=mix(c,vec3(1.00,0.86,0.45),smoothstep(0.20,0.32,h));
	c=mix(c,vec3(1.00,0.42,0.70),smoothstep(0.32,0.50,h));
	c=mix(c,vec3(0.70,0.50,1.00),smoothstep(0.50,0.80,h));
	return c;
	}

void mainImage(out vec4 fragColor,in vec2 fragCoord)
	{
	vec2 uv=fragCoord.xy/iResolution.xy;
	vec2 p=(2.0*fragCoord.xy-iResolution.xy)/iResolution.y;
	vec2 px=1.0/iResolution.xy;
	float t=iTime;

	/* Height and slope. The taps sit on texel corners, so each averages
	   four of the 8-bit heights and the lanes do not step. */
	float h0=texture2D(iChannel1,uv+vec2(-2.5,-2.5)*px).r;
	float hR=texture2D(iChannel1,uv+vec2(5.5,-2.5)*px).r;
	float hU=texture2D(iChannel1,uv+vec2(-2.5,5.5)*px).r;
	float e=(h0+hR+hU)*(1.0/3.0);
	vec2 g=vec2(hR-h0,hU-h0)*0.125;
	float slope=length(g);

	/* No threads where lanes would be finer than a few pixels (they would
	   shimmer) or wider than a hill (flat ground has no contours), or at the rim. */
	float lanePx=1.0/max(slope*30.0,1.0e-5);
	float rim=min(min(uv.x,1.0-uv.x),min(uv.y,1.0-uv.y));
	float fade=smoothstep(3.0,8.0,lanePx)*(1.0-smoothstep(80.0,170.0,lanePx))*smoothstep(0.03,0.08,rim);
	if(fade<=0.0)
		{
		fragColor=vec4(0.0,0.0,0.0,1.0);
		return;
		}

	vec2 along=vec2(-g.y,g.x)/max(slope,1.0e-6);

	/* Lanes: bands of height that breathe a little. */
	vec4 w=cfNoise(p*1.1+vec2(0.012,-0.009)*t+7.0);
	float lanes=e*30.0+(w.x-0.5)*0.9;
	/* Each lane its own pace (a few against the rest), width, tint and
	   breathing. Lanes meet where the threads are dark, so their changes
	   from lane to lane do not show. */
	float id=floor(lanes);
	vec3 lane=cfHash(id);
	float speed=(lane.y-0.3)*0.16;
	float ph=t*0.19+w.y*1.7;
	float a=fract(ph);
	float b=fract(ph+0.5);
	float travel=speed*(1.0/0.19);
	vec2 across=vec2(lanes,-lanes*0.41);
	float na=cfNoise((p-along*travel*a)*2.6+across).x;
	float nb=cfNoise((p-along*travel*b)*2.6+across+vec2(17.3,5.1)).x;
	float wa=1.0-abs(2.0*a-1.0);
	float n=mix(nb,na,wa);
	n=0.5+(n-0.5)*inversesqrt(wa*wa+(1.0-wa)*(1.0-wa));

	/* Threads: a fine core and a soft glow at each lane's middle, a few
	   pixels wide whatever the slope; lit where the lane noise peaks, so
	   they taper in and out along their length. */
	float offPx=abs(fract(lanes)-0.5)*lanePx;
	float lit=smoothstep(0.38,0.80,n);
	float widthPx=0.9+2.6*lit*(0.3+0.7*lane.z);
	float core=1.0-smoothstep(widthPx-0.6,widthPx+0.9,offPx);
	float glow=exp(-offPx/(1.5+2.5*lane.z));

	/* Slow swell of whole regions, and each lane breathing at its own rate. */
	float swell=(0.55+0.45*w.z)*(0.6+0.4*sin(t*(0.13+0.21*lane.x)+6.2832*lane.z));

	vec3 col=heightColour(e+(n-0.5)*0.08+(lane.x-0.5)*0.06);
	col*=lit*(core*1.3+glow*0.6)*fade*swell;

	fragColor=vec4(col,1.0);
	}
