#version 330 core
// AR Sandbox TC: 3D diorama skirt / box wall fragment shader.

in vec3 worldNormal;
in float zHeight;

uniform vec3 sunDir;
uniform vec2 zRange;

out vec4 fragColor;

void main() {
    float t = clamp((zHeight - zRange.x) / max(zRange.y - zRange.x, 1e-3), 0.0, 1.0);
    vec3 base = mix(vec3(0.08, 0.09, 0.12), vec3(0.18, 0.20, 0.24), t);
    float ndl = max(dot(normalize(worldNormal), normalize(sunDir)), 0.0);
    fragColor = vec4(base * (0.65 + 0.45 * ndl), 1.0);
}
