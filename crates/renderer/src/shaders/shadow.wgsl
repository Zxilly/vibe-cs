// Depth-only shadow caster pipelines for Vibe CS native Vulkan/wgpu renderer.
// Supports:
// - Static world map geometry (opaque & cutaway-aware)
// - Dynamic props (doors / breakables, exempt from cutaway)
// - Alpha-cutout foliage / grates / fences (sampling base albedo alpha)
// - GPU-skinned CS2 operators & weapons (opaque & alpha-cutout)
// - Volumetric smoke shadow casters (IGN stochastic depth dither for soft PCF cloud shadows)

struct ShadowPassUniforms {
    light_view_proj: mat4x4<f32>,
    // xyz = cutaway clip plane normal, w = plane constant (dot(n, p) + w < 0 => discard)
    clip_plane: vec4<f32>,
    // xyz = unit direction toward light (Y-up), w = pass flags (bit 0 = enable cutaway clip)
    light_dir_flags: vec4<f32>,
};

struct BatchUniforms {
    model: mat4x4<f32>,
    // x: flags bitmask (bit 9 = is_cutout, bit 11 = is_sky, bit 13 = is_dynamic_prop)
    // y: blend_kind, z: alpha_cutoff, w: opacity
    params0: vec4<f32>,
    params1: vec4<f32>,
    uv_xform: vec4<f32>,
    l0_u: vec4<f32>,
    l0_v: vec4<f32>,
    l1_u: vec4<f32>,
    l1_v: vec4<f32>,
    l2_u: vec4<f32>,
    l2_v: vec4<f32>,
    hband0: vec4<f32>,
    hband1: vec4<f32>,
    hband2: vec4<f32>,
    n0_u: vec4<f32>,
    n0_v: vec4<f32>,
    ao0_u: vec4<f32>,
    ao0_v: vec4<f32>,
    color_tint: vec4<f32>,
    tint1: vec4<f32>,
    tint2: vec4<f32>,
};

struct ActorMaterialUniforms {
    // x: flags (bit 2 = is_cutout), y: alpha_cutoff, z: metalness, w: reflectance
    params: vec4<f32>,
    tint: vec4<f32>,
};

@group(0) @binding(0) var<uniform> pass_u: ShadowPassUniforms;
@group(0) @binding(1) var shadow_alpha_sampler: sampler;

// Map / dynamic prop batch bindings (matches PipelineSet::map_batch_bgl)
@group(1) @binding(0) var<uniform> batch: BatchUniforms;
@group(1) @binding(1) var tex_base: texture_2d<f32>;

// Skinned actor bindings (matches PipelineSet::actor_skin_bgl and actor_mat_bgl)
@group(1) @binding(0) var<storage, read> skin_bones: array<mat4x4<f32>>;
@group(2) @binding(0) var<uniform> actor_mat: ActorMaterialUniforms;
@group(2) @binding(1) var actor_albedo: texture_2d<f32>;

fn shadow_pass_ign(pix: vec2<f32>) -> f32 {
    return fract(52.9829189 * fract(dot(pix, vec2<f32>(0.06711056, 0.00583715))));
}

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
    let batch_flags = u32(batch.params0.x + 0.5);
    let is_dynamic_prop = (batch_flags & 8192u) != 0u;
    if ((pass_flags & 1u) != 0u && !is_dynamic_prop) {
        if (dot(pass_u.clip_plane.xyz, in.world_pos) + pass_u.clip_plane.w < 0.0) {
            discard;
        }
    }
}

@fragment
fn fs_map_cutout(in: MapShadowVertexOutput) {
    let pass_flags = u32(pass_u.light_dir_flags.w + 0.5);
    let batch_flags = u32(batch.params0.x + 0.5);
    let is_dynamic_prop = (batch_flags & 8192u) != 0u;
    if ((pass_flags & 1u) != 0u && !is_dynamic_prop) {
        if (dot(pass_u.clip_plane.xyz, in.world_pos) + pass_u.clip_plane.w < 0.0) {
            discard;
        }
    }
    let alpha = textureSample(tex_base, shadow_alpha_sampler, in.uv).a * in.tint_alpha * batch.params0.w;
    if (alpha < batch.params0.z) {
        discard;
    }
}

// ── GPU-Skinned Actor & Weapon Casters ──────────────────────────────────────────────────

struct ActorShadowVertexInput {
    @location(0) pos: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) joints: vec4<u32>,
    @location(4) weights: vec4<f32>,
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
    let w_sum = max(in.weights.x + in.weights.y + in.weights.z + in.weights.w, 1e-5);
    let w = in.weights / w_sum;
    let skin = skin_bones[base_slot + in.joints.x] * w.x
             + skin_bones[base_slot + in.joints.y] * w.y
             + skin_bones[base_slot + in.joints.z] * w.z
             + skin_bones[base_slot + in.joints.w] * w.w;

    let wp = (skin * vec4<f32>(in.pos, 1.0)).xyz;
    var out: ActorShadowVertexOutput;
    out.clip_pos = pass_u.light_view_proj * vec4<f32>(wp, 1.0);
    out.uv = in.uv;
    return out;
}

@fragment
fn fs_actor_cutout(in: ActorShadowVertexOutput) {
    let flags = u32(actor_mat.params.x + 0.5);
    let is_cutout = (flags & 4u) != 0u;
    let sample_alpha = textureSample(actor_albedo, shadow_alpha_sampler, in.uv).a;
    if (is_cutout && sample_alpha < actor_mat.params.y) {
        discard;
    }
}

// ── Volumetric Smoke Shadow Casters ─────────────────────────────────────────────────────

struct SmokeShadowVertexInput {
    @location(0) local_pos: vec3<f32>,
    @location(1) local_normal: vec3<f32>,
    @location(2) center_radius: vec4<f32>,
    @location(3) opacity_pad: vec4<f32>,
};

struct SmokeShadowVertexOutput {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) world_normal: vec3<f32>,
    @location(1) opacity: f32,
};

@vertex
fn vs_smoke_shadow(in: SmokeShadowVertexInput) -> SmokeShadowVertexOutput {
    let wp = in.center_radius.xyz + in.local_pos * in.center_radius.w;
    var out: SmokeShadowVertexOutput;
    out.clip_pos = pass_u.light_view_proj * vec4<f32>(wp, 1.0);
    out.world_normal = in.local_normal;
    out.opacity = clamp(in.opacity_pad.x, 0.0, 1.0);
    return out;
}

@fragment
fn fs_smoke_shadow(in: SmokeShadowVertexOutput) {
    let light_dir = normalize(pass_u.light_dir_flags.xyz + vec3<f32>(0.0, 1e-5, 0.0));
    let n = normalize(in.world_normal + vec3<f32>(0.0, 1e-5, 0.0));
    // Soft spherical optical depth: thicker in the cloud core, feathering smoothly at silhouette edges.
    let chord = abs(dot(n, light_dir));
    let coverage = clamp(in.opacity * pow(chord, 0.65) * 0.95, 0.0, 0.95);
    if (coverage <= 0.02 || shadow_pass_ign(in.clip_pos.xy) > coverage) {
        discard;
    }
}
