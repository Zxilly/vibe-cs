// Source 2 bloom fragment path. See Wave 10E shader provenance.
struct BloomUniforms {
    // [threshold offset, inverse width, bloom scale, unused]
    thresh_params: vec4<f32>,
    // [fixed_exposure, packed resolve input, has_auto_exposure, has_effects_bloom]
    exposure_params: vec4<f32>,
    // [axis_x, axis_y, unused, unused], or combine UV scale and clamp
    pass_params: vec4<f32>,
    // [src_tint.rgb, 0.0]
    src_tint: vec4<f32>,
    // [cur_tint.rgb, 0.0]
    cur_tint: vec4<f32>,
};

@group(0) @binding(0) var<uniform> bloom: BloomUniforms;
@group(0) @binding(1) var src_tex: texture_2d<f32>;
@group(0) @binding(2) var cur_tex: texture_2d<f32>;
@group(0) @binding(3) var exposure_tex: texture_2d<f32>;
@group(0) @binding(4) var linear_sampler: sampler;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) idx: u32) -> VsOut {
    var positions = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    var out: VsOut;
    let p = positions[idx];
    out.pos = vec4<f32>(p, 0.0, 1.0);
    out.uv = vec2<f32>(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);
    return out;
}

// core downsample_bloomthreshold PS SID 0, dynamic 9 (raw) or 11 (file 9).
fn threshold_sample(color: vec3<f32>, exposure: f32) -> vec3<f32> {
    var rgb = color;
    if (bloom.exposure_params.y != 0.0) {
        rgb = color * (1.0 / (1.0 - max(color.x, max(color.y, color.z))));
    }
    let luma = exposure * dot(rgb, vec3<f32>(0.3, 0.59, 0.11));
    return rgb * saturate(luma * bloom.thresh_params.y + bloom.thresh_params.x);
}

@fragment
fn fs_threshold(in: VsOut) -> @location(0) vec4<f32> {
    var effects = vec3<f32>(0.0);
    if (bloom.exposure_params.w > 0.5) {
        effects = textureLoad(cur_tex, vec2<i32>(in.pos.xy), 0).rgb;
    }
    if (bloom.thresh_params.z == 0.0) {
        return vec4<f32>(effects, 1.0);
    }
    let uv = in.pos.xy * (4.0 / vec2<f32>(textureDimensions(src_tex, 0)));
    let exposure = select(
        bloom.exposure_params.x,
        textureLoad(exposure_tex, vec2<i32>(0, 0), 0).r,
        bloom.exposure_params.z > 0.5,
    );
    let top = threshold_sample(textureSampleLevel(src_tex, linear_sampler, uv, 0.0, vec2<i32>(0, -2)).rgb, exposure);
    let left = threshold_sample(textureSampleLevel(src_tex, linear_sampler, uv, 0.0, vec2<i32>(-2, 0)).rgb, exposure);
    let center = threshold_sample(textureSampleLevel(src_tex, linear_sampler, uv, 0.0, vec2<i32>(0, 0)).rgb, exposure);
    let right = threshold_sample(textureSampleLevel(src_tex, linear_sampler, uv, 0.0, vec2<i32>(2, 0)).rgb, exposure);
    let bottom = threshold_sample(textureSampleLevel(src_tex, linear_sampler, uv, 0.0, vec2<i32>(0, 2)).rgb, exposure);
    let inner = threshold_sample(textureSampleLevel(src_tex, linear_sampler, uv, 0.0, vec2<i32>(-1, -1)).rgb, exposure)
        + threshold_sample(textureSampleLevel(src_tex, linear_sampler, uv, 0.0, vec2<i32>(1, -1)).rgb, exposure)
        + threshold_sample(textureSampleLevel(src_tex, linear_sampler, uv, 0.0, vec2<i32>(-1, 1)).rgb, exposure)
        + threshold_sample(textureSampleLevel(src_tex, linear_sampler, uv, 0.0, vec2<i32>(1, 1)).rgb, exposure);
    let col = inner * 0.25 * 0.5
        + (threshold_sample(textureSampleLevel(src_tex, linear_sampler, uv, 0.0, vec2<i32>(-2, -2)).rgb, exposure) + top + left + center) * 0.25 * 0.125
        + (top + threshold_sample(textureSampleLevel(src_tex, linear_sampler, uv, 0.0, vec2<i32>(2, -2)).rgb, exposure) + center + right) * 0.25 * 0.125
        + (left + center + threshold_sample(textureSampleLevel(src_tex, linear_sampler, uv, 0.0, vec2<i32>(-2, 2)).rgb, exposure) + bottom) * 0.25 * 0.125
        + (center + right + bottom + threshold_sample(textureSampleLevel(src_tex, linear_sampler, uv, 0.0, vec2<i32>(2, 2)).rgb, exposure)) * 0.25 * 0.125;
    return vec4<f32>(col * bloom.thresh_params.z + effects, 1.0);
}

