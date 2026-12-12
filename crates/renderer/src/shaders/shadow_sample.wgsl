// Shared WGSL Shadow & Dynamic Point-Light Sampling Module (`@group(3)`).
// Designed to be composed directly into `map.wgsl` and `actor.wgsl` / `actor_pbr.wgsl`
// via `vibe_cs_renderer::shadows_gpu::SHADOW_SAMPLE_WGSL`.
//
// Byte-aligned to `ShadowSystemUniforms` (`#[repr(C)]`, 2800 bytes, 16-byte aligned).

// Full-sphere 6-face planar omni casters (`omni_shadows.rs`, 1008 bytes): caster `o` face `f`
// (+X, -X, +Y, -Y, +Z, -Z) lives at index `o * 6 + f` and atlas tile `4 + o * 6 + f`.
struct OmniShadowUniforms {
    face_matrices: array<mat4x4<f32>, 12>,
    // [u_min, v_min, u_size, v_size] per face tile inside the local shadow atlas
    face_tiles: array<vec4<f32>, 12>,
    // xyz = world light position, w = unused
    pos: array<vec4<f32>, 2>,
    // [light_index0, light_index1, active_omni_count, 0] (-1 = unused)
    slots: vec4<i32>,
};

struct ShadowSystemUniforms {
    // Cascade 0 (near, 2048x2048) & cascades 1-3 (1024x1024 sub-viewports) world-to-shadow-texture matrices.
    sun_cascade_matrices: array<mat4x4<f32>, 4>,
    // Per-cascade: [texel_world_size, texel_world_size / depth_range, active_uv_scale, resolution_px]
    sun_cascade_params: array<vec4<f32>, 4>,
    // xyz = unit vector toward sun (Y-up), w = tan(sun angular diameter / 2) (PCSS penumbra radius slope)
    sun_dir_penumbra: vec4<f32>,
    // xyz = light-space right basis, w = sun shadow mode (0 = Off, 1 = Fast, 2 = Full)
    sun_right_mode: vec4<f32>,
    // xyz = light-space up basis, w = active local dynamic shadow slot count (0..4)
    sun_up_local_count: vec4<f32>,
    // View-depth row: view_depth = dot(vec4(world_pos, 1.0), sun_view_depth)
    sun_view_depth: vec4<f32>,
    // [cascade_crossfade_width, active_cascade_count, dynamic_point_light_count, smoke_sphere_count]
    sun_crossfade_counts: vec4<f32>,
    // View-depth end of each sun cascade
    sun_cascade_splits: vec4<f32>,
    // [min_kernel_texels, max_kernel_texels, slope_scale_bias, normal_offset_texels]
    sun_pcss: vec4<f32>,
    // 4 local dynamic shadow world-to-light-texture matrices
    local_matrices: array<mat4x4<f32>, 4>,
    // 4 atlas quadrant rects [u_min, v_min, u_size, v_size] inside the local shadow atlas
    local_tiles: array<vec4<f32>, 4>,
    // Baked local light index assigned to each atlas slot (-1 if unused)
    local_slots: vec4<i32>,
    // [inv_local_atlas_size, local_atlas_size, 0.0, 0.0]
    local_atlas_params: vec4<f32>,
    // 4 dynamic combat point lights: xyz = world pos, w = radius
    point_pos_radius: array<vec4<f32>, 4>,
    // 4 dynamic combat point lights: rgb = linear color, w = intensity
    point_color_intensity: array<vec4<f32>, 4>,
    // Up to 16 volumetric smoke shadow spheres (analytic fallback): xyz = world center, w = radius
    smoke_pos_radius: array<vec4<f32>, 16>,
    // Packed opacities for up to 16 smoke spheres: [op0..3], [op4..7], [op8..11], [op12..15]
    smoke_opacities: array<vec4<f32>, 4>,
    // Voxel-projected 48x48x2ch smoke shadow basis in Source Z-up space (`968dc392:smokeSunShadows.ts`):
    // xyz = U basis, w = active voxel smoke caster count (0..16)
    smoke_shadow_u: vec4<f32>,
    // xyz = V basis, w = 0.0
    smoke_shadow_v: vec4<f32>,
    // xyz = unit sun vector in Source Z-up space, w = 0.0
    smoke_shadow_sun: vec4<f32>,
    // Up to 16 voxel-projected smoke shadow rects [u_min, v_min, inv_u_span, inv_v_span]
    smoke_shadow_rects: array<vec4<f32>, 16>,
    // Up to 16 voxel-projected smoke shadow intervals [depth_start, inv_depth_span, weight, layer]
    smoke_shadow_depths: array<vec4<f32>, 16>,
    // Full-sphere 6-face planar omni local dynamic shadow casters
    omni: OmniShadowUniforms,
};

