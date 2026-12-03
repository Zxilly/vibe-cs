// Adapted from ValveResourceFormat eae48c065659747a133cb01eab331981c9f29894,
// Renderer/Shaders/{downsample_bloomthreshold,gaussian_bloom_blur}.frag.slang.
// Copyright (c) 2015 ValveResourceFormat Contributors. MIT, see public/licenses/ValveResourceFormat-MIT.txt.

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

float Max3(vec3 value) { return max(value.r, max(value.g, value.b)); }
vec3 ApplyThreshold(vec3 color) {
    float luminance = dot(color, vec3(0.3, 0.59, 0.11));
    return color * clamp((exposure * luminance - threshold) / thresholdWidth, 0.0, 1.0);
}
vec3 FetchExposedEncoded(ivec2 coord, float exposure)
{
    ivec2 clampedCoord = clamp(coord, ivec2(0), textureSize(inputTexture, 0) - 1);
    vec3 color = clamp(texelFetch(inputTexture, clampedCoord, 0).rgb, 0.0, 65504.0) * exposure;
    if (skyboxStrength != 1.0 && texelFetch(sceneDepth, clampedCoord, 0).r == 1.0) {
        color *= skyboxStrength;
    }

    return color / (1.0 + Max3(color));
}

vec3 DownsampleThresholdJimenez()
{
    float sceneExposure = exposure * biasScale;

    // The taps sit on texel corners, at -2 to +2 texels from the quarter resolution texel centre,
    // so they cover a 6x6 block of texels
    ivec2 baseCoord = ivec2(gl_FragCoord.xy) * 4 - 1;
    vec3 encoded[36];

    for (int y = 0; y < 6; y++)
    {
        for (int x = 0; x < 6; x++)
        {
            encoded[y * 6 + x] = FetchExposedEncoded(baseCoord + ivec2(x, y), sceneExposure);
        }
    }

    vec3 taps[25];

    for (int y = 0; y < 5; y++)
    {
        for (int x = 0; x < 5; x++)
        {
            vec3 average = (encoded[y * 6 + x] + encoded[y * 6 + x + 1] + encoded[(y + 1) * 6 + x] + encoded[(y + 1) * 6 + x + 1]) * 0.25;
            vec3 decoded = average / (1.0 - Max3(average));
            taps[y * 5 + x] = ApplyThreshold(decoded);
        }
    }

    vec3 centerBox = (taps[6] + taps[8] + taps[16] + taps[18]) * 0.25;
    vec3 topLeftBox = (taps[0] + taps[2] + taps[10] + taps[12]) * 0.25;
    vec3 topRightBox = (taps[2] + taps[4] + taps[12] + taps[14]) * 0.25;
    vec3 bottomLeftBox = (taps[10] + taps[12] + taps[20] + taps[22]) * 0.25;
    vec3 bottomRightBox = (taps[12] + taps[14] + taps[22] + taps[24]) * 0.25;

    return centerBox * 0.5 + (topLeftBox + topRightBox + bottomLeftBox + bottomRightBox) * 0.125;
}
void main() {
    // Effects-only volumes bypass all 36 HDR scene reads.
    vec3 color = sceneStrength > 0.0 ? DownsampleThresholdJimenez() * sceneStrength : vec3(0.0);
    if (hasEffects) {
        vec2 uv = gl_FragCoord.xy * 4.0 / vec2(textureSize(inputTexture, 0));
        vec3 linear = clamp(texture(effects, uv).rgb, 0.0, 1.0);
        color += mix(1.055 * pow(linear, vec3(1.0 / 2.4)) - 0.055, 12.92 * linear,
                     lessThanEqual(linear, vec3(0.0031308)));
    }
    outputColor = vec4(color, 1.0);
}`;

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
    const float weights[4] = float[4](0.121596, 0.529213, 0.227595, 0.121596);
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
