#version 330 core
// AR Sandbox TC: 3D remote bathymetry vertex shader.
// Based on SandboxClient.cpp of the AR Sandbox (Oliver Kreylos, GPL 2 or later).

in vec2 position; // Texel center (x + 0.5, y + 0.5)

uniform sampler2DRect bathymetrySampler;
uniform vec2 bathymetryCellSize;
uniform vec2 bathymetryMaxCoord; // (bw - 0.5, bh - 0.5)
uniform mat4 viewProj;
uniform vec3 eyePos;

out vec3 worldPos;
out vec3 worldNormal;
out float elevation;
out float eyeDist;

void main() {
    float z = texture(bathymetrySampler, position).r;
    vec2 xm = vec2(max(position.x - 1.0, 0.5), position.y);
    vec2 xp = vec2(min(position.x + 1.0, bathymetryMaxCoord.x), position.y);
    vec2 ym = vec2(position.x, max(position.y - 1.0, 0.5));
    vec2 yp = vec2(position.x, min(position.y + 1.0, bathymetryMaxCoord.y));
    float dx = max(xp.x - xm.x, 1.0);
    float dy = max(yp.y - ym.y, 1.0);
    float dzx = texture(bathymetrySampler, xm).r - texture(bathymetrySampler, xp).r;
    float dzy = texture(bathymetrySampler, ym).r - texture(bathymetrySampler, yp).r;

    worldNormal = normalize(vec3(
        dzx * bathymetryCellSize.y * dy,
        dzy * bathymetryCellSize.x * dx,
        dx * dy * bathymetryCellSize.x * bathymetryCellSize.y
    ));

    worldPos = vec3((position.x + 0.5) * bathymetryCellSize.x, (position.y + 0.5) * bathymetryCellSize.y, z);
    elevation = z;
    eyeDist = length(worldPos - eyePos);
    gl_Position = viewProj * vec4(worldPos, 1.0);
}