@group(3) @binding(0) var<uniform> shadow_u: ShadowSystemUniforms;
@group(3) @binding(1) var shadow_sun_depth: texture_depth_2d_array;
@group(3) @binding(2) var shadow_local_depth: texture_depth_2d;
@group(3) @binding(3) var shadow_cmp_sampler: sampler_comparison;
@group(3) @binding(4) var shadow_smoke_atlas: texture_2d_array<f32>;
@group(3) @binding(5) var shadow_smoke_sampler: sampler;
// Static world depth cache. Layer 4 holds near world casters for viewmodels on baked maps.
@group(3) @binding(6) var shadow_sun_static_depth: texture_depth_2d_array;
@group(3) @binding(7) var screen_sao_tex: texture_2d<f32>;
struct ScreenShadowParams {
    inverse_size: vec4<f32>, // SAO.xy, particle.zw
    particle: vec4<f32>, // distance intercept, slope, enabled, unused
};
@group(3) @binding(8) var<uniform> screen_shadow: ScreenShadowParams;
@group(3) @binding(9) var particle_shadow_buffer: texture_2d<f32>;

fn sample_screen_sao(framebuffer_xy: vec2<f32>) -> f32 {
    let uv = framebuffer_xy * screen_shadow.inverse_size.xy;
    return textureSampleLevel(screen_sao_tex, shadow_smoke_sampler, uv, 0.0).r;
}

// cables PS :946-955, character PS :883-893 and smoke_volume_cs :32381.
fn particle_sun_visibility(csm: f32, dist: f32, pixel: vec2<f32>) -> f32 {
    if (screen_shadow.particle.z == 0.0 || shadow_u.sun_crossfade_counts.y == 0.0 || shadow_u.sun_right_mode.w == 0.0) {
        return csm;
    }
    let faded = mix(csm, 1.0, saturate(dist * screen_shadow.particle.y + screen_shadow.particle.x));
    let uv = pixel * screen_shadow.inverse_size.zw;
    return min(faded, textureSampleLevel(particle_shadow_buffer, shadow_smoke_sampler, uv, 0.0).z);
}


// csgo_character PS static 4 dyn 2 and csgo_lightmappedgeneric PS quality one.
// The shader uses signed N.H squared, the same roughness for D and k, and L.H for Fresnel.
fn csgo_sun_ggx(roughness: f32, noh: f32, nol: f32, nov: f32) -> f32 {
    let a = roughness * roughness;
    let d = a / ((noh * noh) * (a * a - 1.0) + 1.0);
    let k1 = roughness + 1.0;
    let k = (k1 * k1) * 0.125;
    let ik = 1.0 - k;
    return (d * d) / ((4.0 * (nol * ik + k)) * (nov * ik + k));
}

fn csgo_sun_fresnel(f0: vec3<f32>, loh: f32) -> vec3<f32> {
    return f0 + (vec3<f32>(1.0) - f0) * pow(max(1e-6, 1.0 - max(0.0, loh)), 5.0);
}

// Installed build 27215354, scenesystem.dll: registrations at RVAs 0x1118f, 0x1123f,
// 0x11659 and coefficient construction at 0x1af917-0x1af992.
fn csgo_env_normalization_cap(roughness: f32) -> f32 {
    let lb_cubemap_normalization_max = 32.0;
    let lb_cubemap_normalization_roughness_begin = 0.100000001490116119384765625;
    // r_directional_lightmaps is enabled by default, so the upper endpoint is zero.
    let slope = (lb_cubemap_normalization_max - 1.0) / (0.0 - lb_cubemap_normalization_roughness_begin);
    let intercept = lb_cubemap_normalization_max - slope;
    return max(roughness * slope + intercept, 1.0);
}

