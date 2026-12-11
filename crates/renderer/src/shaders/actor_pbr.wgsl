// Full Source 2 Character & Weapon PBR Shader (wgpu / Vulkan + DX12).
// Supports:
// - 4-bone GPU skinning with smooth normals, explicit tangents, and UV2 sticker coordinates
// - 6-direction Source 2 RGB9_E5/RGBA16F light probe volumes + R8 sun visibility + coarse fallback grid
// - Packed roughness/metalness/AO/cloth maps, normal-blue roughness, albedo-alpha metalness,
//   metalness range & weapon transition bias
// - Cloth sheen + Charlie-like direct/environment cloth lobe
// - Subsurface skin scattering (per-channel ambient normal softness + curvature warp LUT)
// - Anisotropic GGX & spherical brushed-metal anisotropy
// - Raytraced character eyeballs (left/right sphere intersection, iris/pupil, hue/saturation, cornea)
// - UV2 holo & glitter sticker finish layers (spectrum shift + dual-layer flake glint)
// - StatTrak 6-digit LED counter, ironsight opacity modulation, character distance contrast,
//   and 12-tap Vogel PCF viewmodel self-shadowing.

struct ActorPbrFrameUniforms {
    view_proj: mat4x4<f32>,
    viewmodel_sun_matrix: mat4x4<f32>,
    viewmodel_to_world: mat4x4<f32>,
    // xyz: world eye pos, w: is_viewmodel (0.0 or 1.0)
    eye_pos: vec4<f32>,
    // xyz: sun dir (world Y-up), w: has_viewmodel_sun_shadow (0.0 or 1.0)
    sun_dir: vec4<f32>,
    // rgb: linear sun color, w: viewmodel_sun_bias
    sun_color: vec4<f32>,
    // rgb: fallback sky color, w: has_sky_cube (0.0 or 1.0)
    sky_color: vec4<f32>,
    // rgb: fallback ground color, w: unused
    ground_color: vec3<f32>,
    // Negative texture LOD bias for temporal upscaling (0.0 when native).
    mip_bias: f32,
    // rgb: sky backdrop intensity, w: backdrop_yaw_rad
    backdrop_intensity: vec4<f32>,
    // xyz: viewmodel world anchor (for coarse grid fallback), w: ironsight [0, 1]
    viewmodel_anchor: vec4<f32>,
    // xyz: cutaway clip plane normal, w: plane offset d
    clip_plane: vec4<f32>,
};

struct ProbeBoxGpu {
    axis_row0: vec4<f32>,
    axis_row1: vec4<f32>,
    axis_row2: vec4<f32>,
    extents: vec4<f32>,
    atlas_offset: vec4<f32>,
    dimensions: vec4<f32>,
};

struct ActorProbeUniforms {
    face_size_and_count: vec4<f32>,
    grid_origin_has_grid: vec4<f32>,
    grid_inv_size: vec4<f32>,
    grid_half_texel: vec4<f32>,
};

struct ActorPbrMaterialUniforms {
    // x: feature flags bitmask, y: ao_channel, z: sticker_count (0..=8), w: stattrak_count
    flags: vec4<u32>,
    // x: alpha_cutoff, y: scalar metalness, z: reflectance, w: metalness_transition_bias
    surface_params: vec4<f32>,
    // x: metalness_min, y: metalness_max, z: ironsight_mode (0=const,1=pow,2=scale), w: ironsight_param
    metal_and_opacity: vec4<f32>,
    // rgb: linear tint, a: base opacity
    linear_tint: vec4<f32>,
    // rgb: sheen tint, a: sheen scale
    cloth_sheen: vec4<f32>,
    // xyz: skin normal softness RGB, w: skin curvature scale
    skin_params: vec4<f32>,
    // xyz: spherical aniso pole, w: angle
    spherical_aniso: vec4<f32>,
    // rgb: avg albedo, a: exposure
    distance_contrast: vec4<f32>,
    // x: radius, y: iris_size, z: pupil_size, w: hue_shift
    eye_shape: vec4<f32>,
    // x: saturation, y: walleye_l_deg, z: walleye_r_deg, w: unused
    eye_extra: vec4<f32>,
    // xyz: left eye bind pos (model local), w: unused
    eye_left_bind: vec4<f32>,
    // xyz: right eye bind pos (model local), w: unused
    eye_right_bind: vec4<f32>,
    eye_left_world: mat4x4<f32>,
    eye_right_world: mat4x4<f32>,
    eye_target_world: vec4<f32>,
    // xy: sticker projection size
    sticker_proj_size: vec4<f32>,
    // x: pearlescent scale (csgo_weapon), y/z: hair primary/secondary tangent shift, w: hair gloss exponent
    material_extras: vec4<f32>,
    // Up to 8 sticker finish layers:
    sticker_levels: array<vec4<f32>, 8>,
    sticker_meta: array<vec4<f32>, 8>,
    sticker_extra: array<vec4<f32>, 8>,
    // F_SELF_ILLUM: rgb = linear g_vSelfIllumTint, w = g_flSelfIllumBrightness (stops)
    self_illum_tint: vec4<f32>,
    // F_SELF_ILLUM: x = g_flSelfIllumAlbedoFactor, y = g_flSelfIllumScale, zw = g_vSelfIllumScrollSpeed
    self_illum_params: vec4<f32>,
    // F_DETAIL_TEXTURE UV affine: detail_u = [a, b, c, 0], detail_v = [d, e, f, g_fDetailBlendFactor]
    detail_u: vec4<f32>,
    detail_v: vec4<f32>,
};

@group(0) @binding(0) var<uniform> frame: ActorPbrFrameUniforms;
@group(0) @binding(1) var sky_cube: texture_cube<f32>;
@group(0) @binding(2) var viewmodel_shadow_tex: texture_depth_2d;
@group(0) @binding(3) var samp_repeat: sampler;
@group(0) @binding(4) var samp_clamp: sampler;
@group(0) @binding(5) var samp_shadow: sampler_comparison;
@group(0) @binding(6) var<storage, read> skin_bones: array<mat4x4<f32>>;

// Group 1 = shared map lighting layout (`create_map_lighting_bgl`, also map_full group 2).
// Bindings 1-5 (map local IBL / BRDF LUT) are not referenced; actor IBL stays in group 2.
struct GpuLocalLight {
    pos_range: vec4<f32>,        // xyz = world pos (Y-up), w = range
    color_shadow: vec4<f32>,     // rgb = linear intensity, w = baked_shadow_channel (-1 if none)
    dir_kind: vec4<f32>,         // xyz = world dir (Y-up), w = kind (0=Barn,1=Omni,2=Rect,3=Spot)
    right_half_w: vec4<f32>,     // xyz = world right, w = half_width
    up_half_h: vec4<f32>,        // xyz = world up, w = half_height
    proj_seg: vec4<f32>,         // x = near, y = shear_x, z = shear_y, w = segment_half_len
    soft_skirts: vec4<f32>,      // x = 1-soft_x, y = 1-soft_y, z = far_skirt, w = near_skirt
    cone_rough: vec4<f32>,       // x = angle_bias, y = angle_scale, z = roundness, w = min_roughness
    illum_p0: vec4<f32>,         // illumination clip box plane 0 (world Y-up)
    illum_p1: vec4<f32>,         // illumination clip box plane 1
    illum_p2: vec4<f32>,         // illumination clip box plane 2
    falloff_gates: vec4<f32>,    // xyz = falloff, w = packed gates (bit0=diff, bit1=spec, bits2..=cookie_layer)
    weight_pad: vec4<f32>,       // x = active blend weight, y = has_illum_box (0/1), z = 0, w = 0
};

struct LightingUniforms {
    // IBL grid metadata (Source space)
    ibl_origin_cell: vec4<f32>,  // xyz = origin, w = cell_size
    ibl_grid_meta: vec4<f32>,    // xyz = dims, w = columns
    ibl_flags: vec4<f32>,        // x = has_local_ibl, y = max_mip, z = has_brdf_lut, w = local_light_count

    // Gradient fog: x = -start/(end-start), y = 1/(end-start), z = max_opacity, w = exponent
    grad_fog: vec4<f32>,
    // Gradient fog height: x = -h_start/(h_end-h_start), y = 1/(h_end-h_start), z = h_exp, w = world_scale
    grad_fog_height: vec4<f32>,
    // Gradient fog color (linear rgb) + world_origin_y
    grad_fog_color: vec4<f32>,

    // Cubemap fog: x = -start/(end-start), y = 1/(end-start), z = exponent, w = max_opacity
    cube_fog: vec4<f32>,
    // Cubemap fog height: x, y, z = height band, w = lod_bias
    cube_fog_height: vec4<f32>,
    // Cubemap fog intensity (rgb) + max_lod (w)
    cube_fog_intensity: vec4<f32>,
    // World-to-fog-cube 3x3 rows (padded to vec4)
    fog_cube_r0: vec4<f32>,
    fog_cube_r1: vec4<f32>,
    fog_cube_r2: vec4<f32>,

    // Wet weather: x = coverage, y = drying, z = rain, w = ripples
    wet_weather: vec4<f32>,
    // x = wind_dir_rad, y = has_fog_cube, z = 0, w = 0
    wet_extra: vec4<f32>,
    // Main-camera view-projection locating the fragment's local-light froxel cluster.
    cluster_view_proj: mat4x4<f32>,
    // x = cluster near w, y = log-depth slice scale
    cluster_params: vec4<f32>,
};

@group(1) @binding(0) var<uniform> lighting: LightingUniforms;
@group(1) @binding(6) var<storage, read> local_lights: array<GpuLocalLight>;
// 16x9x16 froxel grid; each cell packs up to 16 active-light slots as bytes (0xFF = end).
@group(1) @binding(15) var<uniform> light_clusters: array<vec4<u32>, 2304>;

const MAX_ACTIVE_LOCAL_LIGHTS: u32 = 128u;
const LIGHT_CLUSTER_X: u32 = 16u;
const LIGHT_CLUSTER_Y: u32 = 9u;
const LIGHT_CLUSTER_Z: u32 = 16u;
const LIGHT_CLUSTER_MAX: u32 = 16u;

// Cluster cell of `world_pos` in the main camera's grid, or -1 when outside it (evaluate all).
// Slice 0 spans (0, near]: view-model / near-camera fragments stay on the clustered path.
fn local_light_cluster(world_pos: vec3<f32>) -> i32 {
    let clip = lighting.cluster_view_proj * vec4<f32>(world_pos, 1.0);
    if (clip.w <= 1e-4) { return -1; }
    let ndc = clip.xy / clip.w;
    if (abs(ndc.x) > 1.0 || abs(ndc.y) > 1.0) { return -1; }
    let tx = min(u32((ndc.x * 0.5 + 0.5) * f32(LIGHT_CLUSTER_X)), LIGHT_CLUSTER_X - 1u);
    let ty = min(u32((ndc.y * 0.5 + 0.5) * f32(LIGHT_CLUSTER_Y)), LIGHT_CLUSTER_Y - 1u);
    let tz = min(
        u32(max(log(clip.w / lighting.cluster_params.x) * lighting.cluster_params.y, 0.0)),
        LIGHT_CLUSTER_Z - 1u,
    );
    return i32((tz * LIGHT_CLUSTER_Y + ty) * LIGHT_CLUSTER_X + tx);
}

// k-th light slot of `cluster` (identity when the fragment falls outside the grid).
fn local_light_slot(cluster: i32, k: u32) -> u32 {
    if (cluster < 0) { return k; }
    let cell = light_clusters[u32(cluster)];
    return (cell[k >> 2u] >> ((k & 3u) * 8u)) & 0xFFu;
}
@group(1) @binding(7) var light_cookies: texture_2d_array<f32>;
@group(1) @binding(8) var fog_cube: texture_cube<f32>;
@group(1) @binding(9) var<uniform> probe_params: ActorProbeUniforms;
@group(1) @binding(10) var<storage, read> probe_boxes: array<ProbeBoxGpu>;
@group(1) @binding(11) var probe_cube: texture_3d<f32>;
@group(1) @binding(12) var probe_sun: texture_3d<f32>;
@group(1) @binding(13) var probe_grid: texture_3d<f32>;
@group(1) @binding(14) var probe_sampler: sampler;

