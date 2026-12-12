// Official CS2 Depth-to-Linear-Depth & Normal Reconstruction:
// - `depthtolineardepth` (PS CRC32 b95d5a60)
// - `reconstruct_normals` (PS CRC32 cd43c91e, D_METHOD=0 and D_METHOD=1)

struct ReconstructNormalsUniforms {
    // Inverse view-projection matrix to generate per-pixel world-space view rays.
    inv_view_proj: mat4x4<f32>,
    // xyz: camera eye position in world space, w: z_min (typically 0.0)
    eye_and_zmin: vec4<f32>,
    // xyz: camera forward unit vector in world space, w: z_max (typically 1.0)
    forward_and_zmax: vec4<f32>,
    // xy: unused, z: linear-depth projection scale (proj_z), w: linear-depth projection bias (proj_w)
    // such that linear_z = 1.0 / (ndc_z * proj_z + proj_w).
    proj_zw: vec4<f32>,
};

@group(0) @binding(0) var<uniform> params: ReconstructNormalsUniforms;
@group(0) @binding(1) var scene_depth: texture_depth_2d;

struct FullscreenOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) view_ray: vec3<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vid: u32) -> FullscreenOut {
    let uv = vec2<f32>(f32((vid << 1u) & 2u), f32(vid & 2u));
    let ndc = vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    let far_h = params.inv_view_proj * vec4<f32>(ndc, 1.0, 1.0);
    let far_world = far_h.xyz / far_h.w;
    var out: FullscreenOut;
    out.clip_pos = vec4<f32>(ndc, 0.0, 1.0);
    out.view_ray = far_world - params.eye_and_zmin.xyz;
    return out;
}

fn load_depth_clamped(coord: vec2<i32>, dims: vec2<i32>) -> f32 {
    let c = clamp(coord, vec2<i32>(0), dims - vec2<i32>(1));
    return textureLoad(scene_depth, c, 0);
}

fn reconstruct_pos(depth: f32, ray: vec3<f32>) -> vec3<f32> {
    let z_min = params.eye_and_zmin.w;
    let z_span = max(params.forward_and_zmax.w - z_min, 1e-6);
    let z_norm = clamp((depth - z_min) / z_span, 0.0, 1.0);
    let denom = (z_norm * params.proj_zw.z + params.proj_zw.w)
        * dot(params.forward_and_zmax.xyz, ray);
    let dist = 1.0 / max(abs(denom), 1e-6) * select(1.0, -1.0, denom < 0.0);
    return params.eye_and_zmin.xyz + ray * dist;
}

// CS2 stereographic normal encoding (`reconstruct_normals_ps` line 134 / line 185).
fn encode_cs2_normal(n: vec3<f32>) -> vec4<f32> {
    let denom = select(n.z + 1.0, 1e-5, abs(n.z + 1.0) < 1e-5);
    let enc = ((n.xy / vec2<f32>(denom)) * vec2<f32>(0.5625246167182922)) * 0.5 + vec2<f32>(0.5);
    return vec4<f32>(enc, 0.0, 0.0);
}

// `depthtolineardepth_ps` (b95d5a60) line 74: outputs linear ray distance to `R32Float`.
@fragment
fn fs_depth_to_linear(in: FullscreenOut) -> @location(0) f32 {
    let dims = vec2<i32>(textureDimensions(scene_depth));
    let d = load_depth_clamped(vec2<i32>(in.clip_pos.xy), dims);
    let z_min = params.eye_and_zmin.w;
    let z_span = max(params.forward_and_zmax.w - z_min, 1e-6);
    let z_norm = clamp((d - z_min) / z_span, 0.0, 1.0);
    let ray_dir = normalize(in.view_ray);
    let denom = (z_norm * params.proj_zw.z + params.proj_zw.w)
        * dot(params.forward_and_zmax.xyz, ray_dir);
    return 1.0 / max(denom, 1e-6);
}

