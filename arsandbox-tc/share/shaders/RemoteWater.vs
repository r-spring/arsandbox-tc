#version 330 core
// AR Sandbox TC: 3D remote water surface vertex shader.
// Based on SandboxClient.cpp of the AR Sandbox (Oliver Kreylos, GPL 2 or later).

in vec2 position; // Texel center (x + 0.5, y + 0.5)

uniform sampler2DRect waterSampler;
uniform sampler2DRect bathymetrySampler;
uniform vec2 waterCellSize;
uniform vec2 waterMaxCoord; // (gw - 0.5, gh - 0.5)
uniform mat4 viewProj;

out vec3 worldPos;
out vec3 worldNormal;
out float vertexWaterDepth;

void main() {
    float z = texture(waterSampler, position).r;
    vec2 xm = vec2(max(position.x - 1.0, 0.5), position.y);
    vec2 xp = vec2(min(position.x + 1.0, waterMaxCoord.x), position.y);
    vec2 ym = vec2(position.x, max(position.y - 1.0, 0.5));
    vec2 yp = vec2(position.x, min(position.y + 1.0, waterMaxCoord.y));
    float dx = max(xp.x - xm.x, 1.0);
    float dy = max(yp.y - ym.y, 1.0);
    float dzx = texture(waterSampler, xm).r - texture(waterSampler, xp).r;
    float dzy = texture(waterSampler, ym).r - texture(waterSampler, yp).r;

    worldNormal = normalize(vec3(
        dzx * waterCellSize.y * dy,
        dzy * waterCellSize.x * dx,
        dx * dy * waterCellSize.x * waterCellSize.y
    ));

    // Average the four surrounding vertex-centered bathymetry texels (GL_CLAMP_TO_EDGE handles borders).
    float bathy = (texture(bathymetrySampler, position - vec2(1.0, 1.0)).r
                 + texture(bathymetrySampler, position - vec2(1.0, 0.0)).r
                 + texture(bathymetrySampler, position - vec2(0.0, 1.0)).r
                 + texture(bathymetrySampler, position)).r * 0.25;
    vertexWaterDepth = z - bathy;

    worldPos = vec3(position.x * waterCellSize.x, position.y * waterCellSize.y, z);
    gl_Position = viewProj * vec4(worldPos, 1.0);
}