const VIEWMODEL_STATIC_LAYER: i32 = 4;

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
    viewmodel: bool,
) -> f32 {
    let pixel = clamp(uvz.xy * resolution_px + offset_texels, vec2<f32>(0.5), vec2<f32>(resolution_px - 0.5));
    let sample_uv = (pixel / resolution_px) * active_uv_scale;
    let ref_depth = clamp(uvz.z + dot(slope, offset_texels) - bias, 0.0, 1.0);
    let dynamic_lit = textureSampleCompareLevel(shadow_sun_depth, shadow_cmp_sampler, sample_uv, layer, ref_depth);
    let static_lit = textureSampleCompareLevel(shadow_sun_static_depth, shadow_cmp_sampler, sample_uv, layer, ref_depth);
    var lit = min(dynamic_lit, static_lit);
    if (viewmodel) {
        lit = min(lit, textureSampleCompareLevel(
            shadow_sun_static_depth, shadow_cmp_sampler, sample_uv, VIEWMODEL_STATIC_LAYER, ref_depth,
        ));
    }
    return lit;
}

const SUN_PCSS_BLOCKER_TAPS: u32 = 8u;
const SUN_CONSTANT_BIAS_TEXELS: f32 = 0.2;

// Contact-hardening blocker search over `min(static, dynamic)` depth.
// Returns `(average_blocker_depth, blocker_count)`.
fn shadow_sun_blocker_search(
    uvz: vec3<f32>,
    slope: vec2<f32>,
    bias: f32,
    layer: i32,
    resolution_px: f32,
    disk: mat2x2<f32>,
    viewmodel: bool,
) -> vec2<f32> {
    var depth_sum: f32 = 0.0;
    var count: f32 = 0.0;
    for (var i: u32 = 0u; i < SUN_PCSS_BLOCKER_TAPS; i = i + 1u) {
        let off = disk * SHADOW_VOGEL_OFFSETS[i];
        let pixel = clamp(uvz.xy * resolution_px + off, vec2<f32>(0.0), vec2<f32>(resolution_px - 1.0));
        let coord = vec2<i32>(pixel);
        var blocker = min(
            textureLoad(shadow_sun_depth, coord, layer, 0),
            textureLoad(shadow_sun_static_depth, coord, layer, 0),
        );
        if (viewmodel) {
            blocker = min(blocker, textureLoad(shadow_sun_static_depth, coord, VIEWMODEL_STATIC_LAYER, 0));
        }
        if (blocker < uvz.z + dot(slope, off) - bias) {
            depth_sum = depth_sum + blocker;
            count = count + 1.0;
        }
    }
    return vec2<f32>(depth_sum / max(count, 1.0), count);
}

// Contact-hardening PCSS: blocker search, then Vogel PCF with
// `penumbra = clamp((z_receiver - z_blocker) * tan(sun_angle / 2), min_kernel, max_kernel)`.
fn shadow_filter_sun_cascade(
    uvz: vec3<f32>,
    params: vec4<f32>,
    receiver_slope: vec2<f32>,
    rotation: vec2<f32>,
    layer: i32,
    full_quality: bool,
    viewmodel: bool,
) -> f32 {
    let depth_scale = max(params.y, 1e-9);
    let active_uv_scale = params.z;
    let resolution_px = params.w;
    let min_kernel = shadow_u.sun_pcss.x;
    let max_kernel = shadow_u.sun_pcss.y;

    // Authored slope-scale depth bias (per-texel receiver depth slope) plus a constant texel bias.
    let slope = receiver_slope * depth_scale;
    let bias = SUN_CONSTANT_BIAS_TEXELS * depth_scale
        + shadow_u.sun_pcss.z * 0.5 * max(abs(slope.x), abs(slope.y));
    let basis = mat2x2<f32>(rotation, vec2<f32>(-rotation.y, rotation.x));

    var radius = min_kernel;
    var taps = 4u;
    if (full_quality) {
        let blockers = shadow_sun_blocker_search(uvz, slope, bias, layer, resolution_px, basis * max_kernel, viewmodel);
        if (blockers.y < 0.5) {
            return 1.0;
        }
        if (blockers.y > f32(SUN_PCSS_BLOCKER_TAPS) - 0.5) {
            return 0.0;
        }
        // Normalized depth delta -> world distance (`/ depth_scale` = texels) times tan(half angle).
        let receiver_to_blocker = max(uvz.z - blockers.x, 0.0) / depth_scale;
        radius = clamp(receiver_to_blocker * shadow_u.sun_dir_penumbra.w, min_kernel, max_kernel);
        taps = 12u;
    }

    let disk = basis * radius;
    var sum: f32 = 0.0;
    for (var i: u32 = 0u; i < taps; i = i + 1u) {
        let tap_off = disk * SHADOW_VOGEL_OFFSETS[i];
        sum = sum + shadow_tap_sun_cascade(uvz, slope, bias, layer, active_uv_scale, resolution_px, tap_off, viewmodel);
    }
    return sum / f32(taps);
}

