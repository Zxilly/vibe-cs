// Fullscreen CS2 Filmic Tonemap + Hardware-Depth Screen-Space Ambient Occlusion (SSAO)
// + Optional Highlight Bloom + RCAS Sharpening + Camera Aperture Letterbox pass.
// Note: Binding 3 (`depth_tex`) and `load_depth(pix)` are prepended by `pipelines.rs`
// to match either `texture_depth_multisampled_2d` (MSAA 2x/4x) or `texture_depth_2d` (1x).

struct PostUniforms {
    // [p, q, r, s] of the authored CS2 VPOST filmic curve
    tone_curve: vec4<f32>,
    // [u, scale * exposure_bias, white, gain]
    tone_range: vec4<f32>,
    // [aperture_x0, aperture_y0, aperture_x1, aperture_y1] in normalized [0, 1] UV
    aperture: vec4<f32>,
    // [letterbox_enabled, z_near, z_far, ssao_strength]
    post_flags: vec4<f32>,
    // [width, height, tan_half_fov_x, tan_half_fov_y]
    proj_info: vec4<f32>,
    // [bloom_enabled, fsr_sharpness, 0.0, 0.0]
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

fn linearize_depth(raw_d: f32, z_near: f32, z_far: f32) -> f32 {
    let denom = max(z_far - raw_d * (z_far - z_near), 1e-4);
    return (z_near * z_far) / denom;
}

fn view_pos_at(pix: vec2<i32>, min_pix: vec2<i32>, max_pix: vec2<i32>) -> vec3<f32> {
    let clamped = clamp(pix, min_pix, max_pix);
    let raw_d = load_depth(clamped);
    let z = linearize_depth(raw_d, post.post_flags.y, post.post_flags.z);
    let uv = (vec2<f32>(clamped) + 0.5) / post.proj_info.xy;
    let ap_size = max(post.aperture.zw - post.aperture.xy, vec2<f32>(1e-4));
    let ap_uv = (uv - post.aperture.xy) / ap_size;
    let ndc_x = ap_uv.x * 2.0 - 1.0;
    let ndc_y = 1.0 - ap_uv.y * 2.0;
    return vec3<f32>(
        ndc_x * post.proj_info.z * z,
        ndc_y * post.proj_info.w * z,
        -z,
    );
}

fn compute_ssao(pix: vec2<i32>, min_pix: vec2<i32>, max_pix: vec2<i32>) -> f32 {
    if (post.post_flags.w <= 0.001) {
        return 1.0;
    }
    let raw_center = load_depth(pix);
    if (raw_center >= 0.99985) {
        return 1.0;
    }
    let p_c = view_pos_at(pix, min_pix, max_pix);
    let z_c = -p_c.z;

    // Reconstruct sharp view-space normal using minimum-slope neighbor differences.
    let p_l = view_pos_at(pix + vec2<i32>(-1, 0), min_pix, max_pix);
    let p_r = view_pos_at(pix + vec2<i32>(1, 0), min_pix, max_pix);
    let p_u = view_pos_at(pix + vec2<i32>(0, -1), min_pix, max_pix);
    let p_d = view_pos_at(pix + vec2<i32>(0, 1), min_pix, max_pix);
    let dx = select(p_r - p_c, p_c - p_l, abs(p_c.z - p_l.z) < abs(p_r.z - p_c.z));
    let dy = select(p_c - p_u, p_d - p_c, abs(p_d.z - p_c.z) < abs(p_c.z - p_u.z));
    let n_c = normalize(cross(dx, dy) + vec3<f32>(0.0, 0.0, 1e-5));

    // World-space AO radius (~34 CS2 units = ~0.85m), projected to aperture pixels.
    let world_radius = 34.0;
    let ap_height_px = max((post.aperture.w - post.aperture.y) * post.proj_info.y, 2.0);
    let px_radius = clamp((world_radius / max(z_c * post.proj_info.w, 1.0)) * ap_height_px * 0.5, 4.0, 26.0);

    // Interleaved gradient noise per pixel for smooth, pattern-free 8-tap horizon sampling.
    let noise = fract(52.9829189 * fract(dot(vec2<f32>(pix), vec2<f32>(0.06711056, 0.00583715))));
    let base_angle = noise * 6.2831853;

    var occ: f32 = 0.0;
    for (var i: i32 = 0; i < 8; i = i + 1) {
        let fi = (f32(i) + 0.5) / 8.0;
        let angle = base_angle + f32(i) * 2.3999632; // golden angle
        let r = px_radius * sqrt(fi);
        let off = vec2<i32>(i32(round(cos(angle) * r)), i32(round(sin(angle) * r)));
        let sample_pix = clamp(pix + off, min_pix, max_pix);
        let p_s = view_pos_at(sample_pix, min_pix, max_pix);
        let v = p_s - p_c;
        let dist2 = dot(v, v);
        if (dist2 > 0.25 && dist2 < world_radius * world_radius) {
            let dist = sqrt(dist2);
            let vn = dot(v, n_c) / dist;
            let falloff = 1.0 - dist / world_radius;
            occ = occ + max(vn - 0.12, 0.0) * falloff * falloff;
        }
    }
    let raw_ao = clamp(1.0 - (occ / 8.0) * 1.9, 0.28, 1.0);
    return mix(1.0, raw_ao, clamp(post.post_flags.w, 0.0, 1.0));
}

fn sample_clamped_hdr(uv: vec2<f32>, uv_min: vec2<f32>, uv_max: vec2<f32>) -> vec3<f32> {
    let clamped = clamp(uv, uv_min, uv_max);
    return max(textureSampleLevel(hdr_tex, hdr_sampler, clamped, 0.0).rgb, vec3<f32>(0.0));
}

fn cs2_filmic_tonemap(hdr: vec3<f32>) -> vec3<f32> {
    let x = min(max(hdr, vec3<f32>(0.0)) * post.tone_range.y, vec3<f32>(post.tone_range.z));
    let num = x * (post.tone_curve.x * x + post.tone_curve.y);
    let den = max(x * (post.tone_curve.z * x + post.tone_curve.w) + post.tone_range.x, vec3<f32>(1e-6));
    return clamp((num / den) * post.tone_range.w, vec3<f32>(0.0), vec3<f32>(1.0));
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    if (post.post_flags.x > 0.5) {
        if (in.uv.x < post.aperture.x || in.uv.x > post.aperture.z || in.uv.y < post.aperture.y || in.uv.y > post.aperture.w) {
            return vec4<f32>(0.0, 0.0, 0.0, 1.0);
        }
    }
    let dims = vec2<i32>(i32(post.proj_info.x), i32(post.proj_info.y));
    let min_pix = clamp(
        vec2<i32>(i32(floor(post.aperture.x * post.proj_info.x)), i32(floor(post.aperture.y * post.proj_info.y))),
        vec2<i32>(0),
        dims - vec2<i32>(1),
    );
    let max_pix = clamp(
        vec2<i32>(i32(ceil(post.aperture.z * post.proj_info.x)) - 1, i32(ceil(post.aperture.w * post.proj_info.y)) - 1),
        min_pix,
        dims - vec2<i32>(1),
    );
    let pix = clamp(vec2<i32>(in.pos.xy), min_pix, max_pix);
    let ssao = compute_ssao(pix, min_pix, max_pix);

    let inv_size = vec2<f32>(1.0) / max(post.proj_info.xy, vec2<f32>(1.0));
    let uv_min = post.aperture.xy + inv_size * 0.5;
    let uv_max = post.aperture.zw - inv_size * 0.5;

    var hdr = sample_clamped_hdr(in.uv, uv_min, uv_max) * ssao;

    // Subtle HDR highlight bloom when enabled.
    if (post.effect_params.x > 0.5) {
        let r = inv_size * 2.5;
        let d = inv_size * 1.8;
        var bloom = vec3<f32>(0.0);
        bloom = bloom + max(sample_clamped_hdr(in.uv + vec2<f32>(r.x, 0.0), uv_min, uv_max) - vec3<f32>(1.05), vec3<f32>(0.0));
        bloom = bloom + max(sample_clamped_hdr(in.uv - vec2<f32>(r.x, 0.0), uv_min, uv_max) - vec3<f32>(1.05), vec3<f32>(0.0));
        bloom = bloom + max(sample_clamped_hdr(in.uv + vec2<f32>(0.0, r.y), uv_min, uv_max) - vec3<f32>(1.05), vec3<f32>(0.0));
        bloom = bloom + max(sample_clamped_hdr(in.uv - vec2<f32>(0.0, r.y), uv_min, uv_max) - vec3<f32>(1.05), vec3<f32>(0.0));
        bloom = bloom + max(sample_clamped_hdr(in.uv + vec2<f32>(d.x, d.y), uv_min, uv_max) - vec3<f32>(1.05), vec3<f32>(0.0));
        bloom = bloom + max(sample_clamped_hdr(in.uv + vec2<f32>(-d.x, d.y), uv_min, uv_max) - vec3<f32>(1.05), vec3<f32>(0.0));
        bloom = bloom + max(sample_clamped_hdr(in.uv + vec2<f32>(d.x, -d.y), uv_min, uv_max) - vec3<f32>(1.05), vec3<f32>(0.0));
        bloom = bloom + max(sample_clamped_hdr(in.uv + vec2<f32>(-d.x, -d.y), uv_min, uv_max) - vec3<f32>(1.05), vec3<f32>(0.0));
        hdr = hdr + (bloom * 0.125) * 0.22;
    }

    var mapped = cs2_filmic_tonemap(hdr);

    // Contrast-adaptive sharpening (RCAS-style) when fsr_sharpness > 0.
    let sharp = clamp(post.effect_params.y, 0.0, 1.0);
    if (sharp > 0.01) {
        let n = cs2_filmic_tonemap(sample_clamped_hdr(in.uv + vec2<f32>(0.0, -inv_size.y), uv_min, uv_max));
        let s = cs2_filmic_tonemap(sample_clamped_hdr(in.uv + vec2<f32>(0.0, inv_size.y), uv_min, uv_max));
        let e = cs2_filmic_tonemap(sample_clamped_hdr(in.uv + vec2<f32>(inv_size.x, 0.0), uv_min, uv_max));
        let w = cs2_filmic_tonemap(sample_clamped_hdr(in.uv + vec2<f32>(-inv_size.x, 0.0), uv_min, uv_max));
        let mn = min(mapped, min(min(n, s), min(e, w)));
        let mx = max(mapped, max(max(n, s), max(e, w)));
        let blur = (n + s + e + w) * 0.25;
        let detail = mapped - blur;
        let boosted = mapped + detail * (sharp * 0.45);
        mapped = clamp(boosted, mn, mx);
    }

    return vec4<f32>(mapped, 1.0);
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

fn bilateral_ao_visibility(uv_coord: vec2<f32>, hdr: vec3<f32>) -> f32 {
    let strength = comp.ao_info.z;
    if (strength <= 0.0) {
        return 1.0;
    }
    let peak = max(hdr.r, max(hdr.g, hdr.b));
    if (peak >= 2.0) {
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
    let darkness = dot(weights, vec4<f32>(1.0) - vec4<f32>(a.r, b.r, c.r, d.r)) / max(0.03, dot(weights, vec4<f32>(1.0)));
    let highlight_fade = 1.0 - smoothstep(1.0, 2.0, peak);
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
    scene = scene * bilateral_ao_visibility(in.uv, scene);

    let auto_exp = select(
        comp.exposure_info.x,
        textureLoad(exposure_tex, vec2<i32>(0, 0), 0).r,
        comp.exposure_info.z > 0.5,
    );
    let frame_exposure = auto_exp * comp.exposure_info.y;
    scene = scene * frame_exposure;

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

    // CS2 VPOST filmic rational tonemap curve (note: exposure already applied above, tone_range.y carries engine factor 2.8 * user_bias).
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
