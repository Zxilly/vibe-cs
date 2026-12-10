// 5-Mip Jimenez 13-Tap Downsample + Separable Gaussian Blur + Tent Upsample SourceBloom.
// Matches CS2 1.42.0.1 `downsample_bloomthreshold`, `gaussian_bloom_blur`, and ValveResourceFormat BloomRenderer.
//
// Note: `post_gpu.rs` prepends:
//   @group(0) @binding(5) var depth_tex: texture_depth_2d; (or texture_depth_multisampled_2d)
//   fn load_depth_texel(pix: vec2<i32>) -> f32 { ... }
//   fn depth_dims() -> vec2<i32> { ... }

struct BloomUniforms {
    // [threshold, threshold_width, scene_strength, skybox_strength]
    thresh_params: vec4<f32>,
    // [fixed_exposure, bias_scale, has_auto_exposure, has_depth_sky_gate]
    exposure_params: vec4<f32>,
    // [axis_x, axis_y, out_w, out_h]
    pass_params: vec4<f32>,
    // [src_tint.rgb, 0.0]; threshold pass: w = m_flBloomStartValue (0 = disabled)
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

fn read_exposure_scale() -> f32 {
    let base = select(
        bloom.exposure_params.x,
        textureLoad(exposure_tex, vec2<i32>(0, 0), 0).r,
        bloom.exposure_params.z > 0.5,
    );
    return base * bloom.exposure_params.y;
}

// The tonemap scalar alone (g_flToneMapScalarLinear), without the 2^bias factor.
fn read_tonemap_scalar() -> f32 {
    return select(
        bloom.exposure_params.x,
        textureLoad(exposure_tex, vec2<i32>(0, 0), 0).r,
        bloom.exposure_params.z > 0.5,
    );
}

// Threshold ramp. Without m_flBloomStartValue: clamp((x - threshold) / width). With a start value
// below the threshold the ramp knee opens at start_value and still saturates at threshold + width,
// i.e. a soft knee around start_value that reduces to the plain ramp when start_value == threshold.
// NOTE: no shipped CS2 shader source for m_flBloomStartValue is available; this form adds no constants.
fn bloom_threshold_weight(x: f32) -> f32 {
    let threshold = bloom.thresh_params.x;
    let width = max(bloom.thresh_params.y, 0.0001);
    let start = bloom.src_tint.w;
    if (start > 0.0 && start < threshold) {
        return clamp((x - start) / (threshold + width - start), 0.0, 1.0);
    }
    return clamp((x - threshold) / width, 0.0, 1.0);
}

fn sample_threshold_tap(
    tap_uv: vec2<f32>,
    depth_size: vec2<i32>,
    exposure_scale: f32,
    tap_weight: f32,
) -> vec3<f32> {
    let clamped_uv = clamp(tap_uv, vec2<f32>(0.0), vec2<f32>(1.0));
    var col = max(textureSampleLevel(src_tex, linear_sampler, clamped_uv, 0.0).rgb, vec3<f32>(0.0));
    if (bloom.exposure_params.w > 0.5 && bloom.thresh_params.w != 1.0) {
        let d_pix = clamp(
            vec2<i32>(clamped_uv * vec2<f32>(depth_size)),
            vec2<i32>(0),
            max(depth_size - vec2<i32>(1), vec2<i32>(0)),
        );
        if (load_depth_texel(d_pix) >= 0.9999) {
            col = col * bloom.thresh_params.w;
        }
    }
    // CS2 thresholds the exposed scene (VRF BloomRenderer.cs:60,161,179-182, D_THRESHOLD_MODE 1):
    // colour * scalar * 2^bias (downsample_bloomthreshold.frag.slang:68,80), Rec.601 luma
    // (slang:45-48) and the scalar applied a second time in the ramp (slang:51-54), with
    // (x, y) = (-threshold / width, 1 / width) (BloomRenderer.cs:173-174).
    let exposed = col * exposure_scale;
    let luma = dot(exposed, vec3<f32>(0.3, 0.59, 0.11));
    let w = bloom_threshold_weight(luma * read_tonemap_scalar());
    return exposed * (w * tap_weight);
}

// Pass 0: Jimenez 13-tap 1/4-res downsample + luminance threshold.
@fragment
fn fs_threshold(in: VsOut) -> @location(0) vec4<f32> {
    if (bloom.thresh_params.z <= 0.0) {
        return vec4<f32>(0.0, 0.0, 0.0, 1.0);
    }
    let src_dims = vec2<f32>(textureDimensions(src_tex, 0));
    let texel = vec2<f32>(1.0) / max(src_dims, vec2<f32>(1.0));
    let base_uv = in.pos.xy * 4.0 * texel;
    let exposure_scale = read_exposure_scale();
    let d_dims = depth_dims();

    var acc = vec3<f32>(0.0);
    // Inner diamond + center (weight 0.125 each)
    acc = acc + sample_threshold_tap(base_uv + vec2<f32>(-1.0, -1.0) * texel, d_dims, exposure_scale, 0.125);
    acc = acc + sample_threshold_tap(base_uv + vec2<f32>( 1.0, -1.0) * texel, d_dims, exposure_scale, 0.125);
    acc = acc + sample_threshold_tap(base_uv + vec2<f32>(-1.0,  1.0) * texel, d_dims, exposure_scale, 0.125);
    acc = acc + sample_threshold_tap(base_uv + vec2<f32>( 1.0,  1.0) * texel, d_dims, exposure_scale, 0.125);
    acc = acc + sample_threshold_tap(base_uv, d_dims, exposure_scale, 0.125);
    // Cardinal outer taps (weight 0.0625 each)
    acc = acc + sample_threshold_tap(base_uv + vec2<f32>( 0.0, -2.0) * texel, d_dims, exposure_scale, 0.0625);
    acc = acc + sample_threshold_tap(base_uv + vec2<f32>(-2.0,  0.0) * texel, d_dims, exposure_scale, 0.0625);
    acc = acc + sample_threshold_tap(base_uv + vec2<f32>( 2.0,  0.0) * texel, d_dims, exposure_scale, 0.0625);
    acc = acc + sample_threshold_tap(base_uv + vec2<f32>( 0.0,  2.0) * texel, d_dims, exposure_scale, 0.0625);
    // Outer corners (weight 0.03125 each)
    acc = acc + sample_threshold_tap(base_uv + vec2<f32>(-2.0, -2.0) * texel, d_dims, exposure_scale, 0.03125);
    acc = acc + sample_threshold_tap(base_uv + vec2<f32>( 2.0, -2.0) * texel, d_dims, exposure_scale, 0.03125);
    acc = acc + sample_threshold_tap(base_uv + vec2<f32>(-2.0,  2.0) * texel, d_dims, exposure_scale, 0.03125);
    acc = acc + sample_threshold_tap(base_uv + vec2<f32>( 2.0,  2.0) * texel, d_dims, exposure_scale, 0.03125);

    return vec4<f32>(clamp(acc * bloom.thresh_params.z, vec3<f32>(0.0), vec3<f32>(65504.0)), 1.0);
}

// 2x bilinear downsample between bloom mip levels.
@fragment
fn fs_downsample(in: VsOut) -> @location(0) vec4<f32> {
    let src_dims = vec2<f32>(textureDimensions(src_tex, 0));
    let texel = vec2<f32>(1.0) / max(src_dims, vec2<f32>(1.0));
    let sample_uv = clamp(in.pos.xy * 2.0 * texel, vec2<f32>(0.0), vec2<f32>(1.0));
    let col = clamp(textureSampleLevel(src_tex, linear_sampler, sample_uv, 0.0).rgb, vec3<f32>(0.0), vec3<f32>(65504.0));
    return vec4<f32>(col, 1.0);
}

// Separable symmetric Gaussian blur (CS2 `gaussian_bloom_blur`).
@fragment
fn fs_blur(in: VsOut) -> @location(0) vec4<f32> {
    let src_dims = vec2<f32>(textureDimensions(src_tex, 0));
    let texel = vec2<f32>(1.0) / max(src_dims, vec2<f32>(1.0));
    let pixel = in.pos.xy;
    let axis = bloom.pass_params.xy;

    var col = vec3<f32>(0.0);
    // Symmetric 9-tap Gaussian folded into 5 linear-filtered taps: centre 0.227027,
    // pairs 0.316216 at +-1.384615 and 0.070270 at +-3.230769 (weights sum to 1).
    col = col + textureSampleLevel(src_tex, linear_sampler, clamp((pixel + axis * (-3.230769)) * texel, vec2<f32>(0.0), vec2<f32>(1.0)), 0.0).rgb * 0.070270;
    col = col + textureSampleLevel(src_tex, linear_sampler, clamp((pixel + axis * (-1.384615)) * texel, vec2<f32>(0.0), vec2<f32>(1.0)), 0.0).rgb * 0.316216;
    col = col + textureSampleLevel(src_tex, linear_sampler, clamp(pixel * texel, vec2<f32>(0.0), vec2<f32>(1.0)), 0.0).rgb * 0.227027;
    col = col + textureSampleLevel(src_tex, linear_sampler, clamp((pixel + axis * 1.384615) * texel, vec2<f32>(0.0), vec2<f32>(1.0)), 0.0).rgb * 0.316216;
    col = col + textureSampleLevel(src_tex, linear_sampler, clamp((pixel + axis * 3.230769) * texel, vec2<f32>(0.0), vec2<f32>(1.0)), 0.0).rgb * 0.070270;
    return vec4<f32>(col, 1.0);
}

// 9-tap tent upsample (mips 2 -> 1 -> ...).
@fragment
fn fs_upsample_tent(in: VsOut) -> @location(0) vec4<f32> {
    let out_size = max(bloom.pass_params.zw, vec2<f32>(1.0));
    let sample_uv = in.pos.xy / out_size;
    let r = vec2<f32>(3.1) / out_size;

    let corners =
        textureSampleLevel(src_tex, linear_sampler, clamp(sample_uv - r, vec2<f32>(0.0), vec2<f32>(1.0)), 0.0).rgb +
        textureSampleLevel(src_tex, linear_sampler, clamp(sample_uv + r, vec2<f32>(0.0), vec2<f32>(1.0)), 0.0).rgb +
        textureSampleLevel(src_tex, linear_sampler, clamp(sample_uv + vec2<f32>(-r.x, r.y), vec2<f32>(0.0), vec2<f32>(1.0)), 0.0).rgb +
        textureSampleLevel(src_tex, linear_sampler, clamp(sample_uv + vec2<f32>(r.x, -r.y), vec2<f32>(0.0), vec2<f32>(1.0)), 0.0).rgb;

    let sides =
        textureSampleLevel(src_tex, linear_sampler, clamp(sample_uv + vec2<f32>(r.x, 0.0), vec2<f32>(0.0), vec2<f32>(1.0)), 0.0).rgb +
        textureSampleLevel(src_tex, linear_sampler, clamp(sample_uv - vec2<f32>(r.x, 0.0), vec2<f32>(0.0), vec2<f32>(1.0)), 0.0).rgb +
        textureSampleLevel(src_tex, linear_sampler, clamp(sample_uv + vec2<f32>(0.0, r.y), vec2<f32>(0.0), vec2<f32>(1.0)), 0.0).rgb +
        textureSampleLevel(src_tex, linear_sampler, clamp(sample_uv - vec2<f32>(0.0, r.y), vec2<f32>(0.0), vec2<f32>(1.0)), 0.0).rgb;

    let center = textureSampleLevel(src_tex, linear_sampler, clamp(sample_uv, vec2<f32>(0.0), vec2<f32>(1.0)), 0.0).rgb;
    let upsampled = center * 0.25 + sides * 0.125 + corners * 0.0625;
    let cur = textureSampleLevel(cur_tex, linear_sampler, clamp(sample_uv, vec2<f32>(0.0), vec2<f32>(1.0)), 0.0).rgb;
    return vec4<f32>(upsampled * bloom.src_tint.rgb + cur * bloom.cur_tint.rgb, 1.0);
}

// Final 4-corner upsample to mip 0.
@fragment
fn fs_upsample_final(in: VsOut) -> @location(0) vec4<f32> {
    let out_size = max(bloom.pass_params.zw, vec2<f32>(1.0));
    let sample_uv = in.pos.xy / out_size;
    let r = vec2<f32>(1.0) / out_size;

    let corners =
        textureSampleLevel(src_tex, linear_sampler, clamp(sample_uv - r, vec2<f32>(0.0), vec2<f32>(1.0)), 0.0).rgb +
        textureSampleLevel(src_tex, linear_sampler, clamp(sample_uv + r, vec2<f32>(0.0), vec2<f32>(1.0)), 0.0).rgb +
        textureSampleLevel(src_tex, linear_sampler, clamp(sample_uv + vec2<f32>(-r.x, r.y), vec2<f32>(0.0), vec2<f32>(1.0)), 0.0).rgb +
        textureSampleLevel(src_tex, linear_sampler, clamp(sample_uv + vec2<f32>(r.x, -r.y), vec2<f32>(0.0), vec2<f32>(1.0)), 0.0).rgb;

    let upsampled = corners * 0.25;
    let cur = textureSampleLevel(cur_tex, linear_sampler, clamp(sample_uv, vec2<f32>(0.0), vec2<f32>(1.0)), 0.0).rgb;
    return vec4<f32>(upsampled * bloom.src_tint.rgb + cur * bloom.cur_tint.rgb, 1.0);
}