fn shadow_sun_receiver_slope(world_normal: vec3<f32>, ndotl: f32) -> vec2<f32> {
    // +u = +right, +v = -up in Vulkan/wgpu.
    return clamp(
        vec2<f32>(
            dot(world_normal, shadow_u.sun_right_mode.xyz),
            -dot(world_normal, shadow_u.sun_up_local_count.xyz),
        ) / ndotl,
        vec2<f32>(-4.0),
        vec2<f32>(4.0),
    );
}

/// Evaluates up-to-4-cascade sun shadow visibility in `[0.0, 1.0]` (`1.0` = lit, `0.0` = shadowed).
/// Respects `ShadowQuality`:
/// - `Off`  (0): returns `1.0` immediately.
/// - `Fast` (1): 1-cascade 4-tap rotated PCF at the minimum kernel.
/// - `Full` (2): 2-4 cascades with contact-hardening PCSS, normal offset, slope bias and crossfade.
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

    let receiver_slope = shadow_sun_receiver_slope(world_normal, ndotl);
    // Normal-offset bias in cascade texels, strongest at grazing angles.
    let normal_offset = world_normal * shadow_u.sun_pcss.w * mix(1.0, 0.2, ndotl);

    let angle = shadow_ign_angle(frag_coord_xy);
    let rotation = vec2<f32>(cos(angle), sin(angle));
    let full_quality = mode >= 2u;

    let cascade_count = i32(shadow_u.sun_crossfade_counts.y + 0.5);
    let crossfade = shadow_u.sun_crossfade_counts.x;
    let view_depth = dot(vec4<f32>(world_pos, 1.0), shadow_u.sun_view_depth);

    var visibility: f32 = 0.0;
    var remaining: f32 = 1.0;
    for (var c: i32 = 0; c < cascade_count; c = c + 1) {
        let split = shadow_u.sun_cascade_splits[c];
        let is_last = c == cascade_count - 1;
        if (!is_last && view_depth >= split) {
            continue;
        }
        let params = shadow_u.sun_cascade_params[c];
        let uvz = (shadow_u.sun_cascade_matrices[c] * vec4<f32>(world_pos + normal_offset * params.x, 1.0)).xyz;
        var weight = shadow_coverage_fade(uvz);
        if (!is_last) {
            weight = weight * (1.0 - smoothstep(split - crossfade, split, view_depth));
        }
        if (weight > 0.0) {
            let cascade_vis = shadow_filter_sun_cascade(uvz, params, receiver_slope, rotation, c, full_quality, false);
            visibility = visibility + remaining * weight * cascade_vis;
            remaining = remaining * (1.0 - weight);
        }
        if (remaining <= 1e-3) {
            break;
        }
    }
    return visibility + remaining;
}

/// Samples the near world cascade at the viewmodel's world-space position.
/// Uses the geometric world normal.
fn sample_viewmodel_world_sun_shadow(
    world_pos: vec3<f32>,
    world_normal: vec3<f32>,
    frag_coord_xy: vec2<f32>,
) -> f32 {
    let mode = u32(shadow_u.sun_right_mode.w + 0.5);
    let ndotl = clamp(dot(world_normal, shadow_u.sun_dir_penumbra.xyz), 0.0, 1.0);
    if (mode == 0u) {
        return 1.0;
    }

    let params = shadow_u.sun_cascade_params[0];
    // Viewmodel geometry is absent from the world caster list, so it needs less normal offset.
    let offset = 0.5 * shadow_u.sun_pcss.w * params.x * mix(1.0, 0.2, ndotl);
    let uvz = (shadow_u.sun_cascade_matrices[0] * vec4<f32>(world_pos + world_normal * offset, 1.0)).xyz;
    let coverage = shadow_coverage_fade(uvz);
    if (coverage <= 0.0) {
        return 1.0;
    }
    let angle = shadow_ign_angle(frag_coord_xy);
    let rotation = vec2<f32>(cos(angle), sin(angle));
    let slope = shadow_sun_receiver_slope(world_normal, ndotl);
    let visibility = shadow_filter_sun_cascade(uvz, params, slope, rotation, 0, mode >= 2u, true);
    return mix(1.0, visibility, coverage);
}

