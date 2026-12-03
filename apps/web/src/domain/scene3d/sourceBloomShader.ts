// CS2 1.42.0.1 core/pc downsample_bloomthreshold 0-9.
// The default PS path enables Jimenez downsampling and thresholds each tap.

export const bloomThresholdShader = `
uniform sampler2D inputTexture;
uniform sampler2D effects;
uniform highp sampler2D sceneDepth;
uniform float skyboxStrength;
uniform bool hasEffects;
flat in float exposure;
uniform float biasScale;
uniform float sceneStrength;
uniform float threshold;
uniform float thresholdWidth;
out vec4 outputColor;

const ivec2 offsets[13] = ivec2[13](ivec2(-1,-1), ivec2(1,-1), ivec2(-1,1), ivec2(1,1), ivec2(0),
    ivec2(0,-2), ivec2(-2,0), ivec2(2,0), ivec2(0,2),
    ivec2(-2,-2), ivec2(2,-2), ivec2(-2,2), ivec2(2,2));
vec3 downsampleThreshold(vec2 uv, vec2 texel) {
    vec3 color = vec3(0.0);
    for (int i = 0; i < 13; i++) {
        vec2 tap = uv + vec2(offsets[i]) * texel;
        vec3 sampleColor = textureLod(inputTexture, tap, 0.0).rgb;
        if (skyboxStrength != 1.0 && textureLod(sceneDepth, tap, 0.0).r == 1.0) sampleColor *= skyboxStrength;
        float luminance = dot(sampleColor, vec3(0.3, 0.59, 0.11));
        float weight = clamp((luminance * exposure * biasScale - threshold) / thresholdWidth, 0.0, 1.0);
        color += sampleColor * weight * (i < 5 ? 0.125 : i < 9 ? 0.0625 : 0.03125);
    }
    return color * sceneStrength;
}
void main() {
    vec2 texel = 1.0 / vec2(textureSize(inputTexture, 0));
    vec3 color = sceneStrength > 0.0 ? downsampleThreshold(gl_FragCoord.xy * 4.0 * texel, texel) : vec3(0.0);
    if (hasEffects) color += texelFetch(effects, ivec2(gl_FragCoord.xy), 0).rgb;
    outputColor = vec4(color, 1.0);
}`;

// csgo/pc gaussian_bloom_blur 0-0, 0-18, 0-30, 0-54 and 0-60.
export const bloomFilterShader = `
uniform sampler2D source;
uniform sampler2D current;
uniform vec2 outputSize;
uniform vec2 axis;
uniform vec3 sourceTint;
uniform vec3 currentTint;
out vec4 outputColor;

void main() {
    vec2 pixel = gl_FragCoord.xy;
    vec2 texel = 1.0 / vec2(textureSize(source, 0));
#if BLOOM_PASS == 0
    vec3 color = clamp(texture(source, pixel * 2.0 * texel).rgb, 0.0, 65504.0);
#elif BLOOM_PASS == 1
    const float offsets[4] = float[4](-2.196197, -0.430063, 1.0, 2.196197);
    const float weights[4] = float[4](0.121597, 0.529213, 0.227595, 0.121597);
    vec3 color = vec3(0.0);
    for (int i = 0; i < 4; ++i) {
        color += texture(source, (pixel + axis * offsets[i]) * texel).rgb * weights[i];
    }
#else
    vec2 uv = pixel / outputSize;
#if BLOOM_PASS == 2
    vec2 radius = vec2(3.1) / outputSize;
#else
    vec2 radius = 1.0 / outputSize;
#endif
    vec3 corners = texture(source, uv - radius).rgb + texture(source, uv + radius).rgb
                 + texture(source, uv + vec2(-radius.x, radius.y)).rgb
                 + texture(source, uv + vec2(radius.x, -radius.y)).rgb;
#if BLOOM_PASS == 2
    vec3 sides = texture(source, uv + vec2(radius.x, 0.0)).rgb + texture(source, uv - vec2(radius.x, 0.0)).rgb
               + texture(source, uv + vec2(0.0, radius.y)).rgb + texture(source, uv - vec2(0.0, radius.y)).rgb;
    vec3 upsampled = texture(source, uv).rgb * 0.25 + sides * 0.125 + corners * 0.0625;
#else
    vec3 upsampled = corners * 0.25;
#endif
    vec3 color = upsampled * sourceTint + texture(current, uv).rgb * currentTint;
#endif
    outputColor = vec4(color, 1.0);
}`;