struct ActorIblUniforms {
    // xyz = lookup grid origin (Source coords), w = cell size
    ibl_origin_cell: vec4<f32>,
    // xyz = lookup grid dimensions, w = atlas columns
    ibl_grid_meta: vec4<f32>,
    // x = has_local_ibl (0/1), y = atlas max_mip, z = has_brdf_lut (0/1), w = sky_max_lod
    ibl_flags: vec4<f32>,
};

struct ActorReflectionProbe {
    row0: vec4<f32>,
    row1: vec4<f32>,
    row2: vec4<f32>,
    mins_slice: vec4<f32>,
    maxs_fade0: vec4<f32>,
    proj_mins_fade1: vec4<f32>,
    proj_maxs_fade2: vec4<f32>,
    normalization: vec4<f32>,
};

@group(2) @binding(0) var<uniform> mat: ActorPbrMaterialUniforms;
@group(2) @binding(1) var tex_albedo: texture_2d<f32>;
@group(2) @binding(2) var tex_normal: texture_2d<f32>;
@group(2) @binding(3) var tex_ao: texture_2d<f32>;
@group(2) @binding(4) var tex_rm: texture_2d<f32>;
@group(2) @binding(5) var tex_aniso: texture_2d<f32>;
@group(2) @binding(6) var tex_skin_mask: texture_2d<f32>;
@group(2) @binding(7) var tex_skin_falloff: texture_2d<f32>;
@group(2) @binding(8) var tex_eye_albedo: texture_2d<f32>;
@group(2) @binding(9) var tex_eye_mask: texture_2d<f32>;
@group(2) @binding(10) var tex_sticker_data: texture_2d_array<f32>;
@group(2) @binding(11) var tex_sticker_color: texture_2d_array<f32>;
@group(2) @binding(12) var<uniform> ibl_params: ActorIblUniforms;
@group(2) @binding(13) var tex_brdf_lut: texture_2d<f32>;
@group(2) @binding(14) var tex_ibl_atlas: texture_2d<f32>;
@group(2) @binding(15) var tex_ibl_grid: texture_3d<u32>;
@group(2) @binding(16) var<storage, read> ibl_probe_indices: array<u32>;
@group(2) @binding(17) var<storage, read> ibl_probes: array<ActorReflectionProbe>;
@group(2) @binding(18) var tex_self_illum: texture_2d<f32>;
@group(2) @binding(19) var tex_detail: texture_2d<f32>;

// Feature flag bit constants.
const FLAG_HAS_NORMAL: u32 = 1u;
const FLAG_NORMAL_ROUGHNESS_BLUE: u32 = 2u;
const FLAG_HAS_AO: u32 = 4u;
const FLAG_HAS_RM: u32 = 8u;
const FLAG_PACKED_SURFACE: u32 = 16u;
const FLAG_METAL_FROM_ALPHA: u32 = 32u;
const FLAG_HAS_CLOTH_SHEEN: u32 = 64u;
const FLAG_HAS_SKIN_SSS: u32 = 128u;
const FLAG_HAS_ANISO: u32 = 256u;
const FLAG_HAS_SPHERICAL_ANISO: u32 = 512u;
const FLAG_HAS_EYEBALLS: u32 = 1024u;
const FLAG_HAS_DISTANCE_CONTRAST: u32 = 2048u;
const FLAG_IS_CUTOUT: u32 = 4096u;
const FLAG_IS_BLEND: u32 = 8192u;
const FLAG_IS_ADDITIVE: u32 = 16384u;
const FLAG_IS_UNLIT: u32 = 32768u;
const FLAG_IS_WEAPON: u32 = 65536u;
const FLAG_HAS_STICKERS: u32 = 131072u;
const FLAG_IS_STATTRAK: u32 = 262144u;
const FLAG_EYE_POINT_AT_TARGET: u32 = 524288u;
const FLAG_IS_HAIR: u32 = 1048576u;
const FLAG_HAS_SELF_ILLUM: u32 = 2097152u;
const FLAG_HAS_DETAIL: u32 = 4194304u;
// World Mod2X detail gain (`map_full.wgsl` detail branch, `968dc392 mapSurfaceResponse.ts`):
// the encoded detail sample gain copied verbatim from the world Mod2X branch.
const DETAIL_MOD2X_SCALE: f32 = 1.9922;

const LUMA_REC709: vec3<f32> = vec3<f32>(0.2125, 0.7154, 0.0721);
const LUMA_PLAYER_REC709: vec3<f32> = vec3<f32>(0.2126, 0.7152, 0.0722);
const BRDF_LUT_SCALE: f32 = 0.984375;
const BRDF_LUT_BIAS: f32 = 0.0078125;
const BRDF_MULTI_SCATTER_FACTOR: f32 = 0.0476190485;
const IBL_MAX_LOCAL_PROBES: u32 = 16u;
const IBL_MAX_SAMPLES: u32 = 2u;
const IBL_REMAINING_CUTOFF: f32 = 0.01;
const IBL_PARALLAX_MAX_ROUGHNESS: f32 = 0.8;
const IBL_PARALLAX_BLEND_START: f32 = 0.65;
const IBL_ATLAS_LOD_SCALE: f32 = 3.0;

struct VertexInput {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) smooth_normal: vec3<f32>,
    @location(3) tangent: vec4<f32>,
    @location(4) uv: vec2<f32>,
    @location(5) uv2: vec2<f32>,
    @location(6) joints: vec4<u32>,
    @location(7) weights: vec4<f32>,
};

struct VertexOutput {
    @builtin(position) @invariant clip_pos: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) world_normal: vec3<f32>,
    @location(2) world_tangent: vec4<f32>,
    @location(3) uv: vec2<f32>,
    @location(4) uv2: vec2<f32>,
    @location(5) local_pos: vec3<f32>,
    @location(6) spherical_tangent: vec3<f32>,
    @location(7) vm_sun_clip: vec4<f32>,
};

fn decode_hemi_oct_normal(rg: vec2<f32>) -> vec3<f32> {
    let xy = vec2<f32>(rg.x + rg.y - 256.0 / 255.0, rg.y - rg.x);
    let z = 1.0 - abs(xy.x) - abs(xy.y);
    return normalize(vec3<f32>(xy, max(z, 0.001)));
}

fn to_sky_cube_dir(world_dir: vec3<f32>, yaw: f32) -> vec3<f32> {
    let src = vec3<f32>(world_dir.x, -world_dir.z, world_dir.y);
    let c = cos(yaw);
    let s = sin(yaw);
    return normalize(vec3<f32>(c * src.x + s * src.y, -s * src.x + c * src.y, src.z));
}

fn world_to_source(v: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(v.x, -v.z, v.y);
}

fn actor_octahedron_uv(dir: vec3<f32>) -> vec2<f32> {
    let p = dir / max(dot(abs(dir), vec3<f32>(1.0)), 1e-5);
    let signs = vec2<f32>(select(-1.0, 1.0, p.x >= 0.0), select(-1.0, 1.0, p.y >= 0.0));
    let folded = (vec2<f32>(1.0) - abs(vec2<f32>(p.y, p.x))) * signs;
    let oct = select(p.xy, folded, p.z < 0.0);
    return oct * 0.375 + vec2<f32>(0.5);
}

fn specular_direction(n: vec3<f32>, view: vec3<f32>, roughness: f32) -> vec3<f32> {
    let alpha = roughness * roughness;
    let smoothness = 1.0 - alpha;
    return normalize(mix(n, reflect(-view, n), smoothness * (sqrt(max(smoothness, 0.0)) + alpha)));
}

fn sample_actor_sky_env(world_dir: vec3<f32>, lod: f32) -> vec3<f32> {
    if (frame.sky_color.w > 0.5) {
        let sky_max_lod = select(5.0, ibl_params.ibl_flags.w, ibl_params.ibl_flags.w > 0.0);
        let cd = to_sky_cube_dir(world_dir, frame.backdrop_intensity.w);
        return max(
            textureSampleLevel(sky_cube, samp_clamp, cd, clamp(lod, 0.0, sky_max_lod)).rgb * frame.backdrop_intensity.rgb,
            vec3<f32>(0.0),
        );
    }
    return vec3<f32>(0.0);
}

fn sample_actor_local_ibl(world_pos: vec3<f32>, world_refl: vec3<f32>, raw_roughness: f32) -> vec3<f32> {
    let roughness = clamp(raw_roughness, 0.0, 1.0);
    var result = vec3<f32>(0.0);
    var remaining: f32 = 1.0;

    if (ibl_params.ibl_flags.x > 0.5) {
        let p = world_to_source(world_pos);
        let dir = world_to_source(world_refl);
        let cell_f = floor((p - ibl_params.ibl_origin_cell.xyz) / max(ibl_params.ibl_origin_cell.w, 1e-5));
        let dims = ibl_params.ibl_grid_meta.xyz;

        if (all(cell_f >= vec3<f32>(0.0)) && all(cell_f < dims)) {
            let cell = vec3<i32>(cell_f);
            let entry = textureLoad(tex_ibl_grid, cell, 0);
            let offset = entry.x;
            let count = min(entry.y, IBL_MAX_LOCAL_PROBES);
            let cols = max(ibl_params.ibl_grid_meta.w, 1.0);
            let max_mip = min(ibl_params.ibl_flags.y, IBL_ATLAS_LOD_SCALE);
            let mip_level = roughness * max_mip;

            var samples: u32 = 0u;
            for (var i: u32 = 0u; i < count; i = i + 1u) {
                let probe_idx = ibl_probe_indices[offset + i];
                let pr = ibl_probes[probe_idx];
                let axis_aligned = pr.mins_slice.w < 0.0;

                var q = p;
                var row_x = vec3<f32>(1.0, 0.0, 0.0);
                var row_y = vec3<f32>(0.0, 1.0, 0.0);
                var row_z = vec3<f32>(0.0, 0.0, 1.0);
                if (!axis_aligned) {
                    row_x = pr.row0.xyz;
                    row_y = pr.row1.xyz;
                    row_z = pr.row2.xyz;
                    q = vec3<f32>(
                        dot(pr.row0.xyz, p) + pr.row0.w,
                        dot(pr.row1.xyz, p) + pr.row1.w,
                        dot(pr.row2.xyz, p) + pr.row2.w,
                    );
                }

                let inside = min(q - pr.mins_slice.xyz, pr.maxs_fade0.xyz - q);
                if (min(inside.x, min(inside.y, inside.z)) < 0.0) {
                    continue;
                }

                let capture = select(vec3<f32>(0.0), pr.row0.xyz, axis_aligned);
                let inv_fade = select(
                    vec3<f32>(pr.maxs_fade0.w, pr.proj_mins_fade1.w, pr.proj_maxs_fade2.w),
                    pr.row1.xyz,
                    axis_aligned,
                );
                let edge = clamp(inside * inv_fade, vec3<f32>(0.0), vec3<f32>(1.0));
                let weight = min(edge.x, min(edge.y, edge.z));
                if (weight <= 0.0) {
                    continue;
                }

                var corrected = dir;
                if (roughness < IBL_PARALLAX_MAX_ROUGHNESS) {
                    let ray = select(vec3<f32>(dot(row_x, dir), dot(row_y, dir), dot(row_z, dir)), dir, axis_aligned);
                    let r_sign = vec3<f32>(
                        select(-1.0, 1.0, ray.x >= 0.0),
                        select(-1.0, 1.0, ray.y >= 0.0),
                        select(-1.0, 1.0, ray.z >= 0.0),
                    );
                    let inv = r_sign / max(abs(ray), vec3<f32>(1e-5));
                    let a = (pr.proj_mins_fade1.xyz - q) * inv;
                    let b = (pr.proj_maxs_fade2.xyz - q) * inv;
                    let enter = min(a, b);
                    let exit = max(a, b);
                    let dist = min(exit.x, min(exit.y, exit.z));
                    if (dist >= max(0.0, max(enter.x, max(enter.y, enter.z)))) {
                        let hit = q + ray * dist - capture;
                        if (dot(hit, hit) > 1e-5) {
                            let hit_dir = select(
                                row_x * hit.x + row_y * hit.y + row_z * hit.z,
                                hit,
                                axis_aligned,
                            );
                            let blend_t = smoothstep(IBL_PARALLAX_BLEND_START, IBL_PARALLAX_MAX_ROUGHNESS, roughness);
                            corrected = select(
                                hit_dir,
                                mix(normalize(hit_dir), dir, blend_t),
                                roughness > IBL_PARALLAX_BLEND_START,
                            );
                        }
                    }
                }

                let slice = select(pr.mins_slice.w, -pr.mins_slice.w - 1.0, axis_aligned);
                let tile = vec2<f32>(slice % cols, floor(slice / cols));
                let atlas_uv = (tile + actor_octahedron_uv(corrected)) / cols;
                let tile_col = textureSampleLevel(tex_ibl_atlas, samp_clamp, atlas_uv, mip_level).rgb;

                result = result + tile_col * (remaining * weight);
                remaining = remaining * (1.0 - weight);
                samples = samples + 1u;
                if (samples >= IBL_MAX_SAMPLES || remaining < IBL_REMAINING_CUTOFF) {
                    break;
                }
            }
        }
    }

    if (remaining > 0.0) {
        let sky_max_lod = select(5.0, ibl_params.ibl_flags.w, ibl_params.ibl_flags.w > 0.0);
        result = result + sample_actor_sky_env(world_refl, roughness * sky_max_lod) * remaining;
    }

    return result;
}