// Local (spot/omni) shadow bias. The reference `playerLocalShadows.ts` applies `depthBias = 0.0015`
// in post-projective depth `z = s - k / w`; its world-space equivalent grows with `w^2 / k`
// (~0.02u at the near plane but ~15-40u at the far end), detaching contact shadows from feet and
// letting light leak through thin walls at range. The bias is therefore capped to a few
// light-space texels in linear depth, leaving the near-light result unchanged.
const LOCAL_SHADOW_NDC_BIAS: f32 = 0.0015;
const LOCAL_SHADOW_DEPTH_BIAS_TEXELS: f32 = 2.0;
const LOCAL_SHADOW_MIN_DEPTH_BIAS: f32 = 0.5;
const LOCAL_SHADOW_NORMAL_OFFSET_MIN: f32 = 1.5;
const LOCAL_SHADOW_NORMAL_OFFSET_TEXELS: f32 = 1.5;

/// World size of one local-atlas texel at light-view depth `w` (`tile_px` texels per tile).
/// Row 0 of `CLIP_TO_TEX * proj * view` is `0.5 * f * right + 0.5 * row3`, so `0.5 * f` is recovered
/// from the component orthogonal to the light forward row.
fn local_shadow_texel_world(m: mat4x4<f32>, w: f32, tile_px: f32) -> f32 {
    let row0 = vec3<f32>(m[0].x, m[1].x, m[2].x);
    let row3 = vec3<f32>(m[0].w, m[1].w, m[2].w);
    let half_f = max(length(row0 - 0.5 * row3), 1e-4);
    return w / (half_f * max(tile_px, 1.0));
}

/// Reference depth for a local shadow tap: the authored post-projective bias, capped so its
/// linear-depth equivalent never exceeds `max(texel_bias_world, LOCAL_SHADOW_MIN_DEPTH_BIAS)`.
/// `z_clip = s * w - k` for `perspective_rh` (wgpu `[0, 1]` depth), with `s = far / (far - near)`
/// recovered from rows 2/3 and `k = far * near / (far - near)`.
fn local_shadow_reference_depth(m: mat4x4<f32>, clip: vec4<f32>, texel_bias_world: f32) -> f32 {
    let row2 = vec3<f32>(m[0].z, m[1].z, m[2].z);
    let row3 = vec3<f32>(m[0].w, m[1].w, m[2].w);
    let s = dot(row2, row3) / max(dot(row3, row3), 1e-8);
    let k = s * clip.w - clip.z;
    let ndc = clip.z / clip.w;
    let max_bias_world = max(texel_bias_world, LOCAL_SHADOW_MIN_DEPTH_BIAS);
    let capped = s - k / max(clip.w - max_bias_world, 1e-3);
    return max(ndc - LOCAL_SHADOW_NDC_BIAS, capped);
}

/// Evaluates 4-tap PCF dynamic shadow visibility in `[0.0, 1.0]` for a specific local atlas slot `0..3`.
fn sample_local_shadow_slot(slot: u32, world_pos: vec3<f32>, world_normal: vec3<f32>) -> f32 {
    let m = shadow_u.local_matrices[slot];
    let tile = shadow_u.local_tiles[slot];
    let receiver_w = (m * vec4<f32>(world_pos, 1.0)).w;
    if (receiver_w <= 1e-5) {
        return 1.0;
    }
    // Perspective texel footprint grows linearly with light-view depth, so the normal offset
    // keeps the reference 1.5u floor near the light and scales to texel size further away.
    let texel_world = local_shadow_texel_world(m, receiver_w, tile.z * shadow_u.local_atlas_params.y);
    let biased_pos = world_pos + world_normal * max(LOCAL_SHADOW_NORMAL_OFFSET_MIN, LOCAL_SHADOW_NORMAL_OFFSET_TEXELS * texel_world);
    let clip = m * vec4<f32>(biased_pos, 1.0);
    if (clip.w <= 1e-5) {
        return 1.0;
    }
    let uvz = clip.xyz / clip.w;
    let edge = min(uvz, vec3<f32>(1.0) - uvz);
    if (min(edge.x, min(edge.y, edge.z)) <= 0.0) {
        return 1.0;
    }

    let inv_atlas: f32 = shadow_u.local_atlas_params.x;
    let half_texel = vec2<f32>(0.5 * inv_atlas);
    let tile_min = tile.xy + half_texel;
    let tile_max = tile.xy + tile.zw - half_texel;
    let base_uv = uvz.xy * tile.zw + tile.xy;
    let ref_depth = clamp(local_shadow_reference_depth(m, clip, LOCAL_SHADOW_DEPTH_BIAS_TEXELS * texel_world), 0.0, 1.0);

    var sum: f32 = 0.0;
    for (var i: u32 = 0u; i < 4u; i = i + 1u) {
        let tap_uv = clamp(base_uv + SHADOW_LOCAL_PCF_OFFSETS[i] * inv_atlas, tile_min, tile_max);
        sum = sum + textureSampleCompareLevel(shadow_local_depth, shadow_cmp_sampler, tap_uv, ref_depth);
    }
    let fade = smoothstep(0.0, 0.04, min(edge.x, edge.y)) * smoothstep(0.0, 0.02, edge.z);
    return mix(1.0, sum * 0.25, fade);
}

