// Official CS2 Early Inferno Influence & Upscale (`csgo/shaders_vulkan_dir.vpk` ->
// `shaders/vfx/inferno_vulkan_50_ps.vcs`, CRC32 `7acbf73d`, audit item #8).
//
// Pass A (`fs_inferno_influence_1x` / `fs_inferno_influence_msaa`): scheduled right after
// depth prepass and Hi-Z depth pyramid (CS2 slot #8), projecting up to 64 active flame sites
// per field into a half-resolution RGBA16F influence surface using prepass scene depth.
// Pass B (`fs_inferno_upscale`): upscales the half-res influence surface onto HDR color.

const INFERNO_MAX_SITES: u32 = 64u;

struct FireFrameUniforms {
    view_proj: mat4x4<f32>,
    inv_view_proj: mat4x4<f32>,
    eye_pos: vec4<f32>,
    depth_params: vec4<f32>,
    viewport_rect: vec4<f32>,
    clip_plane: vec4<f32>,
    molotov_radiance: vec4<f32>,
    sprite_sun: vec4<f32>,
    sprite_ambient: vec4<f32>,
};

struct InfernoFieldUniforms {
    sites: array<vec4<f32>, 64>,
    params: vec4<f32>,   // x = site_count, y = fire_age, z = strength, w = is_incendiary
    tint: vec4<f32>,     // rgb = molten/scorch tint
    box_min: vec4<f32>,
    box_max: vec4<f32>,
};

@group(0) @binding(0) var<uniform> frame: FireFrameUniforms;
@group(0) @binding(1) var scene_depth_1x: texture_depth_2d;
@group(0) @binding(2) var smoke_noise_3d: texture_3d<f32>;
@group(0) @binding(3) var linear_repeat: sampler;
@group(0) @binding(4) var scene_depth_msaa: texture_depth_multisampled_2d;

@group(1) @binding(0) var<uniform> field_u: InfernoFieldUniforms;

// Upscale pass bindings (separate pipeline layout, group 0).
@group(0) @binding(5) var inferno_influence_tex: texture_2d<f32>;
@group(0) @binding(6) var linear_clamp: sampler;

struct FullscreenOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_fullscreen(@builtin(vertex_index) idx: u32) -> FullscreenOut {
    var positions = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    let p = positions[idx];
    var out: FullscreenOut;
    out.clip_pos = vec4<f32>(p, 0.0, 1.0);
    out.uv = vec2<f32>(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);
    return out;
}

fn smooth_range(lo: f32, hi: f32, x: f32) -> f32 {
    let denom = hi - lo;
    if (abs(denom) < 1e-6) {
        return select(0.0, 1.0, x >= hi);
    }
    let t = clamp((x - lo) / denom, 0.0, 1.0);
    return t * t * (3.0 - 2.0 * t);
}

fn eval_inferno_at_depth(uv: vec2<f32>, depth: f32) -> vec4<f32> {
    if (depth >= 0.9999) {
        discard;
    }
    let ndc = vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    let world_h = frame.inv_view_proj * vec4<f32>(ndc.x, ndc.y, depth, 1.0);
    let receiver = world_h.xyz / world_h.w;

    if (dot(receiver, frame.clip_plane.xyz) + frame.clip_plane.w < 0.0) {
        discard;
    }
    if (
        receiver.x < field_u.box_min.x || receiver.y < field_u.box_min.y || receiver.z < field_u.box_min.z ||
        receiver.x > field_u.box_max.x || receiver.y > field_u.box_max.y || receiver.z > field_u.box_max.z
    ) {
        discard;
    }

    let site_count = min(u32(field_u.params.x + 0.5), INFERNO_MAX_SITES);
    let fire_age = field_u.params.y;
    let strength = field_u.params.z;

    // Exact `inferno_vulkan_50_ps.vcs` (vfx:234-262) field evaluation.
    var field_alpha: f32 = 0.0;
    for (var i: u32 = 0u; i < site_count; i = i + 1u) {
        let site = field_u.sites[i];
        let raw_delta = receiver - site.xyz;
        let delta = vec3<f32>(raw_delta.x, raw_delta.y * 2.0, raw_delta.z);
        let site_age = fire_age - site.w;
        let dist_to_field = length(delta) - site_age;
        if (dist_to_field >= 100.0) {
            continue;
        }
        let weight = smooth_range(100.0, 50.0, dist_to_field)
            * smooth_range(0.0, 1.0, site_age)
            * smooth_range(6.5, 5.5, site.w);
        field_alpha = max(field_alpha, weight);
    }

    field_alpha = field_alpha * smooth_range(0.0, 0.5, fire_age);
    if (field_alpha > 0.0) {
        let noise_z = receiver.y + smooth_range(7.0, 0.0, fire_age) * 100.0;
        let noise_pos = vec3<f32>(receiver.x, -receiver.z, noise_z);
        let noise = textureSampleLevel(smoke_noise_3d, linear_repeat, noise_pos * 0.007, 0.0).rg;
        field_alpha = clamp((noise.y + field_alpha) * field_alpha, 0.0, 1.0)
            * (0.85 + noise.x * 0.1);
    }
    field_alpha = field_alpha * smooth_range(20.0, 6.0, fire_age);
    if (field_alpha < 0.0001) {
        discard;
    }

    return vec4<f32>(field_u.tint.rgb, field_alpha) * strength;
}

@fragment
fn fs_inferno_influence_1x(in: FullscreenOut) -> @location(0) vec4<f32> {
    let dims = vec2<i32>(textureDimensions(scene_depth_1x, 0));
    let full_xy = frame.viewport_rect.xy + in.uv * frame.viewport_rect.zw;
    let pix = clamp(vec2<i32>(full_xy), vec2<i32>(0), dims - vec2<i32>(1));
    let depth = textureLoad(scene_depth_1x, pix, 0);
    return eval_inferno_at_depth(in.uv, depth);
}

@fragment
fn fs_inferno_influence_msaa(in: FullscreenOut) -> @location(0) vec4<f32> {
    let dims = vec2<i32>(textureDimensions(scene_depth_msaa));
    let full_xy = frame.viewport_rect.xy + in.uv * frame.viewport_rect.zw;
    let pix = clamp(vec2<i32>(full_xy), vec2<i32>(0), dims - vec2<i32>(1));
    let depth = textureLoad(scene_depth_msaa, pix, 0);
    return eval_inferno_at_depth(in.uv, depth);
}

@fragment
fn fs_inferno_upscale(in: FullscreenOut) -> @location(0) vec4<f32> {
    let sample = textureSampleLevel(inferno_influence_tex, linear_clamp, in.uv, 0.0);
    if (sample.a < 0.0001) {
        discard;
    }
    return sample;
}
