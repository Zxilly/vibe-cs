// Depth-only shadow caster pipelines for Vibe CS native Vulkan/DX12 renderer.
// Supports:
// - Static world map geometry (opaque & cutaway-aware)
// - Dynamic props (doors / breakables, exempt from cutaway)
// - Alpha-cutout foliage / grates / fences (sampling base albedo alpha)
// - GPU-skinned CS2 operators & weapons (`ActorVertexFull` + `ActorPbrMaterialUniforms`)
// (Volumetric smoke sun shadows use the dedicated 48x48x2ch voxel-projected atlas in
// `shadow_sample.wgsl`, avoiding double occlusion with the sun CSM cascades.)

struct ShadowPassUniforms {
    light_view_proj: mat4x4<f32>,
    // xyz = cutaway clip plane normal, w = plane constant (dot(n, p) + w < 0 => discard)
    clip_plane: vec4<f32>,
    // xyz = unit direction toward light (Y-up), w = pass flags (bit 0 = enable cutaway clip)
    light_dir_flags: vec4<f32>,
};

// Prefix of `MapMaterialUniforms` from `map_full.wgsl` (exact byte-offset match).
struct MapMaterialShadowUniforms {
    model: mat4x4<f32>,
    // x = flags0 (bit 13 = is_dynamic_prop), y = flags1, z = blend_kind, w = detail_mode
    flags: vec4<u32>,
    // x = alpha_cutoff, y = opacity, z = fade_opacity, w = overlay_depth_bias
    alpha_params: vec4<f32>,
    // x = metalness, y = reflectance, z = model_tint_amount, w = mask_channel
    pbr_params: vec4<f32>,
    // Base UV transform (scale_x, scale_y, offset_x, offset_y)
    uv_xform: vec4<f32>,
};

// Prefix of `ActorPbrMaterialUniforms` from `actor_pbr.wgsl` (exact byte-offset match).
struct ActorPbrMaterialShadowUniforms {
    // x = feature flags (bit 12 = FLAG_IS_CUTOUT = 4096u)
    flags: vec4<u32>,
    // x = alpha_cutoff
    surface_params: vec4<f32>,
};

@group(0) @binding(0) var<uniform> pass_u: ShadowPassUniforms;
@group(0) @binding(1) var shadow_alpha_sampler: sampler;

// Map / dynamic prop batch bindings (matches `MapFullPipelines::material_bgl`)
@group(1) @binding(0) var<uniform> batch: MapMaterialShadowUniforms;
@group(1) @binding(1) var tex_base: texture_2d<f32>;

// Skinned actor bindings (matches `ShadowSystem::actor_skin_bgl` and `ActorPbrPipelines::material_bgl`)
@group(1) @binding(0) var<storage, read> skin_bones: array<mat4x4<f32>>;
@group(2) @binding(0) var<uniform> actor_mat: ActorPbrMaterialShadowUniforms;
@group(2) @binding(1) var actor_albedo: texture_2d<f32>;

// ── Static Map & Dynamic Prop Casters ───────────────────────────────────────────────────

struct MapShadowVertexInput {
    @location(0) pos: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(5) tint: vec4<f32>,
};

struct MapShadowVertexOutput {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) tint_alpha: f32,
};

@vertex
fn vs_map_shadow(in: MapShadowVertexInput) -> MapShadowVertexOutput {
    var out: MapShadowVertexOutput;
    let wp = (batch.model * vec4<f32>(in.pos, 1.0)).xyz;
    out.clip_pos = pass_u.light_view_proj * vec4<f32>(wp, 1.0);
    out.world_pos = wp;
    out.uv = in.uv * batch.uv_xform.xy + batch.uv_xform.zw;
    out.tint_alpha = in.tint.a;
    return out;
}

@fragment
fn fs_map_opaque(in: MapShadowVertexOutput) {
    let pass_flags = u32(pass_u.light_dir_flags.w + 0.5);
    let is_dynamic_prop = (batch.flags.x & 8192u) != 0u;
    if ((pass_flags & 1u) != 0u && !is_dynamic_prop) {
        if (dot(pass_u.clip_plane.xyz, in.world_pos) + pass_u.clip_plane.w < 0.0) {
            discard;
        }
    }
}

@fragment
fn fs_map_cutout(in: MapShadowVertexOutput) {
    let pass_flags = u32(pass_u.light_dir_flags.w + 0.5);
    let is_dynamic_prop = (batch.flags.x & 8192u) != 0u;
    if ((pass_flags & 1u) != 0u && !is_dynamic_prop) {
        if (dot(pass_u.clip_plane.xyz, in.world_pos) + pass_u.clip_plane.w < 0.0) {
            discard;
        }
    }
    let alpha = textureSample(tex_base, shadow_alpha_sampler, in.uv).a * in.tint_alpha * batch.alpha_params.y;
    if (alpha < batch.alpha_params.x) {
        discard;
    }
}

// ── GPU-Skinned Actor & Weapon Casters (`ActorVertexFull`) ──────────────────────────────

struct ActorShadowVertexInput {
    @location(0) pos: vec3<f32>,
    @location(4) uv: vec2<f32>,
    @location(6) joints: vec4<u32>,
    @location(7) weights: vec4<f32>,
};

struct ActorShadowVertexOutput {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_actor_shadow(
    in: ActorShadowVertexInput,
    @builtin(instance_index) base_slot: u32,
) -> ActorShadowVertexOutput {
    let raw_w_sum = in.weights.x + in.weights.y + in.weights.z + in.weights.w;
    var skin: mat4x4<f32>;
    if (raw_w_sum <= 1e-5) {
        skin = skin_bones[base_slot];
    } else {
        let w = in.weights / raw_w_sum;
        skin = skin_bones[base_slot + in.joints.x] * w.x
             + skin_bones[base_slot + in.joints.y] * w.y
             + skin_bones[base_slot + in.joints.z] * w.z
             + skin_bones[base_slot + in.joints.w] * w.w;
    }

    let wp = (skin * vec4<f32>(in.pos, 1.0)).xyz;
    var out: ActorShadowVertexOutput;
    out.clip_pos = pass_u.light_view_proj * vec4<f32>(wp, 1.0);
    out.uv = in.uv;
    return out;
}

@fragment
fn fs_actor_cutout(in: ActorShadowVertexOutput) {
    let is_cutout = (actor_mat.flags.x & 4096u) != 0u;
    let sample_alpha = textureSample(actor_albedo, shadow_alpha_sampler, in.uv).a;
    if (is_cutout && sample_alpha < actor_mat.surface_params.x) {
        discard;
    }
}