const OMNI_SHADOW_MAX_CASTERS: i32 = 2;

/// Dominant cube-face index (+X, -X, +Y, -Y, +Z, -Z) for a light-to-receiver vector (x wins ties).
fn omni_shadow_face_index(d: vec3<f32>) -> u32 {
    let a = abs(d);
    if (a.x >= a.y && a.x >= a.z) {
        return select(1u, 0u, d.x >= 0.0);
    }
    if (a.y >= a.z) {
        return select(3u, 2u, d.y >= 0.0);
    }
    return select(5u, 4u, d.z >= 0.0);
}

/// 4-tap PCF visibility for omni caster `omni` through its dominant 92-degree planar cube face.
fn sample_omni_shadow_caster(omni: u32, world_pos: vec3<f32>, world_normal: vec3<f32>) -> f32 {
    let light_pos = shadow_u.omni.pos[omni].xyz;
    let coarse_face = omni * 6u + omni_shadow_face_index(world_pos - light_pos);
    let coarse_m = shadow_u.omni.face_matrices[coarse_face];
    let receiver_w = (coarse_m * vec4<f32>(world_pos, 1.0)).w;
    if (receiver_w <= 1e-5) {
        return 1.0;
    }
    let tile_px = shadow_u.omni.face_tiles[coarse_face].z * shadow_u.local_atlas_params.y;
    let texel_world = local_shadow_texel_world(coarse_m, receiver_w, tile_px);
    let biased_pos = world_pos + world_normal * max(LOCAL_SHADOW_NORMAL_OFFSET_MIN, LOCAL_SHADOW_NORMAL_OFFSET_TEXELS * texel_world);
    // Pick the face from the normal-offset position that is actually projected.
    let face = omni * 6u + omni_shadow_face_index(biased_pos - light_pos);
    let m = shadow_u.omni.face_matrices[face];
    let tile = shadow_u.omni.face_tiles[face];
    let clip = m * vec4<f32>(biased_pos, 1.0);
    if (clip.w <= 1e-5) {
        return 1.0;
    }
    let uvz = clip.xyz / clip.w;
    if (uvz.z >= 1.0) {
        return 1.0;
    }
    // The 92-degree guard band keeps dominant-face projections ~9 texels inside the tile, so no xy
    // edge fade is applied (it would draw lit seams along every cube edge).
    let inv_atlas: f32 = shadow_u.local_atlas_params.x;
    let half_texel = vec2<f32>(0.5 * inv_atlas);
    let tile_min = tile.xy + half_texel;
    let tile_max = tile.xy + tile.zw - half_texel;
    let base_uv = clamp(uvz.xy, vec2<f32>(0.0), vec2<f32>(1.0)) * tile.zw + tile.xy;
    let ref_depth = clamp(local_shadow_reference_depth(m, clip, LOCAL_SHADOW_DEPTH_BIAS_TEXELS * texel_world), 0.0, 1.0);
    var sum: f32 = 0.0;
    for (var i: u32 = 0u; i < 4u; i = i + 1u) {
        let tap_uv = clamp(base_uv + SHADOW_LOCAL_PCF_OFFSETS[i] * inv_atlas, tile_min, tile_max);
        sum = sum + textureSampleCompareLevel(shadow_local_depth, shadow_cmp_sampler, tap_uv, ref_depth);
    }
    let fade = smoothstep(0.0, 0.02, 1.0 - uvz.z);
    return mix(1.0, sum * 0.25, fade);
}

fn omni_shadow_active_count() -> u32 {
    return u32(clamp(shadow_u.omni.slots.z, 0, OMNI_SHADOW_MAX_CASTERS));
}

