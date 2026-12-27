#version 330 core
// AR Sandbox TC: 3D remote viewer avatar vertex shader.

layout(location = 0) in vec3 pos;
layout(location = 1) in vec3 normal;

uniform mat4 viewProj;
uniform mat4 model;

out vec3 worldNormal;

void main() {
    worldNormal = mat3(model) * normal;
    gl_Position = viewProj * model * vec4(pos, 1.0);
}