fn select_channel(s: vec4<f32>, ch: u32) -> f32 {
    if (ch == 3u) { return s.a; }
    if (ch == 2u) { return s.b; }
    if (ch == 1u) { return s.g; }
    return s.r;
}

// Most probe volumes one lookup blends (`ACTOR_PROBE_MAX_BLEND` in `actor_probes_gpu/eval.rs`).
const ACTOR_PROBE_MAX_BLEND: u32 = 4u;

// One probe box's 6-direction irradiance (`.rgb`) and sun visibility (`.a`) at box-local `box_uv`.
fn sample_actor_probe_box(b: ProbeBoxGpu, box_uv: vec3<f32>, world_normal: vec3<f32>) -> vec4<f32> {
    let size = b.dimensions.xyz;
    let texel = b.atlas_offset.xyz + clamp(box_uv * size, vec3<f32>(0.5), max(size - vec3<f32>(0.5), vec3<f32>(0.5)));
    let n = normalize(vec3<f32>(world_normal.x, -world_normal.z, world_normal.y));
    let face_size = max(probe_params.face_size_and_count.xyz, vec3<f32>(1.0));
    let neg_x = select(0.0, face_size.y, n.x < 0.0);
    let neg_y = select(0.0, face_size.y, n.y < 0.0);
    let neg_z = select(0.0, face_size.y, n.z < 0.0);
    let inv_cube = vec3<f32>(1.0) / (face_size * vec3<f32>(3.0, 2.0, 1.0));
    let cx = textureSampleLevel(probe_cube, probe_sampler, (texel + vec3<f32>(0.0, neg_x, 0.0)) * inv_cube, 0.0).rgb;
    let cy = textureSampleLevel(probe_cube, probe_sampler, (texel + vec3<f32>(face_size.x, neg_y, 0.0)) * inv_cube, 0.0).rgb;
    let cz = textureSampleLevel(probe_cube, probe_sampler, (texel + vec3<f32>(face_size.x * 2.0, neg_z, 0.0)) * inv_cube, 0.0).rgb;
    let sun = textureSampleLevel(probe_sun, probe_sampler, texel / face_size, 0.0).r;
    let irradiance = cx * (n.x * n.x) + cy * (n.y * n.y) + cz * (n.z * n.z);
    return vec4<f32>(max(irradiance, vec3<f32>(0.0)), sun);
}

// `edge_fade_dists` weight at box-local `q` (Source units packed in `extents.w`, `atlas_offset.w`,
// `dimensions.w`): per axis the distance to the nearest face over the fade distance, clamped to 1
// (1 when the fade is 0), multiplied across axes, as Volume::fade in map_render probes.
fn actor_probe_box_fade(b: ProbeBoxGpu, q: vec3<f32>) -> f32 {
    let fade = vec3<f32>(b.extents.w, b.atlas_offset.w, b.dimensions.w);
    let inside = max(min(q, vec3<f32>(1.0) - q), vec3<f32>(0.0)) * b.extents.xyz;
    let w = select(min(inside / max(fade, vec3<f32>(1e-6)), vec3<f32>(1.0)), vec3<f32>(1.0), fade <= vec3<f32>(0.0));
    return w.x * w.y * w.z;
}

fn evaluate_actor_probe(world_pos: vec3<f32>, world_normal: vec3<f32>) -> vec4<f32> {
    let box_count = u32(probe_params.face_size_and_count.w + 0.5);
    if (box_count > 0u) {
        // CS2 / VRF `lighting_lpv.slang` lifts probe lookups 2 Source units along the surface normal
        // so actors standing beside walls do not sample dark probes embedded inside wall geometry.
        let lifted = world_pos + world_normal * 2.0;
        let p = vec4<f32>(lifted.x, -lifted.z, lifted.y, 1.0);
        // Volumes holding the point blend in priority order: each takes its edge fade out of what the
        // ones before it left and the last one taken holds the remainder, so an inner volume fades
        // into the one around it across `edge_fade_dists` instead of snapping at its faces.
        var acc = vec4<f32>(0.0);
        var left: f32 = 1.0;
        var last = vec4<f32>(0.0);
        var holders: u32 = 0u;
        var selected: u32 = 0u;
        var box_uv: vec3<f32> = vec3<f32>(0.5);
        var nearest: f32 = 1e30;
        let max_iter = min(box_count, 512u);
        for (var i: u32 = 0u; i < max_iter; i = i + 1u) {
            let b = probe_boxes[i];
            let q = vec3<f32>(
                dot(p, b.axis_row0),
                dot(p, b.axis_row1),
                dot(p, b.axis_row2),
            );
            let outside_uv = q - clamp(q, vec3<f32>(0.0), vec3<f32>(1.0));
            if (all(outside_uv == vec3<f32>(0.0))) {
                let s = sample_actor_probe_box(b, q, world_normal);
                let share = left * actor_probe_box_fade(b, q);
                acc = acc + s * share;
                left = left - share;
                last = s;
                holders = holders + 1u;
                if (left <= 0.0 || holders >= ACTOR_PROBE_MAX_BLEND) {
                    break;
                }
                continue;
            }
            let outside = outside_uv * b.extents.xyz;
            let dist_sq = dot(outside, outside);
            if (holders == 0u && dist_sq < nearest) {
                nearest = dist_sq;
                selected = i;
                box_uv = q;
            }
        }
        if (holders > 0u) {
            return acc + last * left;
        }
        return sample_actor_probe_box(probe_boxes[selected], box_uv, world_normal);
    }

    if (probe_params.grid_origin_has_grid.w > 0.5) {
        let src = vec3<f32>(world_pos.x, -world_pos.z, world_pos.y);
        let uvw = (src - probe_params.grid_origin_has_grid.xyz) * probe_params.grid_inv_size.xyz
            + probe_params.grid_half_texel.xyz;
        let g = textureSampleLevel(probe_grid, probe_sampler, clamp(uvw, vec3<f32>(0.0), vec3<f32>(1.0)), 0.0);
        return vec4<f32>(g.rgb * g.rgb * 4.0, g.a);
    }

    return vec4<f32>(
        mix(frame.ground_color.rgb, frame.sky_color.rgb, world_normal.y * 0.5 + 0.5),
        1.0,
    );
}

// Source 2 `HemiOctAnisoRoughness`: RG stores the hemi-octahedral encoding of `(rough_u, rough_v, 1)`,
// so the per-axis roughness pair is the decoded vector's tangent components over its Z.
fn decode_hemi_oct_aniso_roughness(rg: vec2<f32>) -> vec2<f32> {
    let v = decode_hemi_oct_normal(rg);
    return clamp(abs(v.xy) / max(v.z, 1e-3), vec2<f32>(0.0), vec2<f32>(1.0));
}

// `csgo_weapon` `g_flPearlescentScale`: shifts paint albedo hue across view incidence in sRGB space
// so saturated finishes (e.g. AK-47 Nightwish, Printstream) transition across the hue wheel cleanly.
fn pearlescent_albedo(rgb: vec3<f32>, ndotv: f32, scale: f32) -> vec3<f32> {
    let srgb = pow(max(rgb, vec3<f32>(0.0)), vec3<f32>(1.0 / 2.2));
    let angle = (1.0 - ndotv) * scale * 1.35;
    let k = vec3<f32>(0.57735027);
    let c = cos(angle);
    let s = sin(angle);
    let rotated = clamp(srgb * c + cross(k, srgb) * s + k * dot(k, srgb) * (1.0 - c), vec3<f32>(0.0), vec3<f32>(1.0));
    return pow(rotated, vec3<f32>(2.2));
}

// Kajiya-Kay strand lobe along a tangent shifted toward the normal by `shift`.
fn kajiya_kay_strand(strand: vec3<f32>, n: vec3<f32>, h: vec3<f32>, shift: f32, exponent: f32) -> f32 {
    let t = normalize(strand + n * shift);
    let tdoth = dot(t, h);
    let sin_th = sqrt(max(1.0 - tdoth * tdoth, 0.0));
    return smoothstep(-1.0, 0.0, tdoth) * pow(sin_th, exponent);
}

fn fresnel_schlick(f0: vec3<f32>, cosine: f32) -> vec3<f32> {
    let g = 1.0 - clamp(cosine, 0.0, 1.0);
    let g2 = g * g;
    return mix(f0, vec3<f32>(1.0), g2 * g2 * g);
}

fn env_fresnel(f0: vec3<f32>, ndotv: f32, roughness: f32) -> vec3<f32> {
    let g = 1.0 - clamp(ndotv, 0.0, 1.0);
    let g2 = g * g;
    return f0 + (max(vec3<f32>(1.0 - roughness), f0) - f0) * (g2 * g2 * g);
}

// VRF envmap.slang:83-99 GetEnvMapNormalization: brightening capped by a roughness ramp, darkening
// uncapped (that is the specular occlusion it exists for). CUBEMAP_NORMALIZATION_ROUGHNESS_BEGIN /
// CUBEMAP_NORMALIZATION_MAX are not defined in vrf_ref: 0.2 / 3.0 keep the previous viewmodel ramp (unverified).
const ENV_NORMALIZATION_ROUGHNESS_BEGIN: f32 = 0.2;
const ENV_NORMALIZATION_MAX: f32 = 3.0;

fn env_map_normalization(roughness: f32, baked_luma: f32, irradiance: vec3<f32>) -> f32 {
    if (baked_luma <= 0.0) {
        return 1.0;
    }
    let ramp = clamp((roughness - ENV_NORMALIZATION_ROUGHNESS_BEGIN) / (1.0 - ENV_NORMALIZATION_ROUGHNESS_BEGIN), 0.0, 1.0);
    let ceiling = mix(1.0, ENV_NORMALIZATION_MAX, ramp);
    return min(dot(irradiance, LUMA_PLAYER_REC709) / baked_luma, ceiling);
}