/// Evaluates 4-tap PCF dynamic shadow visibility in `[0.0, 1.0]` for a baked local light index
/// (full-sphere 6-face omni casters first, then Spot / Barn / Rect directional atlas slots).
fn sample_local_shadow_atlas(light_index: i32, world_pos: vec3<f32>, world_normal: vec3<f32>) -> f32 {
    if (light_index < 0) {
        return 1.0;
    }
    let omni_count = omni_shadow_active_count();
    if (omni_count > 0u && shadow_u.omni.slots.x == light_index) {
        return sample_omni_shadow_caster(0u, world_pos, world_normal);
    }
    if (omni_count > 1u && shadow_u.omni.slots.y == light_index) {
        return sample_omni_shadow_caster(1u, world_pos, world_normal);
    }
    let count = min(u32(shadow_u.sun_up_local_count.w + 0.5), 4u);
    if (count == 0u) {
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

/// Evaluates minimum dynamic caster visibility across all active local shadow atlas slots and omni
/// casters so indoor lightmapped floors receive grounded dynamic shadows from players under lamps.
fn sample_local_shadow_indirect_occlusion(world_pos: vec3<f32>, world_normal: vec3<f32>) -> f32 {
    let count = min(u32(shadow_u.sun_up_local_count.w + 0.5), 4u);
    var vis: f32 = 1.0;
    for (var i: u32 = 0u; i < count; i = i + 1u) {
        vis = min(vis, sample_local_shadow_slot(i, world_pos, world_normal));
    }
    let omni_count = omni_shadow_active_count();
    for (var o: u32 = 0u; o < omni_count; o = o + 1u) {
        vis = min(vis, sample_omni_shadow_caster(o, world_pos, world_normal));
    }
    return vis;
}

struct DynamicPointLightOutput {
    diffuse: vec3<f32>,
    specular: vec3<f32>,
};

struct DynamicPointLightSample {
    direction: vec3<f32>,
    ndotl: f32,
    radiance: vec3<f32>,
};

fn sample_dynamic_point_light(i: u32, world_pos: vec3<f32>, world_normal: vec3<f32>) -> DynamicPointLightSample {
    let pr = shadow_u.point_pos_radius[i];
    let to_light = pr.xyz - world_pos;
    let d2 = dot(to_light, to_light);
    let r2 = pr.w * pr.w;
    if (d2 >= r2 || r2 <= 1e-6) {
        return DynamicPointLightSample(vec3<f32>(0.0), 0.0, vec3<f32>(0.0));
    }
    let ndotl = max(0.0, dot(world_normal, to_light) * inverseSqrt(max(d2, 0.01)));
    let ci = shadow_u.point_color_intensity[i];
    let radial = max(0.0, 1.0 - d2 / max(r2, 1e-6));
    let radiance = ci.rgb * (ci.w * radial * radial / (1.0 + d2 * 0.002));
    let direction = to_light * inverseSqrt(max(d2, 1e-8));
    return DynamicPointLightSample(direction, ndotl, radiance);
}

/// Evaluates up to four transient combat lights. Apply diffuse albedo to the diffuse lane.
fn evaluate_dynamic_point_lights_pbr(
    world_pos: vec3<f32>,
    world_normal: vec3<f32>,
    view_dir: vec3<f32>,
    roughness: f32,
    f0: vec3<f32>,
    spec_weight: f32,
    cloth: f32,
    cloth_roughness: f32,
    spec_normal: vec3<f32>, // wet n2 for N.H (`w9c2b_env_wet_vrf.vfx:1621`); actors / dry world pass the shading normal
) -> DynamicPointLightOutput {
    let count = min(u32(shadow_u.sun_crossfade_counts.z + 0.5), 4u);
    let ndotv = dot(world_normal, view_dir);
    let alpha_r = max(roughness * roughness, 1e-4);
    let smith = (roughness + 1.0) * (roughness + 1.0) * 0.125;
    var light = DynamicPointLightOutput(vec3<f32>(0.0), vec3<f32>(0.0));
    for (var i: u32 = 0u; i < count; i = i + 1u) {
        let point = sample_dynamic_point_light(i, world_pos, world_normal);
        let ndotl = point.ndotl;
        if (ndotl <= 0.0) {
            continue;
        }
        let irradiance = point.radiance * ndotl;
        light.diffuse = light.diffuse + irradiance;

        if (spec_weight > 0.0 && ndotv > 0.0) {
            let h = point.direction + view_dir;
            let half_vec = h * inverseSqrt(max(dot(h, h), 1e-8));
            let ndoth = clamp(dot(spec_normal, half_vec), 0.0, 1.0);
            let vdoth = clamp(dot(view_dir, half_vec), 0.0, 1.0);
            // Match the map direct-sun GGX normalization and peak clamp.
            let proj = ndoth * alpha_r;
            let denom = (1.0 - ndoth * ndoth) + proj * proj;
            let dist_g = min(alpha_r / max(denom, 1e-6), 453.5);
            let visibility = 0.25 / max(mix(ndotl, 1.0, smith) * mix(max(ndotv, 0.001), 1.0, smith), 1e-4);
            let fresnel = mix(f0, vec3<f32>(1.0), pow(1.0 - vdoth, 5.0));
            // csgo_character local-light loop g_bClothShading lobe (w9c1_csgo_character_sss_vrf.vfx:1278-1289):
            // a = max(dot(rough.xy, 0.5)^2, 9.9999997e-6); v = saturate(NoV + 0.001);
            // _9400 = mix(ggx, ((2 + 1/a) * pow(1 - NoH^2, 0.5/a) / ((NoL + v) - NoL*v)) * 0.124999918 * NoL, cloth).
            // csgo_weapon has no g_bClothShading, so weapon/world callers pass cloth = 0.
            var lobe = dist_g * dist_g * visibility;
            if (cloth > 0.0) {
                let a = max(cloth_roughness * cloth_roughness, 9.9999997e-6);
                let v = clamp(ndotv + 0.001, 0.0, 1.0);
                let sheen = (2.0 + 1.0 / a) * pow(1.0 - ndoth * ndoth, 0.5 / a);
                lobe = mix(lobe, sheen / ((ndotl + v) - ndotl * v) * 0.124999918 * ndotl, cloth);
            }
            light.specular = light.specular + irradiance * fresnel * (lobe * spec_weight);
        }
    }
    return light;
}

/// Authoritative sun visibility through active volumetric smoke clouds, returning `[0.05, 1.0]`.
///
/// Uses the exact 1:1 `968dc392:smokeSunShadows.ts` 48×48×2ch voxel-projected atlas when voxel
/// smoke casters are active (preserving HE blast cavities and bullet tunnels), and falls back
/// cleanly to 16-sphere analytic chord occlusion when only sphere casters are provided.
fn evaluate_smoke_sun_occlusion(world_pos: vec3<f32>) -> f32 {
    let voxel_count = min(u32(shadow_u.smoke_shadow_u.w + 0.5), 16u);
    if (voxel_count > 0u) {
        let source = vec3<f32>(world_pos.x, -world_pos.z, world_pos.y);
        let projected = vec2<f32>(
            dot(source, shadow_u.smoke_shadow_u.xyz),
            dot(source, shadow_u.smoke_shadow_v.xyz),
        );
        let depth = dot(source, shadow_u.smoke_shadow_sun.xyz);
        var coverage: f32 = 0.0;
        for (var i: u32 = 0u; i < voxel_count; i = i + 1u) {
            let rect = shadow_u.smoke_shadow_rects[i];
            let uv = (projected - rect.xy) * rect.zw;
            if (uv.x <= 0.0 || uv.y <= 0.0 || uv.x >= 1.0 || uv.y >= 1.0) {
                continue;
            }
            let interval = shadow_u.smoke_shadow_depths[i];
            let receiver = (depth - interval.x) * interval.y;
            if (receiver >= 1.0) {
                continue;
            }
            let layer = i32(interval.w + 0.5);
            let column = textureSampleLevel(shadow_smoke_atlas, shadow_smoke_sampler, uv, layer, 0.0).rg;
            // Expected coverage of the depth pass's uniform stochastic discard at full fade weight.
            if (column.x <= 0.425) {
                continue;
            }
            let blocked = min(1.0, column.x * 20.0 - 8.5);
            let ahead = clamp(
                (column.y - receiver * column.x) / max(interval.y * 8.0 * column.x, 1e-6),
                0.0,
                1.0,
            );
            coverage = coverage + blocked * interval.z * ahead;
        }
        return 1.0 - min(0.95, coverage);
    }

    let count = min(u32(shadow_u.sun_crossfade_counts.w + 0.5), 16u);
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
        let packed = shadow_u.smoke_opacities[i >> 2u];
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
