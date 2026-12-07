// Shared WGSL Shadow & Dynamic Point-Light Sampling Module (`@group(3)`).
// Designed to be composed directly into `map.wgsl` and `actor.wgsl` / `actor_pbr.wgsl`
// via `vibe_cs_renderer::shadows_gpu::SHADOW_SAMPLE_WGSL`.
//
// Byte-aligned to `ShadowSystemUniforms` (`#[repr(C)]`, 864 bytes, 16-byte aligned).

struct ShadowSystemUniforms {
    // Cascade 0 (near, 2048x2048) & Cascade 1 (far, 1024x1024) world-to-shadow-texture matrices.
    sun_cascade_matrices: array<mat4x4<f32>, 2>,
    // Per-cascade: [texel_world_size, texel_world_size / depth_range, active_uv_scale, resolution_px]
    sun_cascade_params: array<vec4<f32>, 2>,
    // xyz = unit vector toward sun (Y-up), w = penumbra world radius
    sun_dir_penumbra: vec4<f32>,
    // xyz = light-space right basis, w = sun shadow mode (0 = Off, 1 = Fast, 2 = Full)
    sun_right_mode: vec4<f32>,
    // xyz = light-space up basis, w = active local dynamic shadow slot count (0..4)
    sun_up_local_count: vec4<f32>,
    // View-depth row: view_depth = dot(vec4(world_pos, 1.0), sun_view_depth)
    sun_view_depth: vec4<f32>,
    // [crossfade_start, crossfade_end, dynamic_point_light_count, smoke_sphere_count]
    sun_crossfade_counts: vec4<f32>,
    // 4 local dynamic shadow world-to-light-texture matrices
    local_matrices: array<mat4x4<f32>, 4>,
    // 4 atlas quadrant rects [u_min, v_min, u_size, v_size] inside 1024x1024 atlas
    local_tiles: array<vec4<f32>, 4>,
    // Baked local light index assigned to each atlas slot (-1 if unused)
    local_slots: vec4<i32>,
    // 4 dynamic combat point lights: xyz = world pos, w = radius
    point_pos_radius: array<vec4<f32>, 4>,
    // 4 dynamic combat point lights: rgb = linear color, w = intensity
    point_color_intensity: array<vec4<f32>, 4>,
    // Up to 8 volumetric smoke shadow spheres: xyz = world center, w = radius
    smoke_pos_radius: array<vec4<f32>, 8>,
    // Packed opacities for the 8 smoke spheres: [op0..3] and [op4..7]
    smoke_opacities: array<vec4<f32>, 2>,
};

@group(3) @binding(0) var<uniform> shadow_u: ShadowSystemUniforms;
@group(3) @binding(1) var shadow_sun_depth: texture_depth_2d_array;
@group(3) @binding(2) var shadow_local_depth: texture_depth_2d;
@group(3) @binding(3) var shadow_cmp_sampler: sampler_comparison;

// Vogel disk offsets ordered so the first 4 taps probe all four quadrants before
// refining continuous penumbrae with all 12 taps (matches CS2 playerSunShadows.ts).
const SHADOW_VOGEL_OFFSETS: array<vec2<f32>, 12> = array<vec2<f32>, 12>(
    vec2<f32>( 0.32859454,  0.42859339), // index 3 (+, +)
    vec2<f32>(-0.26069927,  0.23882188), // index 1 (-, +)
    vec2<f32>(-0.36437900, -0.70158959), // index 7 (-, -)
    vec2<f32>( 0.57122503, -0.36336661), // index 5 (+, -)
    vec2<f32>( 0.20412415,  0.00000000), // index 0
    vec2<f32>( 0.03990420, -0.45468779), // index 2
    vec2<f32>(-0.60301140, -0.10666423), // index 4
    vec2<f32>(-0.19106360,  0.71074705), // index 6
    vec2<f32>( 0.79055667,  0.28871003), // index 8
    vec2<f32>(-0.82244249,  0.33949230), // index 9
    vec2<f32>( 0.39647162, -0.84723683), // index 10
    vec2<f32>( 0.29298245,  0.93407420), // index 11
);

