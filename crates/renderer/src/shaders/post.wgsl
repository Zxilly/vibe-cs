// Fullscreen CS2 Multi-Pass Post-Process Composite + Isolated Fire Bloom Injection.
// Note: Binding 3 (`depth_tex`) and `load_depth(pix)` are prepended by `post_gpu.rs`
// to match either `texture_depth_multisampled_2d` (MSAA 2x/4x) or `texture_depth_2d` (1x).

struct PostUniforms {
    // [p, q, r, s] of the authored CS2 VPOST filmic curve
    tone_curve: vec4<f32>,
    // [u, 2.8 (ENGINE_EXPOSURE_FACTOR), white, gain]
    tone_range: vec4<f32>,
    // [aperture_x0, aperture_y0, aperture_x1, aperture_y1] in normalized [0, 1] UV
    aperture: vec4<f32>,
    // [letterbox_enabled, z_near, z_far, 0.0]
    post_flags: vec4<f32>,
    // [width, height, tan_half_fov_x, tan_half_fov_y]
    proj_info: vec4<f32>,
    // Reserved
    effect_params: vec4<f32>,
};

@group(0) @binding(0) var<uniform> post: PostUniforms;
@group(0) @binding(1) var hdr_tex: texture_2d<f32>;
@group(0) @binding(2) var hdr_sampler: sampler;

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

fn cs2_filmic_tonemap(hdr: vec3<f32>) -> vec3<f32> {
    let x = min(max(hdr, vec3<f32>(0.0)) * post.tone_range.y, vec3<f32>(post.tone_range.z));
    let num = x * (post.tone_curve.x * x + post.tone_curve.y);
    let den = max(x * (post.tone_curve.z * x + post.tone_curve.w) + post.tone_range.x, vec3<f32>(1e-6));
    return clamp((num / den) * post.tone_range.w, vec3<f32>(0.0), vec3<f32>(1.0));
}

// Additive injection of isolated smoke-occluded fire/HE bloom radiance into bloom mip 0
// (`968dc392:sourceBloom.ts` `effectsBloom` / `fireBloomSmoke.ts`).
@fragment
fn fs_add_fire_bloom(in: VsOut) -> @location(0) vec4<f32> {
    let fire_rad = max(textureSampleLevel(hdr_tex, hdr_sampler, in.uv, 0.0).rgb, vec3<f32>(0.0));
    return vec4<f32>(min(fire_rad, vec3<f32>(65504.0)), 1.0);
}

// ── Full Multi-Pass Post-Process Composite (SAO + SourceBloom + Auto-Exposure + Filmic Tonemap + 3D LUT + Letterbox) ──

struct CompositeUniforms {
    // [bloom_uv_scale_x, bloom_uv_scale_y, bloom_uv_clamp_x, bloom_uv_clamp_y]
    bloom_uv: vec4<f32>,
    // [norm_add, norm_screen, norm_blur, blur_strength]
    bloom_weights: vec4<f32>,
    // [fixed_exposure, bias_scale, has_auto_exposure, has_bloom]
    exposure_info: vec4<f32>,
    // [lut_scale, lut_offset, lut_default_weight, has_lut]
    lut_info: vec4<f32>,
    // [ao_near, ao_one_minus_near_over_far, ao_strength, depth_key_scale]
    ao_info: vec4<f32>,
    // [render_w, render_h, gamma_ratio, fade_mode]
    misc: vec4<f32>,
    // [fade_r, fade_g, fade_b, fade_a]
    fade_color: vec4<f32>,
};

@group(1) @binding(0) var<uniform> comp: CompositeUniforms;
@group(1) @binding(1) var sao_tex: texture_2d<f32>;
@group(1) @binding(2) var bloom_tex: texture_2d<f32>;
@group(1) @binding(3) var exposure_tex: texture_2d<f32>;
@group(1) @binding(4) var lut_tex: texture_3d<f32>;
@group(1) @binding(5) var lut_sampler: sampler;

