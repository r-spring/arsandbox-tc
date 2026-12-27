#version 330 core
// AR Sandbox TC: 3D remote snow surface vertex shader.
// Based on SandboxClient.cpp of the AR Sandbox (Oliver Kreylos, GPL 2 or later).

in vec2 position; // Texel center (x + 0.5, y + 0.5)

uniform sampler2DRect snowSampler;
uniform sampler2DRect bathymetrySampler;
uniform vec2 waterCellSize;
uniform vec2 waterMaxCoord;
uniform mat4 viewProj;

out vec3 worldNormal;
out float vertexSnowHeight;

float surfaceAt(vec2 p) {
    float snow = texture(snowSampler, p).r;
    float bathy = (texture(bathymetrySampler, p - vec2(1.0, 1.0)).r
                 + texture(bathymetrySampler, p - vec2(1.0, 0.0)).r
                 + texture(bathymetrySampler, p - vec2(0.0, 1.0)).r
                 + texture(bathymetrySampler, p)).r * 0.25;
    return bathy + snow;
}

void main() {
    vertexSnowHeight = texture(snowSampler, position).r;
    float z = surfaceAt(position);
    vec2 xm = vec2(max(position.x - 1.0, 0.5), position.y);
    vec2 xp = vec2(min(position.x + 1.0, waterMaxCoord.x), position.y);
    vec2 ym = vec2(position.x, max(position.y - 1.0, 0.5));
    vec2 yp = vec2(position.x, min(position.y + 1.0, waterMaxCoord.y));
    float dx = max(xp.x - xm.x, 1.0);
    float dy = max(yp.y - ym.y, 1.0);
    worldNormal = normalize(vec3(
        (surfaceAt(xm) - surfaceAt(xp)) * waterCellSize.y * dy,
        (surfaceAt(ym) - surfaceAt(yp)) * waterCellSize.x * dx,
        dx * dy * waterCellSize.x * waterCellSize.y
    ));
    vec3 worldPos = vec3(position.x * waterCellSize.x, position.y * waterCellSize.y, z);
    gl_Position = viewProj * vec4(worldPos, 1.0);
}
