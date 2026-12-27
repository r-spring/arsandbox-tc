#version 330 core
// AR Sandbox TC: 3D remote water front-face (transparent Beer-Lambert + Fresnel) fragment shader.
// Based on SandboxClient.cpp of the AR Sandbox (Oliver Kreylos, GPL 2 or later).

in vec3 worldPos;
in vec3 worldNormal;
in float vertexWaterDepth;

uniform sampler2DRect depthSampler;
uniform mat4 invScreenViewProj;
uniform float waterOpacity;
uniform float waterDepthThreshold;
uniform vec3 waterColor;
uniform vec3 reflectionColor;
uniform vec3 eyePos;
uniform vec3 sunDir;

out vec4 fragColor;

void main() {
    if (vertexWaterDepth < waterDepthThreshold) {
        discard;
    }
    // Unproject the existing terrain depth buffer value and this water fragment into world space to get optical thickness.
    float sceneZ = texture(depthSampler, gl_FragCoord.xy).r;
    vec4 oldW = invScreenViewProj * vec4(gl_FragCoord.xy, sceneZ, 1.0);
    vec4 newW = invScreenViewProj * vec4(gl_FragCoord.xyz, 1.0);
    float modelDist = length(newW.xyz / newW.w - oldW.xyz / oldW.w);
    float absorption = 1.0 - exp(-max(modelDist, 0.0) * waterOpacity * 0.25);

    vec3 n = normalize(worldNormal);
    vec3 v = normalize(eyePos - worldPos);
    vec3 l = normalize(sunDir);
    vec3 h = normalize(l + v);
    float ndv = max(dot(n, v), 0.0);
    float ndl = max(dot(n, l), 0.0);
    float fresnel = 0.04 + 0.96 * pow(1.0 - ndv, 4.0);
    float spec = pow(max(dot(n, h), 0.0), 96.0);

    vec3 deepCol = waterColor * (0.28 + 0.55 * ndl);
    vec3 bodyCol = mix(waterColor * 0.72 + vec3(0.08, 0.16, 0.22), deepCol, clamp(absorption * 1.2, 0.0, 1.0));
    vec3 skyRefl = mix(vec3(0.32, 0.48, 0.68), reflectionColor, 0.45);
    vec3 col = mix(bodyCol, skyRefl, fresnel * 0.55) + reflectionColor * (spec * 1.15);
    float alpha = clamp(absorption + fresnel * 0.35 + spec * 0.8, 0.08, 0.96);

    fragColor = vec4(col, alpha);
}