fn linear_to_srgb(linear_col: vec3<f32>) -> vec3<f32> {
    let clamped = max(linear_col, vec3<f32>(0.0));
    let hi = pow(clamped, vec3<f32>(1.0 / 2.4)) * 1.055 - vec3<f32>(0.055);
    let lo = clamped * 12.92;
    return select(hi, lo, clamped <= vec3<f32>(0.0031308));
}

fn bilateral_ao_visibility(uv_coord: vec2<f32>, exposed_hdr: vec3<f32>) -> f32 {
    let strength = comp.ao_info.z;
    if (strength <= 0.0) {
        return 1.0;
    }
    let peak = max(exposed_hdr.r, max(exposed_hdr.g, exposed_hdr.b));
    if (peak >= 2.5) {
        return 1.0;
    }
    let depth_size = max(vec2<i32>(i32(comp.misc.x), i32(comp.misc.y)), vec2<i32>(1));
    let depth_pix = clamp(
        vec2<i32>(uv_coord * vec2<f32>(depth_size)),
        vec2<i32>(0),
        depth_size - vec2<i32>(1),
    );
    let raw = load_depth(depth_pix);
    if (raw >= 0.9999) {
        return 1.0;
    }
    let view_z = comp.ao_info.x / max(1.0 - comp.ao_info.y * raw, 1e-6);
    let center_key = clamp(abs(view_z) * 0.0002, 0.0, 1.0);
    let key_scale = comp.ao_info.w;

    let size = vec2<i32>(textureDimensions(sao_tex, 0));
    let max_coord = max(size - vec2<i32>(1), vec2<i32>(0));
    let coord = uv_coord * vec2<f32>(size) - vec2<f32>(0.5);
    let base = vec2<i32>(floor(coord));
    let f = fract(coord);

    let a = textureLoad(sao_tex, clamp(base, vec2<i32>(0), max_coord), 0).rg;
    let b = textureLoad(sao_tex, clamp(base + vec2<i32>(1, 0), vec2<i32>(0), max_coord), 0).rg;
    let c = textureLoad(sao_tex, clamp(base + vec2<i32>(0, 1), vec2<i32>(0), max_coord), 0).rg;
    let d = textureLoad(sao_tex, clamp(base + vec2<i32>(1, 1), vec2<i32>(0), max_coord), 0).rg;

    let bilinear = vec4<f32>(
        (1.0 - f.x) * (1.0 - f.y),
        f.x * (1.0 - f.y),
        (1.0 - f.x) * f.y,
        f.x * f.y,
    );
    let dw = vec4<f32>(
        max(0.0, 1.0 - abs(a.g - center_key) * key_scale),
        max(0.0, 1.0 - abs(b.g - center_key) * key_scale),
        max(0.0, 1.0 - abs(c.g - center_key) * key_scale),
        max(0.0, 1.0 - abs(d.g - center_key) * key_scale),
    );
    let weights = bilinear * dw;
    let sao_darkness = dot(weights, vec4<f32>(1.0) - vec4<f32>(a.r, b.r, c.r, d.r)) / max(0.03, dot(weights, vec4<f32>(1.0)));

    // Full-res opposite-pair contact AO for tight foot/wall grounding (zero on flat planes, zero far-wall halo).
    var contact_darkness: f32 = 0.0;
    if (view_z > 8.0 && view_z < 520.0) {
        let step_px = i32(clamp(round(220.0 / view_z), 1.0, 5.0));
        let max_d = depth_size - vec2<i32>(1);
        let offsets = array<vec2<i32>, 2>(vec2<i32>(step_px, step_px), vec2<i32>(step_px, -step_px));
        var occ_sum: f32 = 0.0;
        for (var i: i32 = 0; i < 2; i = i + 1) {
            let off = offsets[i];
            let ra = load_depth(clamp(depth_pix + off, vec2<i32>(0), max_d));
            let rb = load_depth(clamp(depth_pix - off, vec2<i32>(0), max_d));
            let za = comp.ao_info.x / max(1.0 - comp.ao_info.y * ra, 1e-6);
            let zb = comp.ao_info.x / max(1.0 - comp.ao_info.y * rb, 1e-6);
            let dz_a = view_z - za;
            let dz_b = view_z - zb;
            let max_close = max(dz_a, dz_b);
            let concavity = view_z - 0.5 * (za + zb);
            if (concavity > 0.35 && max_close < 22.0) {
                let range_w = 1.0 - smoothstep(6.0, 22.0, max_close);
                occ_sum = occ_sum + clamp((concavity - 0.35) / 5.5, 0.0, 1.0) * range_w;
            }
        }
        let dist_fade = 1.0 - smoothstep(320.0, 520.0, view_z);
        contact_darkness = clamp(occ_sum * 0.42 * dist_fade, 0.0, 0.65);
    }

    let darkness = max(sao_darkness, contact_darkness);
    let highlight_fade = 1.0 - smoothstep(1.25, 2.5, peak);
    return clamp(1.0 - darkness * strength * highlight_fade, 0.0, 1.0);
}