// VRF lighting.slang:983 + :985-992 (SCREEN_SPACE_AO): pow(NoV + ao, max(roughness, 0.05)^2) - 1 + ao.
fn compute_specular_ao(ndotv: f32, ao: f32, roughness: f32) -> f32 {
    let r = max(roughness, 0.05);
    return clamp(pow(clamp(ndotv, 0.0, 1.0) + ao, r * r) - 1.0 + ao, 0.0, 1.0);
}

fn ggx_distribution(ndoth: f32, roughness: f32) -> f32 {
    let alpha = max(roughness * roughness, 1e-4);
    let a = ndoth * alpha;
    let d = min(alpha / max((1.0 - ndoth * ndoth) + a * a, 1e-6), 453.5);
    return d * d;
}

// Official csgo_character / csgo_weapon PS sun specular (w9c1_csgo_character_vrf.vfx:1743-1747,
// w9c1_csgo_weapon_vrf.vfx:1733-1746): k = (r + 1)^2 * 0.125,
// Vis = 1 / (4 * (NdotL * (1 - k) + k) * (NdotV * (1 - k) + k)); mix(x, 1, k) == x * (1 - k) + k.
fn ggx_visibility(ndotl: f32, ndotv: f32, roughness: f32) -> f32 {
    let k = (roughness + 1.0) * (roughness + 1.0) * 0.125;
    return 0.25 / max(mix(ndotl, 1.0, k) * mix(ndotv, 1.0, k), 1e-4);
}

fn direct_cloth_lobe(ndoth: f32, ndotl: f32, ndotv: f32, roughness: f32) -> f32 {
    // Official csgo_character PS g_bClothShading branch (w9c1_csgo_character_vrf.vfx:1751-1754):
    // r = dot(roughness.xy, 0.5); a = max(r * r, 1e-5); v = saturate(NdotV + 0.001);
    // lobe = (2 + 1/a) * pow(1 - NdotH^2, 0.5/a) / (NdotL + v - NdotL * v) * 0.124999918 * NdotL.
    // The caller multiplies NoL once more (official `_15806 = F * _11621 * _13811`).
    let a = max(roughness * roughness, 9.9999997e-6);
    let v = clamp(ndotv + 0.001, 0.0, 1.0);
    let d = (2.0 + 1.0 / a) * pow(1.0 - ndoth * ndoth, 0.5 / a);
    return d / ((ndotl + v) - ndotl * v) * 0.124999918 * ndotl;
}

fn sticker_fit(rgb: vec3<f32>, levels: vec3<f32>, boost: f32, boost_factor: f32) -> vec3<f32> {
    let luma = dot(clamp(rgb * boost, vec3<f32>(0.0), vec3<f32>(1.0)), LUMA_REC709);
    let hue = normalize(max(vec3<f32>(0.0003), rgb)) * 1.06;
    let brightness = pow(max(rgb.x, max(rgb.y, rgb.z)) * boost, levels.y);
    let min_luma = hue * (levels.x * 1.732 / max(length(hue) * dot(hue, LUMA_REC709), 1e-6));
    var fitted = max(min_luma, hue * mix(levels.x, levels.z, clamp(brightness, 0.0, 1.0)));
    fitted = mix(fitted, min(vec3<f32>(levels.z), fitted + vec3<f32>(luma * boost)), max(0.0, boost - 1.0) * boost_factor);
    return mix(vec3<f32>(levels.x), fitted, sqrt(smoothstep(0.0003, max(levels.x, 0.0004), luma)));
}

fn sticker_glint(view: vec3<f32>, n: vec3<f32>) -> vec3<f32> {
    let wave = sin(reflect(view, n) * 12.0);
    let peak = max(vec3<f32>(0.0), wave - vec3<f32>(0.99)) * 100.0;
    let dark = pow(dot(clamp(-wave, vec3<f32>(0.0), vec3<f32>(1.0)), LUMA_REC709), 4.0);
    let middle = dot(clamp(vec3<f32>(0.15) - wave, vec3<f32>(0.0), vec3<f32>(1.0)), LUMA_REC709) * 0.25;
    return vec3<f32>(dark + middle) + (peak + pow(peak.yzx, vec3<f32>(4.0))) * 3.0;
}

fn sample_viewmodel_sun_shadow(
    sun_clip: vec4<f32>,
    geom_ndotl: f32,
    screen_xy: vec2<f32>,
    d_uvz_dx: vec3<f32>,
    d_uvz_dy: vec3<f32>,
) -> f32 {
    if (frame.sun_dir.w < 0.5 || geom_ndotl <= 0.0) {
        return 1.0;
    }
    let ndc = sun_clip.xyz / max(sun_clip.w, 1e-6);
    let uvz = vec3<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5, ndc.z);
    if (uvz.x < 0.0 || uvz.x > 1.0 || uvz.y < 0.0 || uvz.y > 1.0 || uvz.z < 0.0 || uvz.z > 1.0) {
        return 1.0;
    }

    let dims = vec2<f32>(textureDimensions(viewmodel_shadow_tex));
    let texel = vec2<f32>(1.0) / max(dims, vec2<f32>(1.0));
    let det = d_uvz_dx.x * d_uvz_dy.y - d_uvz_dx.y * d_uvz_dy.x;
    let raw_grad = vec2<f32>(
        d_uvz_dx.z * d_uvz_dy.y - d_uvz_dx.y * d_uvz_dy.z,
        d_uvz_dx.x * d_uvz_dy.z - d_uvz_dx.z * d_uvz_dy.x,
    );
    let depth_grad = select(vec2<f32>(0.0), raw_grad / det, abs(det) > 1e-10);
    let base_bias = frame.sun_color.w;
    let slope_lim = vec2<f32>(base_bias * 4.0);
    let slope = clamp(depth_grad * texel, -slope_lim, slope_lim);
    let bias = base_bias * 0.12 + (abs(slope.x) + abs(slope.y)) * 0.5;

    let rot = 6.2831853 * fract(52.9829189 * fract(dot(screen_xy, vec2<f32>(0.06711056, 0.00583715))));
    let c = cos(rot) * 2.5;
    let s = sin(rot) * 2.5;
    let disk = mat2x2<f32>(vec2<f32>(c, s), vec2<f32>(-s, c));

    var taps = array<vec2<f32>, 12>(
        vec2<f32>(0.204124, 0.000000),
        vec2<f32>(-0.260292, 0.239252),
        vec2<f32>(0.039815, -0.454731),
        vec2<f32>(0.391009, 0.372485),
        vec2<f32>(-0.606198, -0.086772),
        vec2<f32>(0.440423, -0.514162),
        vec2<f32>(0.045799, 0.734525),
        vec2<f32>(-0.579862, -0.537080),
        vec2<f32>(0.838983, 0.067432),
        vec2<f32>(-0.620390, 0.637835),
        vec2<f32>(0.060977, -0.933425),
        vec2<f32>(0.653194, 0.728918),
    );
    var sum: f32 = 0.0;
    for (var i: u32 = 0u; i < 12u; i = i + 1u) {
        let off = disk * taps[i];
        let tap_uv = clamp(uvz.xy + off * texel, vec2<f32>(0.0), vec2<f32>(1.0));
        let ref_d = clamp(uvz.z + dot(slope, off) - bias, 0.0, 1.0);
        sum = sum + textureSampleCompareLevel(viewmodel_shadow_tex, samp_shadow, tap_uv, ref_d);
    }
    return sum / 12.0;
}

// -- Baked local lights + map atmospheric fog (968dc392 playerMaterials.ts) --

fn actor_local_soft_edge(p: vec2<f32>, core: vec2<f32>, roundness: f32) -> f32 {
    if (roundness == 0.0) {
        let t = vec2<f32>(1.0) - smoothstep(core, max(vec2<f32>(1.0), core + vec2<f32>(1e-5)), p);
        return t.x * t.y;
    }
    let power = 2.0 / max(roundness, 1e-5);
    let safe_p = max(p, vec2<f32>(1e-6));
    let outer = pow(safe_p, vec2<f32>(power));
    let outer_dist = pow(max(outer.x + outer.y, 1e-30), -1.0 / power);
    let inner = pow(max(vec2<f32>(core.y, core.x) * safe_p, vec2<f32>(1e-6)), vec2<f32>(power));
    let inner_dist = core.x * core.y * pow(max(inner.x + inner.y, 1e-30), -1.0 / power);
    let sm = 1.0 - smoothstep(inner_dist, outer_dist, 1.0);
    let hd = select(0.0, 1.0, outer_dist > 1.0);
    return select(hd, sm, inner_dist < outer_dist);
}

fn actor_project_cookie(layer: i32, ndc: vec2<f32>) -> vec3<f32> {
    let uv = vec2<f32>(-ndc.x, ndc.y) * vec2<f32>(0.5, -0.5) + vec2<f32>(0.5);
    return textureSampleLevel(light_cookies, samp_clamp, clamp(uv, vec2<f32>(0.0), vec2<f32>(1.0)), layer - 1, 0.0).rgb;
}

