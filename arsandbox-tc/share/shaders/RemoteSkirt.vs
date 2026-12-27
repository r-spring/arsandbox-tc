#version 330 core
// AR Sandbox TC: 3D diorama skirt / box wall vertex shader.

layout(location = 0) in vec3 pos;
layout(location = 1) in vec3 normal;

uniform mat4 viewProj;

out vec3 worldNormal;
out float zHeight;

void main() {
    worldNormal = normal;
    zHeight = pos.z;
    gl_Position = viewProj * vec4(pos, 1.0);
}
