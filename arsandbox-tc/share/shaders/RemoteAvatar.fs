#version 330 core
// AR Sandbox TC: 3D remote viewer avatar fragment shader.

in vec3 worldNormal;

uniform vec3 color;
uniform vec3 sunDir;

out vec4 fragColor;

void main() {
    vec3 n = normalize(worldNormal);
    float ndl = max(dot(n, normalize(sunDir)), 0.0);
    fragColor = vec4(color * (0.4 + 0.6 * ndl), 1.0);
}
