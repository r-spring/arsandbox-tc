#version 330 core
// AR Sandbox TC: 3D remote snow surface fragment shader.
// Based on SandboxClient.cpp of the AR Sandbox (Oliver Kreylos, GPL 2 or later).

in vec3 worldNormal;
in float vertexSnowHeight;

uniform float snowHeightThreshold;
uniform vec3 sunDir;

out vec4 fragColor;

void main() {
    if (vertexSnowHeight < snowHeightThreshold) {
        discard;
    }
    vec3 n = normalize(worldNormal);
    float ndl = max(dot(n, normalize(sunDir)), 0.0);
    float hemi = 0.5 + 0.5 * n.z;
    vec3 ambient = mix(vec3(0.42, 0.48, 0.58), vec3(0.68, 0.72, 0.78), hemi);
    fragColor = vec4(ambient + vec3(0.36, 0.35, 0.33) * ndl, 1.0);
}
