// CS2 Render Graph #5: Independent Volumetric / Gradient Fog Target & Composite.
// Provenance: client.dll RVA 0x121dd49, scenesystem.dll RVA 0x18f27a,
// official_cs2_shader_truth.md:67-69, csgo_static_overlay_vulkan_50_ps.vcs (`PerViewConstantBufferCsgo_t`).
//
// Evaluates CS2 distance/height gradient fog into an independent Rgba16Float target storing
// (inscattering.rgb, transmittance = 1 - f), then composites onto linear HDR via
// `dst = src.rgb + dst.rgb * src.a`.

struct VolumetricFogUniforms {
    inv_view_proj: mat4x4<f32>,
    // xyz: camera world position, w: enabled (> 0.5)
    camera_pos_enabled: vec4<f32>,
    // xy: distance/height bias (PerViewConstantBufferCsgo_t._m1.xy),
    // zw: distance/height inv-range scale (PerViewConstantBufferCsgo_t._m1.zw)
    start_inv_range: vec4<f32>,
    // xy: (dist_exponent, height_exponent) (PerViewConstantBufferCsgo_t._m2.xy), zw: unused
    exponents: vec4<f32>,
    // rgb: linear fog color, a: max opacity (PerViewConstantBufferCsgo_t._m3)
    fog_color_max: vec4<f32>,
    // x: min dist^2 cull, y: height cull limit, z: height sign, w: unused (PerViewConstantBufferCsgo_t._m4)
    cull_params: vec4<f32>,
};

@group(0) @binding(0) var<uniform> fog: VolumetricFogUniforms;
@group(0) @binding(1) var scene_depth_tex: texture_depth_2d;

@group(0) @binding(2) var fog_target_tex: texture_2d<f32>;
@group(0) @binding(3) var fog_sampler: sampler;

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

@fragment
fn fs_evaluate_fog(in: VsOut) -> @location(0) vec4<f32> {
    if (fog.camera_pos_enabled.w <= 0.5) {
        return vec4<f32>(0.0, 0.0, 0.0, 1.0);
    }

    let dims = vec2<i32>(textureDimensions(scene_depth_tex, 0));
    let max_coord = max(dims - vec2<i32>(1), vec2<i32>(0));
    let coord = clamp(vec2<i32>(floor(in.uv * vec2<f32>(dims))), vec2<i32>(0), max_coord);
    let depth = textureLoad(scene_depth_tex, coord, 0);
    if (depth >= 1.0) {
        return vec4<f32>(0.0, 0.0, 0.0, 1.0);
    }

    let ndc = vec4<f32>(in.uv.x * 2.0 - 1.0, 1.0 - in.uv.y * 2.0, depth, 1.0);
    let world_h = fog.inv_view_proj * ndc;
    let world_pos = world_h.xyz / max(abs(world_h.w), 1e-6);
    let delta = world_pos - fog.camera_pos_enabled.xyz;

    // Official CS2 gradient fog gate & formula (csgo_static_overlay PS / cables vfx:706,757-758).
    let dist_sq = dot(delta, delta);
    if (dist_sq > fog.cull_params.x && (world_pos.z * fog.cull_params.z) < fog.cull_params.y) {
        let t = clamp(
            fog.start_inv_range.xy + fog.start_inv_range.zw * vec2<f32>(sqrt(dist_sq), world_pos.z),
            vec2<f32>(0.0),
            vec2<f32>(1.0),
        );
        let f = pow(t.x, fog.exponents.x) * pow(t.y, fog.exponents.y) * fog.fog_color_max.w;
        return vec4<f32>(fog.fog_color_max.rgb * f, 1.0 - f);
    }
    return vec4<f32>(0.0, 0.0, 0.0, 1.0);
}

@fragment
fn fs_composite_fog(in: VsOut) -> @location(0) vec4<f32> {
    return textureSampleLevel(fog_target_tex, fog_sampler, in.uv, 0.0);
}