const SHADOW_LOCAL_PCF_OFFSETS: array<vec2<f32>, 4> = array<vec2<f32>, 4>(
    vec2<f32>(-0.75, -0.25),
    vec2<f32>( 0.25, -0.75),
    vec2<f32>( 0.75,  0.25),
    vec2<f32>(-0.25,  0.75),
);

fn shadow_ign_angle(screen_xy: vec2<f32>) -> f32 {
    let n = fract(52.9829189 * fract(dot(screen_xy, vec2<f32>(0.06711056, 0.00583715))));
    return 6.2831853 * n;
}

fn shadow_coverage_fade(uvz: vec3<f32>) -> f32 {
    let edge = min(uvz, vec3<f32>(1.0) - uvz);
    return smoothstep(0.0, 0.035, min(edge.x, edge.y)) * smoothstep(0.0, 0.02, edge.z);
}

fn shadow_tap_sun_cascade(
    uvz: vec3<f32>,
    slope: vec2<f32>,
    bias: f32,
    layer: i32,
    active_uv_scale: f32,
    resolution_px: f32,
    offset_texels: vec2<f32>,
) -> f32 {
    let pixel = clamp(uvz.xy * resolution_px + offset_texels, vec2<f32>(0.5), vec2<f32>(resolution_px - 0.5));
    let sample_uv = (pixel / resolution_px) * active_uv_scale;
    let ref_depth = clamp(uvz.z + dot(slope, offset_texels) - bias, 0.0, 1.0);
    return textureSampleCompareLevel(shadow_sun_depth, shadow_cmp_sampler, sample_uv, layer, ref_depth);
}

fn shadow_filter_sun_cascade(
    uvz: vec3<f32>,
    params: vec4<f32>,
    receiver_slope: vec2<f32>,
    rotation: vec2<f32>,
    layer: i32,
    full_quality: bool,
) -> f32 {
    let texel_world = max(params.x, 1e-6);
    let depth_scale = params.y;
    let active_uv_scale = params.z;
    let resolution_px = params.w;

    let slope = receiver_slope * depth_scale;
    let bias = 0.12 * depth_scale + 0.5 * dot(abs(slope), vec2<f32>(1.0));
    let penumbra_radius = clamp(shadow_u.sun_dir_penumbra.w / texel_world, 0.85, 4.0);

    let axis = rotation * penumbra_radius;
    let disk = mat2x2<f32>(axis, vec2<f32>(-axis.y, axis.x));

    var sum: f32 = 0.0;
    for (var i: u32 = 0u; i < 4u; i = i + 1u) {
        let tap_off = disk * SHADOW_VOGEL_OFFSETS[i];
        sum = sum + shadow_tap_sun_cascade(uvz, slope, bias, layer, active_uv_scale, resolution_px, tap_off);
    }
    let coarse = sum * 0.25;
    if (!full_quality) {
        return coarse;
    }

    // 4-quadrant early-out: only take the remaining 8 Vogel taps inside penumbra edges.
    if (sum > 0.0 && sum < 4.0) {
        let edge_weight = smoothstep(0.0, 0.75, min(sum, 4.0 - sum));
        for (var i: u32 = 4u; i < 12u; i = i + 1u) {
            let tap_off = disk * SHADOW_VOGEL_OFFSETS[i];
            sum = sum + shadow_tap_sun_cascade(uvz, slope, bias, layer, active_uv_scale, resolution_px, tap_off);
        }
        return mix(coarse, sum / 12.0, edge_weight);
    }
    return coarse;
}