// `reconstruct_normals_ps` (cd43c91e) D_METHOD=0: min-depth-delta 5-tap cross product.
@fragment
fn fs_reconstruct_normals_fast(in: FullscreenOut) -> @location(0) vec4<f32> {
    let dims = vec2<i32>(textureDimensions(scene_depth));
    let px = vec2<i32>(in.clip_pos.xy);
    let d0 = load_depth_clamped(px, dims);
    let d_xm = load_depth_clamped(px + vec2<i32>(-1, 0), dims);
    let d_xp = load_depth_clamped(px + vec2<i32>(1, 0), dims);
    let d_ym = load_depth_clamped(px + vec2<i32>(0, -1), dims);
    let d_yp = load_depth_clamped(px + vec2<i32>(0, 1), dims);

    let dx = dpdx(in.view_ray);
    let dy = dpdy(in.view_ray);
    let p0 = reconstruct_pos(d0, in.view_ray);

    var p_a: vec3<f32>;
    var p_b: vec3<f32>;
    if (abs(d0 - d_xm) < abs(d0 - d_xp)) {
        let p_x = reconstruct_pos(d_xm, in.view_ray - dx);
        if (abs(d0 - d_ym) < abs(d0 - d_yp)) {
            p_a = reconstruct_pos(d_ym, in.view_ray - dy);
            p_b = p_x;
        } else {
            p_a = p_x;
            p_b = reconstruct_pos(d_yp, in.view_ray + dy);
        }
    } else {
        let p_x = reconstruct_pos(d_xp, in.view_ray + dx);
        if (abs(d0 - d_ym) < abs(d0 - d_yp)) {
            p_a = p_x;
            p_b = reconstruct_pos(d_ym, in.view_ray - dy);
        } else {
            p_a = reconstruct_pos(d_yp, in.view_ray + dy);
            p_b = p_x;
        }
    }

    let n = -normalize(cross(p_b - p0, p_a - p0));
    return encode_cs2_normal(n);
}

// `reconstruct_normals_ps` (cd43c91e) D_METHOD=1: inverse-distance-squared weighted 4-quadrant cross.
@fragment
fn fs_reconstruct_normals_hq(in: FullscreenOut) -> @location(0) vec4<f32> {
    let dims = vec2<i32>(textureDimensions(scene_depth));
    let px = vec2<i32>(in.clip_pos.xy);
    let d0 = load_depth_clamped(px, dims);
    let d_xm = load_depth_clamped(px + vec2<i32>(-1, 0), dims);
    let d_xp = load_depth_clamped(px + vec2<i32>(1, 0), dims);
    let d_ym = load_depth_clamped(px + vec2<i32>(0, -1), dims);
    let d_yp = load_depth_clamped(px + vec2<i32>(0, 1), dims);

    let dx = dpdx(in.view_ray);
    let dy = dpdy(in.view_ray);
    let r0 = normalize(in.view_ray);
    let r_xm = normalize(in.view_ray - dx);
    let r_xp = normalize(in.view_ray + dx);
    let r_ym = normalize(in.view_ray - dy);
    let r_yp = normalize(in.view_ray + dy);

    let p0 = reconstruct_pos(d0, r0);
    let v_xm = p0 - reconstruct_pos(d_xm, r_xm);
    let v_xp = reconstruct_pos(d_xp, r_xp) - p0;
    let v_ym = p0 - reconstruct_pos(d_ym, r_ym);
    let v_yp = reconstruct_pos(d_yp, r_yp) - p0;

    let w_xm = 1.0 / max(dot(v_xm, v_xm), 1e-12);
    let w_xp = 1.0 / max(dot(v_xp, v_xp), 1e-12);
    let w_ym = 1.0 / max(dot(v_ym, v_ym), 1e-12);
    let w_yp = 1.0 / max(dot(v_yp, v_yp), 1e-12);

    let n = normalize(
        normalize(cross(v_ym, v_xm)) * (w_ym * w_xm)
        + normalize(cross(v_ym, v_xp)) * (w_ym * w_xp)
        + normalize(cross(v_yp, v_xm)) * (w_yp * w_xm)
        + normalize(cross(v_yp, v_xp)) * (w_yp * w_xp)
    );
    return encode_cs2_normal(n);
}
