#version 330 core
// AR Sandbox TC: 3D remote water back-face (opaque) fragment shader.
// Based on SandboxClient.cpp of the AR Sandbox (Oliver Kreylos, GPL 2 or later).

in vec3 worldPos;
in vec3 worldNormal;
in float vertexWaterDepth;

uniform float waterDepthThreshold;
uniform vec3 waterColor;
uniform vec3 sunDir;

out vec4 fragColor;

void main() {
    if (vertexWaterDepth < waterDepthThreshold) {
        discard;
    }
    vec3 n = -normalize(worldNormal);
    float ndl = max(dot(n, normalize(sunDir)), 0.0);
    fragColor = vec4(waterColor * (0.35 + 0.45 * ndl), 1.0);
}
