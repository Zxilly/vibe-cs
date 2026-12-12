// core nonmsaa_resolve PS, CRC 21D6DC92, SID 0, dynamic 14:
// D_OUTPUT_TONEMAP_SPACE=2, D_WRITE_COC=0, D_DITHER_NOISE=2.
struct Params {
    dither: vec4<f32>,
    exposure: vec4<f32>,
};
@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var source: texture_2d<f32>;
@group(0) @binding(2) var noise: texture_2d<f32>;
@group(0) @binding(3) var adapted: texture_2d<f32>;
@group(0) @binding(4) var point_wrap: sampler;

@vertex
fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let p = array(vec2<f32>(-1, -1), vec2<f32>(3, -1), vec2<f32>(-1, 3));
    return vec4<f32>(p[i], 0, 1);
}

@fragment
fn fs_resolve(@builtin(position) pixel: vec4<f32>) -> @location(0) vec4<f32> {
    let src = textureLoad(source, vec2<i32>(pixel.xy), 0);
    let exposure = select(params.exposure.x, textureLoad(adapted, vec2<i32>(0), 0).r, params.exposure.z != 0.0);
    let rgb = clamp(src.rgb, vec3<f32>(0), vec3<f32>(65504)) * (exposure * params.exposure.y);
    let compressed = rgb * (1.0 / (max(rgb.x, max(rgb.y, rgb.z)) + 1.0));
    let uv = fma(pixel.xy, params.dither.zz, params.dither.xy);
    let sample_rgb = textureSampleLevel(noise, point_wrap, uv, 0.0).rgb;
    let dither = fma(sample_rgb, params.dither.www, params.dither.www * -0.5);
    return vec4<f32>(clamp(compressed + dither, vec3<f32>(0), vec3<f32>(0.99)), src.a);
}