// The PS uses transparent black border addressing. With one mip and a
// bilinear sampler the border contribution is separable in texel space.
fn sample_border(pixel: vec2<f32>, size: vec2<f32>) -> vec3<f32> {
    let coverage = saturate(min(pixel + 0.5, size + 0.5 - pixel));
    let color = textureSampleLevel(src_tex, linear_sampler, pixel / size, 0.0).rgb;
    return color * (coverage.x * coverage.y);
}

@fragment
fn fs_downsample(in: VsOut) -> @location(0) vec4<f32> {
    let size = vec2<f32>(textureDimensions(src_tex, 0));
    return vec4<f32>(clamp(sample_border(in.pos.xy * 2.0, size), vec3<f32>(0.0), vec3<f32>(65504.0)), 1.0);
}

// csgo gaussian_bloom_blur PS dynamic 24 (horizontal) / 48 (vertical).
@fragment
fn fs_blur(in: VsOut) -> @location(0) vec4<f32> {
    let size = vec2<f32>(textureDimensions(src_tex, 0));
    let offsets = array(-2.196197, -0.43006313, 1.0, 2.196197);
    let weights = array(0.121597, 0.529213, 0.227595, 0.121597);
    var color = vec3<f32>(0.0);
    for (var tap = 0u; tap < 4u; tap += 1u) {
        let pixel = min(in.pos.xy + bloom.pass_params.xy * offsets[tap], size - 0.5);
        color += sample_border(pixel, size) * weights[tap];
    }
    return vec4<f32>(color, 1.0);
}

// csgo gaussian_bloom_blur PS dynamic 72/84. The original dual-source
// blend adds the filtered source to the current pixel times the second output.
fn combine_sample(uv: vec2<f32>) -> vec3<f32> {
    let size = vec2<f32>(textureDimensions(src_tex, 0));
    return sample_border(uv * size, size);
}

fn combine_corners(pixel: vec2<f32>, radius: f32) -> vec4<f32> {
    let scale = bloom.pass_params.xy;
    let upper = bloom.pass_params.zw;
    return vec4<f32>(min(scale * (pixel - radius), upper),
                     min(scale * (pixel + radius), upper));
}

fn combine_output(in: VsOut, filtered: vec3<f32>) -> vec4<f32> {
    let current = textureLoad(cur_tex, vec2<i32>(in.pos.xy), 0).rgb;
    return vec4<f32>(filtered + current * bloom.cur_tint.rgb, 1.0);
}

@fragment
fn fs_upsample_tent(in: VsOut) -> @location(0) vec4<f32> {
    // client.dll r_bloom_tent_filter_radius, data RVA 0x1d2e4e8.
    let corners = combine_corners(in.pos.xy, 3.1);
    let uv = min(in.pos.xy * bloom.pass_params.xy, bloom.pass_params.zw);
    var filtered = combine_sample(uv) * 0.25;
    filtered += combine_sample(corners.xy) * 0.0625;
    filtered += combine_sample(corners.xw) * 0.0625;
    filtered += combine_sample(corners.zw) * 0.0625;
    filtered += combine_sample(corners.zy) * 0.0625;
    filtered += combine_sample(vec2<f32>(uv.x, corners.y)) * 0.125;
    filtered += combine_sample(vec2<f32>(uv.x, corners.w)) * 0.125;
    filtered += combine_sample(vec2<f32>(corners.x, uv.y)) * 0.125;
    filtered += combine_sample(vec2<f32>(corners.z, uv.y)) * 0.125;
    return combine_output(in, filtered * bloom.src_tint.rgb);
}

@fragment
fn fs_upsample_final(in: VsOut) -> @location(0) vec4<f32> {
    let uv = combine_corners(in.pos.xy, 1.0);
    let filtered = combine_sample(uv.xy) + combine_sample(uv.xw)
        + combine_sample(uv.zw) + combine_sample(uv.zy);
    return combine_output(in, filtered * (bloom.src_tint.rgb * 0.25));
}
