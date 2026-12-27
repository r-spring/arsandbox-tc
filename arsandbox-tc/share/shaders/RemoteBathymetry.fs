#version 330 core
// AR Sandbox TC: 3D remote bathymetry fragment shader.
// Based on SandboxClient.cpp of the AR Sandbox (Oliver Kreylos, GPL 2 or later).

in vec3 worldPos;
in vec3 worldNormal;
in float elevation;
in float eyeDist;

uniform sampler1D elevationColorMap;
uniform vec2 colorMapScale; // (1/(max-min), -min/(max-min))
uniform int useContours;
uniform float contourSpacing;
uniform vec3 sunDir;
uniform vec3 waterColor;
uniform float fogOpacity; // 0 when camera is above water

out vec4 fragColor;

void main() {
    float t = clamp(elevation * colorMapScale.x + colorMapScale.y, 0.0, 1.0);
    vec3 albedo = texture(elevationColorMap, t).rgb;

    if (useContours != 0 && contourSpacing > 0.0) {
        float c = elevation / contourSpacing;
        float distToLine = abs(fract(c - 0.5) - 0.5);
        float fw = max(fwidth(c), 1e-4);
        float line = 1.0 - smoothstep(0.0, fw * 1.15, distToLine);
        // Slightly stronger major contour every 5 intervals for crisp 3D readability.
        float major = abs(fract(c * 0.2 - 0.5) - 0.5);
        float majorLine = 1.0 - smoothstep(0.0, max(fwidth(c * 0.2), 1e-4) * 1.25, major);
        float darkness = max(line * 0.55, majorLine * 0.80);
        albedo *= (1.0 - darkness);
    }

    vec3 n = normalize(worldNormal);
    vec3 l = normalize(sunDir);
    float ndl = max(dot(n, l), 0.0);
    float hemi = 0.5 + 0.5 * n.z;
    vec3 ambient = mix(vec3(0.18, 0.20, 0.24), vec3(0.36, 0.39, 0.44), hemi);
    vec3 lit = albedo * (ambient + vec3(0.76, 0.74, 0.69) * ndl);

    if (fogOpacity > 0.0) {
        float f = exp(-eyeDist * fogOpacity);
        lit = mix(waterColor, lit, f);
    }
    fragColor = vec4(lit, 1.0);
}
