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
