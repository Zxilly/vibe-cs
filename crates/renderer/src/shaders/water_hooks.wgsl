// CS2 Render Graph #24/#25: Water Reflection Smoke Depth & Water Depth Copy Shaders.
// Provenance:
// - `write_smoke_depth_water_reflection_vulkan_50_ps.vcs` (CRC32 fc7723f4,
//   `w10c_smoke_write_depth_water_vrf.vfx:86-117`)
// - `csgo_water_fancy_vulkan_50_ps.vcs` (CRC32 02b71130, `w10g1_water_fancy_vrf.vfx:191-195`)

struct WaterSmokeDepthUniforms {
    view_proj: mat4x4<f32>,
    // xyz: camera eye position, w: force_mixed_res (> 0.5 -> 0.5x zeroth_moment coord)
    eye_and_mixed: vec4<f32>,
    // xyz: camera forward unit vector, w: unused
    forward_and_pad: vec4<f32>,
    // x: z_min (viewport min depth, 0.0), y: z_max (viewport max depth, 1.0), z: near_plane, w: far_plane
    depth_planes: vec4<f32>,
    // x: proj_m7.x, y: proj_m7.y, z: proj_m7.z, w: unused (PerViewConstantBuffer_t._m7)
    depth_remap: vec4<f32>,
    // xy: blue_noise_mask (e.g. width-1, height-1), zw: unused
    noise_mask: vec4<u32>,
};

@group(0) @binding(0) var<uniform> smoke_depth_u: WaterSmokeDepthUniforms;
@group(0) @binding(1) var g_t_zeroth_moment: texture_2d<f32>;
@group(0) @binding(2) var g_t_blue_noise: texture_2d<f32>;
@group(0) @binding(3) var g_t_smoke_depth_half: texture_2d<f32>;
@group(0) @binding(4) var g_t_smoke_depth_quarter: texture_2d<f32>;

@group(0) @binding(5) var src_depth_tex: texture_depth_2d;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_fullscreen(@builtin(vertex_index) idx: u32) -> VsOut {
    var positions = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    let p = positions[idx];
    var out: VsOut;
    out.pos = vec4<f32>(p, 0.0, 1.0);
    out.uv = vec2<f32>(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);
    return out;
}

// Verbatim port of `write_smoke_depth_water_reflection_vulkan_50_ps.vcs` (vfx:86-117).
@fragment
fn fs_write_smoke_depth_water_reflection(in: VsOut) -> @builtin(frag_depth) f32 {
    let mixed_scale = select(1.0, 0.5, smoke_depth_u.eye_and_mixed.w > 0.5);
    let zm_dims = max(vec2<i32>(textureDimensions(g_t_zeroth_moment, 0)) - vec2<i32>(1), vec2<i32>(0));
    let zm_coord = clamp(vec2<i32>(in.pos.xy * mixed_scale), vec2<i32>(0), zm_dims);
    let zeroth = textureLoad(g_t_zeroth_moment, zm_coord, 0).x;

    var out_depth = 1.0;
    if (zeroth > 0.0) {
        let bn_dims = max(vec2<i32>(textureDimensions(g_t_blue_noise, 0)) - vec2<i32>(1), vec2<i32>(0));
        let bn_coord = clamp(
            vec2<i32>(vec2<u32>(in.pos.xy) & smoke_depth_u.noise_mask.xy),
            vec2<i32>(0),
            bn_dims,
        );
        let bn = textureLoad(g_t_blue_noise, bn_coord, 0).x;
        // vfx:92: (1 - exp(-zeroth)) > mix(0.8, blue_noise.x, 0.2)
        if ((1.0 - exp(-zeroth)) > mix(0.8, bn, 0.2)) {
            let half_dims = max(vec2<i32>(textureDimensions(g_t_smoke_depth_half, 0)) - vec2<i32>(1), vec2<i32>(0));
            let qtr_dims = max(vec2<i32>(textureDimensions(g_t_smoke_depth_quarter, 0)) - vec2<i32>(1), vec2<i32>(0));
            let d_half = textureLoad(g_t_smoke_depth_half, clamp(vec2<i32>(in.pos.xy * 0.5), vec2<i32>(0), half_dims), 0).x;
            let d_qtr = textureLoad(g_t_smoke_depth_quarter, clamp(vec2<i32>(in.pos.xy * 0.25), vec2<i32>(0), qtr_dims), 0).x;
            let d = min(d_half, d_qtr);
            // vfx:96-100: sentinel 2.0 = no smoke; else log-depth decode * 1.04 + 70.0
            if (d != 2.0) {
                let log_near = log(max(smoke_depth_u.depth_planes.z, 1e-4));
                let log_far = log(max(smoke_depth_u.depth_planes.w, 1e-3));
                let ray_dist = exp(((d + 1.0) * 0.5) * (log_far - log_near) + log_near) * 1.04 + 70.0;
                let world_pos = smoke_depth_u.eye_and_mixed.xyz + smoke_depth_u.forward_and_pad.xyz * ray_dist;
                let clip_z = (smoke_depth_u.view_proj * vec4<f32>(world_pos, 1.0)).z;
                let remapped = saturate(
                    (smoke_depth_u.depth_remap.x / max(abs(clip_z), 1e-6) - smoke_depth_u.depth_remap.z)
                        / max(abs(smoke_depth_u.depth_remap.y), 1e-6),
                );
                out_depth = remapped * (smoke_depth_u.depth_planes.y - smoke_depth_u.depth_planes.x)
                    + smoke_depth_u.depth_planes.x;
            }
        }
    }
    return out_depth;
}

// Copies a 1x Depth32Float buffer into an R32Float water depth target (`g_tSceneDepth`).
@fragment
fn fs_copy_water_depth(in: VsOut) -> @location(0) f32 {
    let dims = vec2<i32>(textureDimensions(src_depth_tex, 0));
    let max_coord = max(dims - vec2<i32>(1), vec2<i32>(0));
    let coord = clamp(vec2<i32>(floor(in.uv * vec2<f32>(dims))), vec2<i32>(0), max_coord);
    return textureLoad(src_depth_tex, coord, 0);
}