/// Evaluates dual-cascade sun shadow visibility in `[0.0, 1.0]` (`1.0` = lit, `0.0` = shadowed).
/// Respects `ShadowQuality`:
/// - `Off`  (0): returns `1.0` immediately.
/// - `Fast` (1): 1-cascade (near) 4-tap rotated PCF.
/// - `Full` (2): 2-cascade 12-tap IGN-rotated Vogel-disk PCF + normal-offset + slope bias + crossfade.
fn sample_sun_shadow_csm(world_pos: vec3<f32>, world_normal: vec3<f32>, frag_coord_xy: vec2<f32>) -> f32 {
    let mode = u32(shadow_u.sun_right_mode.w + 0.5);
    if (mode == 0u) {
        return 1.0;
    }

    let sun_dir = shadow_u.sun_dir_penumbra.xyz;
    let ndotl = clamp(dot(world_normal, sun_dir), 0.0, 1.0);
    if (ndotl <= 0.0) {
        return 1.0;
    }

    // Receiver-plane slope in shadow texture space (+u = +right, +v = -up in Vulkan/wgpu).
    let receiver_slope = clamp(
        vec2<f32>(
            dot(world_normal, shadow_u.sun_right_mode.xyz),
            -dot(world_normal, shadow_u.sun_up_local_count.xyz),
        ) / ndotl,
        vec2<f32>(-4.0),
        vec2<f32>(4.0),
    );
    let normal_offset = world_normal * mix(0.38, 0.08, ndotl);

    let angle = shadow_ign_angle(frag_coord_xy);
    let rotation = vec2<f32>(cos(angle), sin(angle));
    let full_quality = mode >= 2u;

    let params0 = shadow_u.sun_cascade_params[0];
    let near_pos = world_pos + normal_offset * params0.x;
    let near_uvz = (shadow_u.sun_cascade_matrices[0] * vec4<f32>(near_pos, 1.0)).xyz;
    let near_cov = shadow_coverage_fade(near_uvz);

    if (!full_quality) {
        if (near_cov <= 0.0) {
            return 1.0;
        }
        let near_vis = shadow_filter_sun_cascade(near_uvz, params0, receiver_slope, rotation, 0, false);
        return mix(1.0, near_vis, near_cov);
    }

    let view_depth = dot(vec4<f32>(world_pos, 1.0), shadow_u.sun_view_depth);
    let crossfade = shadow_u.sun_crossfade_counts.xy;

    var near_weight: f32 = 0.0;
    var near_vis: f32 = 1.0;
    if (crossfade.y > 0.0 && view_depth < crossfade.y) {
        near_weight = (1.0 - smoothstep(crossfade.x, crossfade.y, view_depth)) * near_cov;
        if (near_weight > 0.0) {
            near_vis = shadow_filter_sun_cascade(near_uvz, params0, receiver_slope, rotation, 0, true);
        }
    }

    if (near_weight >= 1.0) {
        return near_vis;
    }

    let params1 = shadow_u.sun_cascade_params[1];
    let far_pos = world_pos + normal_offset * params1.x;
    let far_uvz = (shadow_u.sun_cascade_matrices[1] * vec4<f32>(far_pos, 1.0)).xyz;
    let far_cov = shadow_coverage_fade(far_uvz);

    var far_vis: f32 = 1.0;
    if (far_cov > 0.0) {
        let sampled_far = shadow_filter_sun_cascade(far_uvz, params1, receiver_slope, rotation, 1, true);
        far_vis = mix(1.0, sampled_far, far_cov);
    }
    return mix(far_vis, near_vis, near_weight);
}

/// Evaluates 4-tap PCF dynamic shadow visibility in `[0.0, 1.0]` for a specific local atlas slot `0..3`.
fn sample_local_shadow_slot(slot: u32, world_pos: vec3<f32>, world_normal: vec3<f32>) -> f32 {
    let biased_pos = world_pos + world_normal * 1.5;
    let clip = shadow_u.local_matrices[slot] * vec4<f32>(biased_pos, 1.0);
    if (clip.w <= 1e-5) {
        return 1.0;
    }
    let uvz = clip.xyz / clip.w;
    let edge = min(uvz, vec3<f32>(1.0) - uvz);
    if (min(edge.x, min(edge.y, edge.z)) <= 0.0) {
        return 1.0;
    }

    let inv_atlas: f32 = 1.0 / 1024.0;
    let half_texel = vec2<f32>(0.5 * inv_atlas);
    let tile = shadow_u.local_tiles[slot];
    let tile_min = tile.xy + half_texel;
    let tile_max = tile.xy + tile.zw - half_texel;
    let base_uv = uvz.xy * tile.zw + tile.xy;
    let ref_depth = clamp(uvz.z - 0.0015, 0.0, 1.0);

    var sum: f32 = 0.0;
    for (var i: u32 = 0u; i < 4u; i = i + 1u) {
        let tap_uv = clamp(base_uv + SHADOW_LOCAL_PCF_OFFSETS[i] * inv_atlas, tile_min, tile_max);
        sum = sum + textureSampleCompareLevel(shadow_local_depth, shadow_cmp_sampler, tap_uv, ref_depth);
    }
    let fade = smoothstep(0.0, 0.04, min(edge.x, edge.y)) * smoothstep(0.0, 0.02, edge.z);
    return mix(1.0, sum * 0.25, fade);
}