// `evaluateBakedLocalLights`: returns base_diffuse * diffuse + specular * spec_scale.
// Third-person actors also sample the local shadow atlas for grounded indoor lamp shading.
fn eval_actor_local_lights(
    world_pos: vec3<f32>,
    normal: vec3<f32>,
    view_dir: vec3<f32>,
    roughness: f32,
    f0: vec3<f32>,
    base_diffuse: vec3<f32>,
    spec_scale: f32,
    use_local_shadows: bool,
) -> vec3<f32> {
    let count = min(u32(lighting.ibl_flags.w + 0.5), MAX_ACTIVE_LOCAL_LIGHTS);
    let cluster = local_light_cluster(world_pos);
    let iter_count = select(count, min(count, LIGHT_CLUSTER_MAX), cluster >= 0);
    var total_diffuse = vec3<f32>(0.0);
    var total_specular = vec3<f32>(0.0);
    let ndotv = clamp(dot(normal, view_dir), 0.0, 1.0);
    for (var k: u32 = 0u; k < iter_count; k = k + 1u) {
        let i = local_light_slot(cluster, k);
        if (i >= count) { break; }
        let lt = local_lights[i];
        let weight = lt.weight_pad.x;
        if (weight <= 0.0) { continue; }
        if (lt.weight_pad.y > 0.5) {
            let p4 = vec4<f32>(world_pos, 1.0);
            if (abs(dot(lt.illum_p0, p4)) > 1.0 || abs(dot(lt.illum_p1, p4)) > 1.0 || abs(dot(lt.illum_p2, p4)) > 1.0) {
                continue;
            }
        }
        let delta = world_pos - lt.pos_range.xyz;
        let range = lt.pos_range.w;
        let kind = i32(round(lt.dir_kind.w));
        let gates = i32(round(lt.falloff_gates.w));
        let cookie_layer = gates >> 2u;
        var light_dir = vec3<f32>(0.0);
        var cookie = vec3<f32>(1.0);
        var atten: f32 = 0.0;

        if (kind == 0) {
            // Barn light
            let depth = dot(delta, lt.dir_kind.xyz);
            if (depth > 0.0 && depth < range) {
                let near_p = lt.proj_seg.x;
                let inv_proj = select(1.0, near_p / (near_p + depth), near_p > 0.0);
                let ndc = (vec2<f32>(dot(delta, lt.right_half_w.xyz), dot(delta, lt.up_half_h.xyz)) - lt.proj_seg.yz * depth)
                    * inv_proj / max(vec2<f32>(lt.right_half_w.w, lt.up_half_h.w), vec2<f32>(1e-6));
                let xy = abs(ndc);
                if (max(xy.x, xy.y) < 1.0) {
                    let z = select(depth / range, (depth * (near_p + range)) / (range * (near_p + depth)), near_p > 0.0);
                    let far_fade = select(1.0, smoothstep(0.0, 1.0, (1.0 - z) * lt.soft_skirts.z), lt.soft_skirts.z > 0.0);
                    let near_fade = select(1.0, smoothstep(0.0, 1.0, z * lt.soft_skirts.w), lt.soft_skirts.w > 0.0);
                    let fade = far_fade * near_fade;
                    if (cookie_layer > 0) {
                        cookie = actor_project_cookie(cookie_layer, ndc);
                    } else {
                        cookie = vec3<f32>(actor_local_soft_edge(xy, lt.soft_skirts.xy, lt.cone_rough.z));
                    }
                    let beam = lt.dir_kind.xyz + lt.right_half_w.xyz * lt.proj_seg.y + lt.up_half_h.xyz * lt.proj_seg.z;
                    if (near_p == 0.0) {
                        light_dir = normalize(-beam);
                        atten = fade;
                    } else {
                        let off = beam * near_p;
                        let ray = -delta - off;
                        let d2 = dot(ray, ray);
                        light_dir = ray * inverseSqrt(max(d2, 1e-8));
                        atten = fade / max(d2, dot(off, off));
                    }
                }
            }
        } else {
            // Omni (1) / Rect (2) / Spot (3): linear cone ramp with segment-axis ray (no smoothstep).
            let d2 = dot(delta, delta);
            if (d2 < range * range && d2 >= 1e-8) {
                let dist = sqrt(d2);
                light_dir = -delta / dist;
                var angle: f32 = 1.0;
                if (lt.cone_rough.y != 0.0) {
                    let half_seg = lt.proj_seg.w;
                    var axis_ray = delta;
                    if (half_seg > 0.0) {
                        let right = lt.right_half_w.xyz;
                        axis_ray = axis_ray - right * clamp(dot(delta, right), -half_seg, half_seg);
                    }
                    let cos_a = dot(lt.dir_kind.xyz, axis_ray) * inverseSqrt(max(dot(axis_ray, axis_ray), 1e-8));
                    angle = clamp(lt.cone_rough.x + lt.cone_rough.y * cos_a, 0.0, 1.0);
                }
                if (lt.falloff_gates.x + lt.falloff_gates.y + lt.falloff_gates.z > 0.0) {
                    let cd = max(dist, 1.0);
                    atten = angle / max(dot(lt.falloff_gates.xyz, vec3<f32>(1.0, cd, cd * cd)), 1.0);
                } else {
                    let skirt = lt.soft_skirts.z;
                    let fade = select(1.0, smoothstep(0.0, 1.0, (1.0 - dist / range) * skirt), skirt > 0.0);
                    atten = (angle * fade) / max(d2, 1.0);
                }
                if (kind == 2 && dot(delta, lt.dir_kind.xyz) <= 0.0) {
                    atten = 0.0;
                } else if (kind == 2 && cookie_layer > 0 && lt.right_half_w.w > 0.0 && lt.up_half_h.w > 0.0) {
                    let ndc = vec2<f32>(dot(delta, lt.right_half_w.xyz), dot(delta, lt.up_half_h.xyz))
                        / vec2<f32>(lt.right_half_w.w, lt.up_half_h.w);
                    if (any(abs(ndc) >= vec2<f32>(1.0))) {
                        atten = 0.0;
                    } else {
                        cookie = actor_project_cookie(cookie_layer, ndc);
                    }
                }
            }
        }

        if (atten <= 0.0) { continue; }
        let ndotl = clamp(dot(normal, light_dir), 0.0, 1.0);
        if (ndotl <= 0.0) { continue; }
        var vis: f32 = 1.0;
        if (use_local_shadows) {
            let orig_light_idx = i32(round(lt.weight_pad.z));
            if (orig_light_idx >= 0) {
                vis = sample_local_shadow_atlas(orig_light_idx, world_pos, normal);
            }
        }
        if (vis <= 0.0) { continue; }
        let rad = lt.color_shadow.rgb * cookie * (atten * weight * vis);
        if ((gates & 1) != 0) {
            total_diffuse = total_diffuse + rad * ndotl;
        }
        if ((gates & 2) != 0) {
            // Representative-point specular for Barn / Rect / Tube local lights, identical to
            // `map_full.wgsl::eval_baked_local_lights` (VRF `lighting_barn.slang` / Karis 2013):
            // closest point of the light shape to the reflection ray, plus the area-widened
            // roughness energy normalization (a / a')^2 for barn/rect rectangles.
            var spec_dir = light_dir;
            var spec_norm: f32 = 1.0;
            let refl = reflect(-view_dir, normal);
            if ((kind == 0 || kind == 2) && lt.right_half_w.w > 0.0 && lt.up_half_h.w > 0.0) {
                let l_center = -delta;
                let denom_p = dot(refl, lt.dir_kind.xyz);
                let t_hit = select(length(l_center), dot(l_center, lt.dir_kind.xyz) / denom_p, abs(denom_p) > 1e-4);
                let hit_pt = select(l_center, refl * max(t_hit, 0.0) - l_center, t_hit > 0.0);
                let rx = clamp(dot(hit_pt, lt.right_half_w.xyz), -lt.right_half_w.w, lt.right_half_w.w);
                let ry = clamp(dot(hit_pt, lt.up_half_h.xyz), -lt.up_half_h.w, lt.up_half_h.w);
                let rep = l_center + lt.right_half_w.xyz * rx + lt.up_half_h.xyz * ry;
                let rep_len2 = dot(rep, rep);
                if (rep_len2 > 1e-6) {
                    spec_dir = rep * inverseSqrt(rep_len2);
                }
                let area_r = sqrt(lt.right_half_w.w * lt.up_half_h.w);
                let a_base = max(roughness, lt.cone_rough.w);
                let a_prime = clamp(a_base + area_r / max(2.0 * sqrt(max(rep_len2, 1.0)), 1.0), 0.04, 1.0);
                spec_norm = (a_base / a_prime) * (a_base / a_prime);
            } else if (lt.proj_seg.w > 0.0) {
                // Tube / linear segment representative point.
                let seg_a = lt.right_half_w.xyz * lt.proj_seg.w;
                let l0 = -delta - seg_a;
                let ld = seg_a * 2.0;
                let r_dot_ld = dot(refl, ld);
                let t_seg = clamp((dot(refl, l0) * r_dot_ld - dot(l0, ld)) / max(dot(ld, ld) - r_dot_ld * r_dot_ld, 1e-5), 0.0, 1.0);
                let rep = l0 + ld * t_seg;
                let rep_len2 = dot(rep, rep);
                if (rep_len2 > 1e-6) {
                    spec_dir = rep * inverseSqrt(rep_len2);
                }
            }
            let spec_ndotl = clamp(dot(normal, spec_dir), 0.0, 1.0);
            let half_sum = spec_dir + view_dir;
            let h = half_sum * inverseSqrt(max(dot(half_sum, half_sum), 1e-8));
            let ndoth = clamp(dot(normal, h), 0.0, 1.0);
            let vdoth = clamp(dot(view_dir, h), 0.0, 1.0);
            let perc = clamp(max(roughness, lt.cone_rough.w), 0.04, 1.0);
            let a = perc * perc;
            let k = min(a / max((1.0 - ndoth * ndoth) + a * a * ndoth * ndoth, 1e-6), 453.5);
            let g = (perc + 1.0) * (perc + 1.0) * 0.125;
            let smith = 0.25 / max(mix(g, 1.0, spec_ndotl) * mix(g, 1.0, ndotv), 1e-4);
            let edge = 1.0 - vdoth;
            let e2 = edge * edge;
            let fres = f0 + (vec3<f32>(1.0) - f0) * (e2 * e2 * edge);
            total_specular = total_specular + rad * spec_ndotl * fres * (k * k * smith * spec_norm);
        }
    }
    return base_diffuse * total_diffuse + total_specular * spec_scale;
}

fn actor_fog_height_amount(h_band: vec3<f32>, altitude: f32) -> f32 {
    if (h_band.z <= 0.0) { return 1.0; }
    let base = max(h_band.x + h_band.y * altitude, 0.0);
    return clamp(pow(base, max(h_band.z, 1e-5)), 0.0, 1.0);
}

// `applyMapFog`: gradient + height-attenuated cubemap fog, world actors only.
fn apply_actor_map_fog(radiance: vec3<f32>, world_pos: vec3<f32>, eye_pos: vec3<f32>) -> vec3<f32> {
    let ray = world_pos - eye_pos;
    let world_scale = lighting.grad_fog_height.w;
    let dist = length(ray) * world_scale;
    let altitude = world_pos.y * world_scale + lighting.grad_fog_color.w;
    var gradient: f32 = 0.0;
    if (lighting.grad_fog.z > 0.0) {
        let t = clamp(lighting.grad_fog.x + lighting.grad_fog.y * dist, 0.0, 1.0);
        gradient = pow(t, max(lighting.grad_fog.w, 1e-5))
            * actor_fog_height_amount(lighting.grad_fog_height.xyz, altitude)
            * lighting.grad_fog.z;
    }
    var scatter = lighting.grad_fog_color.rgb * gradient;
    var trans = 1.0 - gradient;
    let dist_in = lighting.cube_fog.x + lighting.cube_fog.y * dist;
    if (lighting.cube_fog.w > 0.0 && dist_in > 0.0 && dist > 0.0 && lighting.wet_extra.y > 0.5) {
        let h_amt = actor_fog_height_amount(lighting.cube_fog_height.xyz, altitude);
        if (h_amt > 0.0) {
            let raw_amt = clamp(pow(dist_in, max(lighting.cube_fog.z, 1e-5)), 0.0, 1.0) * h_amt;
            let opac = raw_amt * lighting.cube_fog.w;
            // Matches `968dc392:mapAtmosphereShader.ts`: `max_lod * clamp(1 - raw_amt * fog_lod, 0, 1)`.
            let lod = lighting.cube_fog_intensity.w * clamp(1.0 - raw_amt * lighting.cube_fog_height.w, 0.0, 1.0);
            let cube_dir = normalize(vec3<f32>(
                dot(lighting.fog_cube_r0.xyz, ray),
                dot(lighting.fog_cube_r1.xyz, ray),
                dot(lighting.fog_cube_r2.xyz, ray),
            ));
            let cube_col = textureSampleLevel(fog_cube, samp_clamp, cube_dir, lod).rgb * lighting.cube_fog_intensity.rgb;
            scatter = mix(scatter, cube_col, opac);
            trans = trans * (1.0 - opac);
        }
    }
    return radiance * trans + scatter;
}

// -- F_DETAIL_TEXTURE / F_SELF_ILLUM (same math as the `map_full.wgsl` world path) --

// `F_DETAIL_TEXTURE == 1` (Mod2X): `detail_transform(environment = false)` affine UV, encoded
// (srgb = false) detail sample, `mix(albedo, albedo * detail * 1.9922, g_fDetailBlendFactor)`.
fn actor_detail_mod2x(albedo: vec3<f32>, uv: vec2<f32>) -> vec3<f32> {
    let uvw = vec3<f32>(uv, 1.0);
    let d_uv = vec2<f32>(dot(mat.detail_u.xyz, uvw), dot(mat.detail_v.xyz, uvw));
    let d_raw = textureSampleBias(tex_detail, samp_repeat, d_uv, frame.mip_bias).rgb;
    return mix(albedo, albedo * d_raw * DETAIL_MOD2X_SCALE, clamp(mat.detail_v.w, 0.0, 1.0));
}

// `F_SELF_ILLUM` linear HDR emission:
// csgo_complex S_SELF_ILLUM=1 PS (w9c2b_complex_si_vrf.vfx:305,926): `si = mask.rgb * g_vSelfIllumTintScaled`,
// `out += mix(si, si * albedo, g_flSelfIllumAlbedoFactor)` (factor unclamped); TintScaled = linear_tint * scale * exp2(brightness).
// UV0 is unscrolled: `ActorPbrFrameUniforms` carries no frame clock for `g_vSelfIllumScrollSpeed`.
fn actor_self_illum(albedo: vec3<f32>, uv: vec2<f32>) -> vec3<f32> {
    let si_mask = textureSampleBias(tex_self_illum, samp_repeat, uv, frame.mip_bias).rgb;
    let si_gain = mat.self_illum_params.y * exp2(mat.self_illum_tint.w);
    let si = si_mask * mat.self_illum_tint.rgb * si_gain;
    return mix(si, si * albedo, vec3<f32>(mat.self_illum_params.x));
}