@fragment
fn fs_composite(in: VsOut) -> @location(0) vec4<f32> {
    if (post.post_flags.x > 0.5) {
        if (in.uv.x < post.aperture.x || in.uv.x > post.aperture.z || in.uv.y < post.aperture.y || in.uv.y > post.aperture.w) {
            return vec4<f32>(0.0, 0.0, 0.0, 1.0);
        }
    }

    let source = textureSampleLevel(hdr_tex, hdr_sampler, in.uv, 0.0);
    var scene = max(source.rgb, vec3<f32>(0.0));

    let auto_exp = select(
        comp.exposure_info.x,
        textureLoad(exposure_tex, vec2<i32>(0, 0), 0).r,
        comp.exposure_info.z > 0.5,
    );
    let frame_exposure = auto_exp * comp.exposure_info.y;
    scene = scene * frame_exposure;
    scene = scene * bilateral_ao_visibility(in.uv, scene);

    var exposed = scene * (1.0 - comp.bloom_weights.w);
    var screen_bloom = vec3<f32>(0.0);
    if (comp.exposure_info.w > 0.5) {
        let bloom_uv = min(in.uv, comp.bloom_uv.zw) * comp.bloom_uv.xy;
        let bl = max(textureSampleLevel(bloom_tex, hdr_sampler, bloom_uv, 0.0).rgb, vec3<f32>(0.0));
        exposed = exposed + bl * (comp.bloom_weights.z * frame_exposure);
        exposed = exposed + bl * comp.bloom_weights.x;
        let bloom_screen_col = bl * frame_exposure;
        screen_bloom = clamp((bloom_screen_col * 1.035) / (bloom_screen_col + vec3<f32>(0.187)), vec3<f32>(0.0), vec3<f32>(1.0)) * comp.bloom_weights.y;
    }

    // CS2 VPOST filmic rational tonemap curve (exposure + user bias already applied above via bias_scale; tone_range.y is fixed 2.8).
    let linear_mapped = cs2_filmic_tonemap(exposed);
    let tonemapped = linear_to_srgb(linear_mapped);
    var display = tonemapped + screen_bloom - tonemapped * screen_bloom;

    // 3D LUT Color Correction (trilinear lookup in sRGB display space).
    if (comp.lut_info.w > 0.5) {
        let uvw = clamp(display, vec3<f32>(0.0), vec3<f32>(1.0)) * comp.lut_info.x + vec3<f32>(comp.lut_info.y);
        let graded = textureSampleLevel(lut_tex, lut_sampler, uvw, 0.0).rgb;
        display = mix(graded, display, comp.lut_info.z);
    }

    // Optional view fade (flashbang / round fade).
    if (comp.fade_color.a > 0.0) {
        let faded = mix(comp.fade_color.rgb, comp.fade_color.rgb * display, comp.misc.w);
        display = mix(display, faded, comp.fade_color.a);
    }

    let final_rgb = pow(max(display, vec3<f32>(0.0)), vec3<f32>(comp.misc.z));
    return vec4<f32>(clamp(final_rgb, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
}