/// Evaluates 4-tap PCF dynamic shadow visibility in `[0.0, 1.0]` for a baked local light index.
fn sample_local_shadow_atlas(light_index: i32, world_pos: vec3<f32>, world_normal: vec3<f32>) -> f32 {
    let count = min(u32(shadow_u.sun_up_local_count.w + 0.5), 4u);
    if (count == 0u || light_index < 0) {
        return 1.0;
    }
    let slots = shadow_u.local_slots;
    for (var i: u32 = 0u; i < count; i = i + 1u) {
        var assigned: i32 = slots.w;
        if (i == 0u) {
            assigned = slots.x;
        } else if (i == 1u) {
            assigned = slots.y;
        } else if (i == 2u) {
            assigned = slots.z;
        }
        if (assigned == light_index) {
            return sample_local_shadow_slot(i, world_pos, world_normal);
        }
    }
    return 1.0;
}

/// Evaluates up to 4 transient combat point lights (muzzle flash, C4 LED, molotov glow, HE flash)
/// with smooth quadratic radial falloff and inverse-square distance attenuation.
fn evaluate_dynamic_point_lights(world_pos: vec3<f32>, world_normal: vec3<f32>) -> vec3<f32> {
    let count = min(u32(shadow_u.sun_crossfade_counts.z + 0.5), 4u);
    var light = vec3<f32>(0.0);
    for (var i: u32 = 0u; i < count; i = i + 1u) {
        let pr = shadow_u.point_pos_radius[i];
        let to_light = pr.xyz - world_pos;
        let d2 = dot(to_light, to_light);
        let r2 = pr.w * pr.w;
        if (d2 >= r2 || r2 <= 1e-6) {
            continue;
        }
        let ci = shadow_u.point_color_intensity[i];
        let radial = max(0.0, 1.0 - d2 / max(r2, 1e-6));
        let facing = max(0.0, dot(world_normal, to_light) * inverseSqrt(max(d2, 0.01)));
        let atten = ci.w * facing * radial * radial / (1.0 + d2 * 0.002);
        light = light + ci.rgb * atten;
    }
    return light;
}

/// Optional analytical ray-sphere soft sun occlusion for active smoke clouds outside or alongside
/// depth-cascade smoke rendering. Returns visibility in `[0.05, 1.0]`.
fn evaluate_smoke_sun_occlusion(world_pos: vec3<f32>) -> f32 {
    let count = min(u32(shadow_u.sun_crossfade_counts.w + 0.5), 8u);
    if (count == 0u) {
        return 1.0;
    }
    let sun_dir = shadow_u.sun_dir_penumbra.xyz;
    var coverage: f32 = 0.0;
    for (var i: u32 = 0u; i < count; i = i + 1u) {
        let sr = shadow_u.smoke_pos_radius[i];
        let radius = sr.w;
        if (radius <= 0.1) {
            continue;
        }
        let oc = sr.xyz - world_pos;
        let proj = dot(oc, sun_dir);
        if (proj <= -radius) {
            continue;
        }
        let perp2 = dot(oc, oc) - proj * proj;
        let r2 = radius * radius;
        if (perp2 >= r2) {
            continue;
        }
        let half_chord = sqrt(max(r2 - perp2, 0.0));
        let t_enter = max(0.0, proj - half_chord);
        let t_exit = max(0.0, proj + half_chord);
        let chord_frac = clamp((t_exit - t_enter) / (2.0 * radius), 0.0, 1.0);
        let packed = select(shadow_u.smoke_opacities[0], shadow_u.smoke_opacities[1], i >= 4u);
        let lane = i & 3u;
        var opacity: f32 = packed.w;
        if (lane == 0u) {
            opacity = packed.x;
        } else if (lane == 1u) {
            opacity = packed.y;
        } else if (lane == 2u) {
            opacity = packed.z;
        }
        coverage = coverage + smoothstep(0.0, 0.85, chord_frac) * opacity * 0.92;
    }
    return 1.0 - min(coverage, 0.95);
}