fn actor_skin(in: VertexInput, base_slot: u32) -> mat4x4<f32> {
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
    return skin;
}

@vertex
fn vs_main(in: VertexInput, @builtin(instance_index) base_slot: u32) -> VertexOutput {
    let skin = actor_skin(in, base_slot);
    let wp = (skin * vec4<f32>(in.pos, 1.0)).xyz;
    let wn = normalize((skin * vec4<f32>(in.normal, 0.0)).xyz + vec3<f32>(0.0, 1e-5, 0.0));
    // Authored tangent stays unnormalized: a zero tangent marks "no authored tangent" for the
    // fragment stage, which then falls back to the screen-space cotangent frame.
    let wt = (skin * vec4<f32>(in.tangent.xyz, 0.0)).xyz;

    var sph_t = vec3<f32>(0.0);
    if ((mat.flags.x & FLAG_HAS_SPHERICAL_ANISO) != 0u) {
        var proj = cross(mat.spherical_aniso.xyz, in.smooth_normal);
        let ang = mat.spherical_aniso.w;
        if (ang != 0.0) {
            proj = mix(cross(proj, in.smooth_normal), proj * sign(ang), abs(ang));
        }
        sph_t = (skin * vec4<f32>(proj, 0.0)).xyz;
    }

    var out: VertexOutput;
    out.clip_pos = frame.view_proj * vec4<f32>(wp, 1.0);
    out.world_pos = wp;
    out.world_normal = wn;
    out.world_tangent = vec4<f32>(wt, in.tangent.w);
    out.uv = in.uv;
    out.uv2 = in.uv2;
    out.local_pos = in.pos;
    out.spherical_tangent = sph_t;
    out.vm_sun_clip = frame.viewmodel_sun_matrix * vec4<f32>(wp, 1.0);
    return out;
}

@vertex
fn vs_depth_only(in: VertexInput, @builtin(instance_index) base_slot: u32) -> @builtin(position) @invariant vec4<f32> {
    let wp = (actor_skin(in, base_slot) * vec4<f32>(in.pos, 1.0)).xyz;
    return frame.view_proj * vec4<f32>(wp, 1.0);
}

@fragment
fn fs_main(in: VertexOutput, @builtin(front_facing) front_facing: bool) -> @location(0) vec4<f32> {
    let flags = mat.flags.x;
    let is_viewmodel = frame.eye_pos.w > 0.5;

    // Cutaway clip plane for third-person world actors.
    if (!is_viewmodel) {
        let plane_dist = dot(in.world_pos, frame.clip_plane.xyz) + frame.clip_plane.w;
        if (plane_dist < 0.0) {
            discard;
        }
    }

    // Compute screen-space derivatives in uniform control flow before any per-pixel branches.
    let raw_actor_pos = select(in.world_pos, (frame.viewmodel_to_world * vec4<f32>(in.world_pos, 0.0)).xyz, is_viewmodel);
    let dp_dx = dpdx(raw_actor_pos);
    // WGSL dpdy is screen-down; negate to the GL screen-up convention used by the
    // cotangent-frame/aniso math below (sampling grads are sign-agnostic).
    let dp_dy = -dpdy(raw_actor_pos);
    let duv_dx = dpdx(in.uv);
    let duv_dy = -dpdy(in.uv);
    let vm_ndc = in.vm_sun_clip.xyz / max(in.vm_sun_clip.w, 1e-6);
    let vm_uvz = vec3<f32>(vm_ndc.x * 0.5 + 0.5, 0.5 - vm_ndc.y * 0.5, vm_ndc.z);
    let d_vm_dx = dpdx(vm_uvz);
    let d_vm_dy = dpdy(vm_uvz);

    // Sample base albedo (with optional StatTrak 6-digit atlas mapping).
    var sample_uv = in.uv;
    if ((flags & FLAG_IS_STATTRAK) != 0u) {
        let slot = floor(in.uv.x) - 1.0;
        // Exact integer place value: a float 10^k power is exp2(k*log2(10)) on GPUs and may overshoot
        // (e.g. 100.00001), making floor(300 / denom) = 2 and showing the wrong kill digit.
        let place = u32(clamp(5.0 - slot, 0.0, 6.0));
        var denom = 1u;
        denom = select(denom, 10u, place == 1u);
        denom = select(denom, 100u, place == 2u);
        denom = select(denom, 1000u, place == 3u);
        denom = select(denom, 10000u, place == 4u);
        denom = select(denom, 100000u, place == 5u);
        // Slots left of the 6-digit field (place 6 = 10^6) keep reading 0, as before.
        let digit = select(f32((mat.flags.w / denom) % 10u), 0.0, place > 5u);
        sample_uv = vec2<f32>(fract(in.uv.x) + (digit + 1.0 - slot) / 16.0, fract(in.uv.y));
    }
    let base_tex = textureSampleBias(tex_albedo, samp_repeat, sample_uv, frame.mip_bias);

    // Resolve ironsight opacity modulation.
    let ironsight = clamp(frame.viewmodel_anchor.w, 0.0, 1.0);
    let cover = 1.0 - ironsight;
    var mat_opacity = mat.linear_tint.a;
    let is_mode = u32(mat.metal_and_opacity.z + 0.5);
    if (is_mode == 1u) {
        mat_opacity = pow(max(cover, 0.0), mat.metal_and_opacity.w);
    } else if (is_mode == 2u) {
        mat_opacity = cover * mat.metal_and_opacity.w;
    }

    let metal_from_alpha = (flags & FLAG_METAL_FROM_ALPHA) != 0u;
    let material_alpha = select(base_tex.a * mat_opacity, mat_opacity, metal_from_alpha);

    if ((flags & FLAG_IS_CUTOUT) != 0u && material_alpha < mat.surface_params.x) {
        discard;
    }
    // Surviving cutout samples have full coverage, just like opaque samples.
    let out_alpha = select(1.0, material_alpha, (flags & (FLAG_IS_BLEND | FLAG_IS_ADDITIVE)) != 0u);

    var albedo = base_tex.rgb * mat.linear_tint.rgb;
    // Detail modulates base albedo before any lighting.
    if ((flags & FLAG_HAS_DETAIL) != 0u) {
        albedo = actor_detail_mod2x(albedo, in.uv);
    }
    if ((flags & FLAG_IS_UNLIT) != 0u) {
        var unlit_color = albedo;
        if ((flags & FLAG_HAS_SELF_ILLUM) != 0u) {
            unlit_color = unlit_color + actor_self_illum(albedo, in.uv);
        }
        return vec4<f32>(max(unlit_color, vec3<f32>(0.0)), out_alpha);
    }

    // World-aligned geometric normal & tangent frame.
    let raw_n = select(in.world_normal, (frame.viewmodel_to_world * vec4<f32>(in.world_normal, 0.0)).xyz, is_viewmodel);
    var geom_n = normalize(raw_n);
    if (!front_facing) {
        geom_n = -geom_n;
    }
    let dn_dx = dpdx(geom_n);
    let dn_dy = dpdy(geom_n);

    // Tangent frame: Gram-Schmidt orthogonalized authored vertex tangent with bitangent sign
    // `cross(N, T) * tangent.w` whenever one is supplied (|T|^2 > 0.01); the screen-space
    // cotangent frame (dp/duv derivatives) is only the fallback when no authored tangent exists.
    let authored_t = select(in.world_tangent.xyz, (frame.viewmodel_to_world * vec4<f32>(in.world_tangent.xyz, 0.0)).xyz, is_viewmodel);
    let authored_proj = authored_t - geom_n * dot(authored_t, geom_n);
    let tangent_sign = select(1.0, -1.0, in.world_tangent.w < 0.0);
    let has_authored_tangent = dot(in.world_tangent.xyz, in.world_tangent.xyz) > 0.01 && dot(authored_proj, authored_proj) > 1e-8;
    var frame_t = authored_t;
    var frame_b = cross(geom_n, authored_t) * tangent_sign;
    var has_frame = false;
    if (has_authored_tangent) {
        frame_t = normalize(authored_proj);
        frame_b = cross(geom_n, frame_t) * tangent_sign;
        has_frame = true;
    } else {
        let cot_det = duv_dx.x * duv_dy.y - duv_dx.y * duv_dy.x;
        let cot_raw = dp_dx * duv_dy.y - dp_dy * duv_dx.y;
        let cot_len2 = dot(cot_raw, cot_raw);
        if (abs(cot_det) > 1e-10 && cot_len2 > 1e-12) {
            let hand = sign(cot_det);
            frame_t = cot_raw * (hand * inverseSqrt(cot_len2));
            frame_b = cross(geom_n, frame_t) * hand;
            has_frame = true;
        }
    }

    var shade_n = geom_n;
    var roughness: f32 = 0.75;
    var metalness: f32 = select(mat.surface_params.y, clamp(base_tex.a, 0.0, 1.0), metal_from_alpha);
    var ao: f32 = 1.0;
    var cloth: f32 = 0.0;
    var sticker_cov: f32 = 0.0;
    let is_weapon = (flags & FLAG_IS_WEAPON) != 0u;

    if ((flags & FLAG_HAS_AO) != 0u && (flags & FLAG_PACKED_SURFACE) == 0u) {
        let ao_s = textureSampleBias(tex_ao, samp_repeat, in.uv, frame.mip_bias);
        ao = clamp(select_channel(ao_s, mat.flags.y), 0.15, 1.0);
    }
    if ((flags & FLAG_HAS_RM) != 0u) {
        let rm = textureSampleBias(tex_rm, samp_repeat, in.uv, frame.mip_bias);
        roughness = rm.r;
        if (!metal_from_alpha) {
            metalness = mix(mat.metal_and_opacity.x, mat.metal_and_opacity.y, rm.g);
        }
        if ((flags & FLAG_PACKED_SURFACE) != 0u) {
            ao = clamp(rm.b, 0.15, 1.0);
            if (is_weapon) {
                sticker_cov = rm.a;
            } else {
                cloth = rm.a;
            }
        }
    }
    if ((flags & FLAG_HAS_NORMAL) != 0u) {
        let nr = textureSampleBias(tex_normal, samp_repeat, in.uv, frame.mip_bias);
        if ((flags & FLAG_NORMAL_ROUGHNESS_BLUE) != 0u) {
            roughness = nr.b;
        }
        let ts_n = decode_hemi_oct_normal(nr.rg);
        if (has_frame) {
            shade_n = normalize(frame_t * ts_n.x + frame_b * ts_n.y + geom_n * ts_n.z);
        }
    }

    let world_pos = select(raw_actor_pos, frame.eye_pos.xyz + raw_actor_pos, is_viewmodel);
    let surface_to_eye = select(frame.eye_pos.xyz - raw_actor_pos, -raw_actor_pos, is_viewmodel);
    let view_dir = normalize(surface_to_eye);
    let sun_dir = normalize(frame.sun_dir.xyz);

    // Holo & glitter sticker finish layers.
    var sticker_self_illum = vec3<f32>(0.0);
    if ((flags & FLAG_HAS_STICKERS) != 0u && mat.flags.z > 0u) {
        let data_dims = max(vec2<f32>(textureDimensions(tex_sticker_data)), vec2<f32>(1.0));
        let color_dims = max(vec2<f32>(textureDimensions(tex_sticker_color)), vec2<f32>(1.0));
        let proj_scale = mat.sticker_proj_size.xy / data_dims;
        let count = min(mat.flags.z, 8u);
        for (var i: u32 = 0u; i < count; i = i + 1u) {
            let levels_boost = mat.sticker_levels[i];
            let st_meta = mat.sticker_meta[i];
            let extra = mat.sticker_extra[i];
            let layer = i32(i);
            let f_uv = fract(in.uv);
            let filtered_mask = textureSampleGrad(
                tex_sticker_data,
                samp_repeat,
                f_uv * proj_scale,
                layer,
                duv_dx * proj_scale * 0.5,
                duv_dy * proj_scale * 0.5,
            );
            if (extra.x < 0.5) {
                // Holo spectrum shift driven by view dot normal & view dot sun.
                let pt_coord = vec2<i32>(f_uv * mat.sticker_proj_size.xy);
                let point_mask = textureLoad(tex_sticker_data, pt_coord, layer, 0);
                let interp = select(1.0, point_mask.a / max(point_mask.r, 1e-6), point_mask.r > 0.0);
                let mask_rgb = mix(point_mask.rgb, filtered_mask.rgb, interp);
                let base_spec_uv = mask_rgb.gb / max(mask_rgb.r, 1e-6);
                let spec_uv = vec2<f32>(base_spec_uv.x + dot(view_dir, geom_n) + dot(view_dir, sun_dir), base_spec_uv.y);
                let spec_size = max(st_meta.xy, vec2<f32>(1.0));
                let wrapped_y = select(
                    fract(spec_uv.y),
                    clamp(spec_uv.y, 0.5 / spec_size.y, 1.0 - 0.5 / spec_size.y),
                    st_meta.w > 0.0,
                );
                let wrapped = vec2<f32>(fract(spec_uv.x), wrapped_y) * spec_size / color_dims;
                let rgb = textureSampleLevel(tex_sticker_color, samp_repeat, wrapped, layer, 0.0).rgb;
                albedo = albedo + clamp(sticker_fit(rgb, levels_boost.xyz, levels_boost.w, st_meta.z), vec3<f32>(0.0), vec3<f32>(1.0)) * mask_rgb.r;
            } else {
                // Glitter flake normal dual-layer glint.
                let sticker_uv = filtered_mask.gb / max(filtered_mask.r, 1e-6);
                let flake_layer = i32(extra.y + 0.5);
                let flake_size = max(st_meta.xy, vec2<f32>(1.0));
                let scale = st_meta.z;
                let first_coord = vec2<i32>(fract(sticker_uv * scale) * flake_size);
                let first = textureLoad(tex_sticker_data, first_coord, flake_layer, 0);
                let second_uv = fract((sticker_uv + vec2<f32>(0.5)) * scale) * flake_size / data_dims;
                let second = textureSampleLevel(tex_sticker_data, samp_repeat, second_uv, flake_layer, 0.0);
                let color_uv = sticker_uv * max(extra.zw, vec2<f32>(1.0)) / color_dims;
                var raw_rgb = textureSampleLevel(tex_sticker_color, samp_repeat, color_uv, layer, 0.0).rgb;
                if (filtered_mask.r > 0.0) {
                    let tbn = mat3x3<f32>(frame_t, frame_b, geom_n);
                    let n1 = decode_hemi_oct_normal(first.rg);
                    let glint_a = sticker_glint(view_dir, normalize(tbn * (n1 * n1.z))) * first.a;
                    let glint_b = sticker_glint(view_dir, normalize(tbn * decode_hemi_oct_normal(second.rg))) * second.a;
                    if (st_meta.w > 0.0) {
                        raw_rgb = sticker_fit(raw_rgb, levels_boost.xyz, 1.0, 0.0);
                    }
                    sticker_self_illum = sticker_self_illum + max(glint_a, glint_b) * raw_rgb * levels_boost.w * filtered_mask.r;
                }
            }
        }
    }

    // Raytraced character eyeballs.
    if ((flags & FLAG_HAS_EYEBALLS) != 0u) {
        let eye_mask = textureSampleLevel(tex_eye_mask, samp_repeat, in.uv, 0.0).g;
        let d_left = in.local_pos - mat.eye_left_bind.xyz;
        let d_right = in.local_pos - mat.eye_right_bind.xyz;
        let is_left = dot(d_left, d_left) <= dot(d_right, d_right);
        var eye_mat = mat.eye_right_world;
        if (is_left) {
            eye_mat = mat.eye_left_world;
        }
        let eye_center_raw = (eye_mat * vec4<f32>(0.0, 0.0, 0.0, 1.0)).xyz;
        let eye_col0 = (eye_mat * vec4<f32>(1.0, 0.0, 0.0, 0.0)).xyz;
        let eye_scale = max(length(eye_col0), 1e-4);
        var eye_fwd_raw = normalize(eye_col0);
        var eye_up_raw = normalize((eye_mat * vec4<f32>(0.0, 0.0, 1.0, 0.0)).xyz);
        if ((flags & FLAG_EYE_POINT_AT_TARGET) != 0u) {
            let walleye_rad = select(mat.eye_extra.z, mat.eye_extra.y, is_left) * 0.017453293;
            let base_gaze = normalize(mat.eye_target_world.xyz - eye_center_raw);
            let gaze = normalize(base_gaze * cos(walleye_rad) + cross(eye_up_raw, base_gaze) * sin(walleye_rad));
            let side = normalize(cross(gaze, eye_up_raw));
            eye_up_raw = cross(side, gaze);
            eye_fwd_raw = gaze;
        }
        let eye_center = select(eye_center_raw, (frame.viewmodel_to_world * vec4<f32>(eye_center_raw, 0.0)).xyz, is_viewmodel);
        let eye_fwd = normalize(select(eye_fwd_raw, (frame.viewmodel_to_world * vec4<f32>(eye_fwd_raw, 0.0)).xyz, is_viewmodel));
        let eye_up = normalize(select(eye_up_raw, (frame.viewmodel_to_world * vec4<f32>(eye_up_raw, 0.0)).xyz, is_viewmodel));
        let eye_off = raw_actor_pos + surface_to_eye - eye_center;
        let eye_r = mat.eye_shape.x * eye_scale;
        let proj = dot(eye_off, view_dir);
        let disc = proj * proj - dot(eye_off, eye_off) + eye_r * eye_r;
        let hit_t = proj - sqrt(max(disc, 0.0));
        if (eye_mask > 0.0 && disc > 0.0 && hit_t > 0.0) {
            let sphere_n = normalize(eye_off - view_dir * hit_t);
            let eye_right = normalize(cross(eye_up, eye_fwd));
            // Snell cornea refraction (n_cornea ~ 1.376, eta = 1 / 1.376) onto iris plane.
            let refr_ray = refract(-view_dir, sphere_n, 0.726744);
            let refr_hit = sphere_n + refr_ray * (0.22 / max(dot(-refr_ray, eye_fwd), 0.25));
            let raw_iris = vec2<f32>(dot(refr_hit, eye_right), -dot(refr_hit, eye_up));
            let radial = length(raw_iris);
            let pupil_scale = mix(1.0, 1.0 + mat.eye_shape.z * 0.5, 1.0 - clamp(radial, 0.0, 1.0));
            let iris = raw_iris * pupil_scale * mix(2.0 - mat.eye_shape.y, 1.0, clamp(radial, 0.0, 1.0));
            let eye_tex = textureSampleLevel(tex_eye_albedo, samp_clamp, iris * 0.5 + vec2<f32>(0.5), 0.0);
            let gray_axis = vec3<f32>(0.57735027);
            let hue_a = mat.eye_shape.w;
            let cos_h = cos(hue_a);
            let rotated = eye_tex.rgb * cos_h
                + cross(gray_axis, eye_tex.rgb) * sin(hue_a)
                + gray_axis * dot(gray_axis, eye_tex.rgb) * (1.0 - cos_h);
            var iris_col = mix(eye_tex.rgb, rotated, eye_tex.a);
            let gray = dot(iris_col, LUMA_REC709);
            iris_col = mix(iris_col, mix(vec3<f32>(gray), iris_col, mat.eye_extra.x), eye_tex.a);
            let facing = dot(eye_fwd, sphere_n);
            let cov = eye_mask * smoothstep(0.1, 0.3, facing);
            albedo = mix(albedo, iris_col, cov);
            let cornea = normalize(sphere_n - eye_fwd * 0.5);
            let eye_n = normalize(mix(sphere_n, cornea, eye_tex.a));
            shade_n = normalize(mix(shade_n, eye_n, sqrt(max(cov, 0.0))));
        }
    }

    // Roughness + Source 2 geometric roughness floor.
    var roughness_axes = vec2<f32>(roughness, roughness);
    if ((flags & FLAG_HAS_ANISO) != 0u) {
        roughness_axes = decode_hemi_oct_aniso_roughness(
            textureSampleBias(tex_aniso, samp_repeat, in.uv, frame.mip_bias).rg,
        );
    }
    let geom_r = pow(clamp(max(dot(dn_dx, dn_dx), dot(dn_dy, dn_dy)), 0.0, 1.0), 0.333);
    roughness_axes = max(roughness_axes, vec2<f32>(max(geom_r, 0.04)));
    roughness = clamp((roughness_axes.x + roughness_axes.y) * 0.5, 0.04, 0.98);

    // 6-direction Source 2 actor light probe + per-channel skin ambient normal softness.
    let box_count = u32(probe_params.face_size_and_count.w + 0.5);
    let probe_pos = select(
        raw_actor_pos,
        select(frame.viewmodel_anchor.xyz, frame.eye_pos.xyz, box_count > 0u),
        is_viewmodel,
    );
    var probe = evaluate_actor_probe(probe_pos, shade_n);
    var skin_mask: f32 = 0.0;
    if ((flags & FLAG_HAS_SKIN_SSS) != 0u) {
        // Official SSS combo (w9c1_csgo_character_sss_vrf.vfx:468-469): mask = g_tSssMask.y.
        // g_vNormalSoftness is only used for sun/local-light diffuse (:905-913, :1253); probe
        // irradiance is never softened, so no per-channel probe re-evaluation here.
        skin_mask = textureSampleBias(tex_skin_mask, samp_repeat, in.uv, frame.mip_bias).g;
    }

    let ndotl = clamp(dot(shade_n, sun_dir), 0.0, 1.0);
    let ndotv = clamp(dot(shade_n, view_dir), 0.0, 1.0);

    if (is_weapon && mat.material_extras.x != 0.0) {
        // Mask out baked stickers (`sticker_cov` in `rm.a`) so decals keep their authored colors.
        albedo = mix(pearlescent_albedo(albedo, ndotv, mat.material_extras.x), albedo, sticker_cov);
    }

    var base_diffuse: vec3<f32>;
    var dielectric: vec3<f32>;
    if (is_weapon) {
        base_diffuse = albedo * pow(max(1.0 - metalness, 0.0), max(mat.surface_params.w, 0.01));
        // CS2 `csgo_weapon` uses fixed dielectric F0 = 0.02 (matches `08e0becc:playerMaterials.ts`).
        dielectric = vec3<f32>(0.02);
    } else {
        base_diffuse = albedo * (1.0 - metalness);
        let sheen = select(
            min(sqrt(max(albedo, vec3<f32>(0.0))) * 0.667, vec3<f32>(1.0)),
            clamp(sqrt(max(albedo, vec3<f32>(0.0))) * mat.cloth_sheen.rgb * mat.cloth_sheen.a, vec3<f32>(0.0), vec3<f32>(1.0)),
            (flags & FLAG_HAS_CLOTH_SHEEN) != 0u,
        );
        dielectric = mix(vec3<f32>(0.04), sheen, cloth);
    }
    let f0 = mix(dielectric, albedo, metalness);

    // Split-sum BRDF LUT + multiscatter + cloth energy lobe (matching 968dc392 playerMaterials.ts).
    var indirect_fresnel: vec3<f32>;
    var diffuse_weight: vec3<f32>;
    if (ibl_params.ibl_flags.z > 0.5) {
        let lut_uv = vec2<f32>(roughness, sqrt(max(1.0 - ndotv, 0.0))) * BRDF_LUT_SCALE + vec2<f32>(BRDF_LUT_BIAS);
        let endpoints = textureSampleLevel(tex_brdf_lut, samp_clamp, lut_uv, 0.0).rg;
        var single = mix(vec3<f32>(endpoints.x), vec3<f32>(endpoints.y), f0);
        if (cloth > 0.0) {
            let cloth_noh = dot(normalize(view_dir + shade_n), view_dir);
            let r2 = max(roughness * roughness, 1e-5);
            let cloth_env = (2.0 + 1.0 / r2) * pow(max(0.0, 1.0 - cloth_noh * cloth_noh), 0.5 / r2) * 0.124999918;
            single = mix(single, f0 * cloth_env, cloth);
        }
        let missing = 1.0 - endpoints.y;
        let average = f0 + (vec3<f32>(1.0) - f0) * BRDF_MULTI_SCATTER_FACTOR;
        let multiple = single * average / max(vec3<f32>(1.0) - average * missing, vec3<f32>(1e-5)) * missing;
        diffuse_weight = mix(vec3<f32>(1.0), vec3<f32>(1.0) - (single + multiple), 1.0 - cloth);
        indirect_fresnel = single + multiple * (1.0 - cloth);
    } else {
        var fallback = env_fresnel(f0, ndotv, roughness);
        if (cloth > 0.0) {
            let cloth_noh = dot(normalize(view_dir + shade_n), view_dir);
            let r2 = max(roughness * roughness, 1e-5);
            let cloth_env = (2.0 + 1.0 / r2) * pow(max(0.0, 1.0 - cloth_noh * cloth_noh), 0.5 / r2) * 0.124999918;
            fallback = mix(fallback, f0 * cloth_env, cloth);
        }
        diffuse_weight = mix(vec3<f32>(1.0), vec3<f32>(1.0) - fallback, 1.0 - cloth);
        indirect_fresnel = fallback;
    }

    // Indirect diffuse (from 6-direction probe) + local parallax IBL / sky specular.
    let indirect_ao = ao * sample_screen_sao(in.clip_pos.xy);
    var indirect = base_diffuse * diffuse_weight * probe.rgb * indirect_ao;
    if (ibl_params.ibl_flags.x > 0.5 || frame.sky_color.w > 0.5) {
        // One IBL path for characters, weapons, knives, gloves and viewmodels (VRF lighting.slang:761-805).
        let sqrt_rough = sqrt(roughness);
        let ray = specular_direction(shade_n, view_dir, roughness);
        var radiance = sample_actor_local_ibl(world_pos, ray, sqrt_rough);
        if (ibl_params.ibl_flags.x > 0.5 && box_count > 0u) {
            // VRF lighting.slang:773 + :802: baked luma = the capture along the normal; ratio vs probe irradiance.
            let captured = dot(sample_actor_local_ibl(world_pos, shade_n, 1.0), LUMA_PLAYER_REC709);
            radiance = radiance * env_map_normalization(roughness, captured, probe.rgb);
        }
        let spec_occlusion = compute_specular_ao(ndotv, indirect_ao, roughness);
        indirect = indirect + indirect_fresnel * radiance * spec_occlusion;
    }

    // Direct sun lighting + anisotropic GGX + skin SSS + CSM / viewmodel self-shadow.
    var visibility = probe.a;
    if (is_viewmodel) {
        let geom_ndotl = clamp(dot(geom_n, sun_dir), 0.0, 1.0);
        let world_csm = sample_viewmodel_world_sun_shadow(world_pos, geom_n, in.clip_pos.xy);
        let smoke_occ = evaluate_smoke_sun_occlusion(world_pos);
        let vm_self = sample_viewmodel_sun_shadow(in.vm_sun_clip, geom_ndotl, in.clip_pos.xy, d_vm_dx, d_vm_dy);
        visibility = min(visibility, world_csm) * vm_self * smoke_occ;
    } else {
        visibility = min(visibility, sample_sun_shadow_csm(in.world_pos, geom_n, in.clip_pos.xy));
        visibility = visibility * evaluate_smoke_sun_occlusion(in.world_pos);
    }

    let half_vec = normalize(sun_dir + view_dir);
    let ndoth = clamp(dot(shade_n, half_vec), 0.0, 1.0);
    var dist = ggx_distribution(ndoth, roughness);

    if ((flags & FLAG_HAS_ANISO) != 0u) {
        var orientation = duv_dx.x * duv_dy.y - duv_dx.y * duv_dy.x;
        var tang = dp_dx * duv_dy.y - dp_dy * duv_dx.y;
        if ((flags & FLAG_HAS_SPHERICAL_ANISO) != 0u) {
            let sph = select(in.spherical_tangent, (frame.viewmodel_to_world * vec4<f32>(in.spherical_tangent, 0.0)).xyz, is_viewmodel);
            if (dot(sph, sph) > 1e-10) {
                tang = sph;
                orientation = 1.0;
            }
        }
        let bitang_raw = cross(geom_n, tang);
        let ortho_t = cross(bitang_raw, shade_n) * sign(orientation);
        let alpha_xy = max(roughness_axes * roughness_axes, vec2<f32>(1e-4));
        if (dot(ortho_t, ortho_t) >= 1e-10 && orientation != 0.0) {
            let t_u = normalize(ortho_t);
            let b_u = cross(shade_n, t_u);
            let h_loc = vec3<f32>(
                dot(half_vec, t_u) / alpha_xy.x,
                dot(half_vec, b_u) / alpha_xy.y,
                dot(half_vec, shade_n),
            );
            let d_aniso = dot(h_loc, h_loc);
            dist = 1.0 / max(d_aniso * d_aniso * alpha_xy.x * alpha_xy.y, 1e-4);
        }
    }

    var diffuse_sun = vec3<f32>(ndotl);
    if ((flags & FLAG_HAS_SKIN_SSS) != 0u) {
        let curv_raw = sqrt((dot(dn_dx, dn_dx) + dot(dn_dy, dn_dy)) / max(dot(dp_dx, dp_dx) + dot(dp_dy, dp_dy), 1e-10));
        let curvature = clamp((curv_raw * mat.skin_params.w - 0.0254) / (2.54 - 0.0254), 0.0, 1.0);
        // Official csgo_character SSS combo (w9c1_csgo_character_sss_vrf.vfx:900-913): the soft
        // normal `_16113` is the tangent-space normal-map normal (TBN * decoded g_tNormal, :426,
        // :902), not the interpolated vertex normal; falloff U = dot(_16113, L) * 0.5 + 0.5;
        // per-channel s = soft + saturate(1 - dot(_16113, L))^2 * (1 - soft);
        // d = saturate(dot(normalize(mix(N, _16113, s)), L)); sss = saturate(d + falloff*0.5 - 0.25);
        // diffuse = mix(NdotL, sss, g_tSssMask.y). Curvature V (:901) = per-vertex curvature
        // * g_flCurvatureScale * 0.39767775 - 0.01010101 == (x - 0.0254) / (2.54 - 0.0254).
        let sss_n = shade_n;
        let soft_nol = dot(sss_n, sun_dir);
        let scatter = clamp(1.0 - soft_nol, 0.0, 1.0);
        let softness = mix(mat.skin_params.xyz, vec3<f32>(1.0), scatter * scatter);
        let diff_r = max(0.0, dot(normalize(mix(shade_n, sss_n, softness.x)), sun_dir));
        let diff_g = max(0.0, dot(normalize(mix(shade_n, sss_n, softness.y)), sun_dir));
        let diff_b = max(0.0, dot(normalize(mix(shade_n, sss_n, softness.z)), sun_dir));
        let warp_uv = vec2<f32>(soft_nol * 0.5 + 0.5, curvature);
        let falloff = textureSampleLevel(tex_skin_falloff, samp_clamp, warp_uv, 0.0).rgb;
        let sss_diff = clamp(vec3<f32>(diff_r, diff_g, diff_b) + falloff * 0.5 - vec3<f32>(0.25), vec3<f32>(0.0), vec3<f32>(1.0));
        diffuse_sun = mix(vec3<f32>(ndotl), sss_diff, skin_mask);
    }

    var direct = vec3<f32>(0.0);
    if (visibility > 0.0) {
        let fresnel = fresnel_schlick(f0, clamp(dot(view_dir, half_vec), 0.0, 1.0));
        var ndf_vis = dist * ggx_visibility(ndotl, ndotv, max(roughness_axes.x, roughness_axes.y));
        if (cloth > 0.0) {
            ndf_vis = mix(ndf_vis, direct_cloth_lobe(ndoth, ndotl, ndotv, dot(roughness_axes, vec2<f32>(0.5))), cloth);
        }
        let sun_energy = frame.sun_color.rgb * visibility;
        // VRF pbr.slang:461-479 CalculateShading + :297 SpecularLighting: diffuse = NoL * light (no 1 - F),
        // specular = NdfVis * NoL * F * light, identical for csgo_character and csgo_weapon (both call
        // DefaultSurfaceOptions/RenderSurface). Direct-AO weights (lighting.slang:969-982) are not in vrf_ref.
        direct = (base_diffuse * diffuse_sun + fresnel * ndf_vis * ndotl) * sun_energy;
    }

    // Agent hair cards: shifted-tangent Kajiya-Kay primary (light-coloured) and secondary
    // (albedo-tinted) highlights along the strand (card bitangent) direction.
    if ((flags & FLAG_IS_HAIR) != 0u && visibility > 0.0) {
        let strand = normalize(cross(shade_n, frame_t) * tangent_sign + vec3<f32>(1e-5, 0.0, 0.0));
        let gloss = max(mat.material_extras.w, 1.0);
        let primary = kajiya_kay_strand(strand, shade_n, half_vec, mat.material_extras.y, gloss);
        let secondary = kajiya_kay_strand(strand, shade_n, half_vec, mat.material_extras.z, gloss * 0.25);
        let wrap = clamp(dot(shade_n, sun_dir) * 0.75 + 0.25, 0.0, 1.0);
        let hair_spec = ((f0 + vec3<f32>(0.08)) * primary + albedo * secondary * 0.35) * wrap;
        direct += hair_spec * frame.sun_color.rgb * visibility * ao;
    }

    // Dynamic point lights + baked local lights at `worldPosition` (viewmodel: eye + rotated offset).
    let point_spec_weight = 1.0 - clamp(cloth, 0.0, 1.0) * 0.88;
    let dyn_pt = evaluate_dynamic_point_lights_pbr(world_pos, shade_n, view_dir, max(roughness, 0.24), f0, point_spec_weight);
    var dyn_pt_light = dyn_pt.diffuse;
    var dyn_pt_spec = dyn_pt.specular;
    if (is_viewmodel && is_weapon) {
        dyn_pt_light = dyn_pt_light * ao;
        dyn_pt_spec = dyn_pt_spec * ao * 0.45;
    } else if (is_viewmodel) {
        // Arms/gloves are fabric & leather: keep warm diffuse muzzle bounce without metallic glare.
        dyn_pt_spec = dyn_pt_spec * 0.18;
    }
    let local_lighting = eval_actor_local_lights(
        world_pos, shade_n, view_dir, roughness, f0, base_diffuse, select(1.0, ao, is_weapon), !is_viewmodel,
    );
    var outgoing = indirect + direct + base_diffuse * dyn_pt_light + dyn_pt_spec + local_lighting + sticker_self_illum;
    // Self-illum is added to linear HDR radiance before fog, as in the world shader.
    if ((flags & FLAG_HAS_SELF_ILLUM) != 0u) {
        outgoing = outgoing + actor_self_illum(albedo, in.uv);
    }

    if (!is_viewmodel) {
        outgoing = apply_actor_map_fog(outgoing, world_pos, frame.eye_pos.xyz);
    }

    return vec4<f32>(max(outgoing, vec3<f32>(0.0)), out_alpha);
}
