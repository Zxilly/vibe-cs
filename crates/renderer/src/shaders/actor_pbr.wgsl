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
// - StatTrak 6-digit LED counter, ironsight opacity modulation and character distance contrast.

struct ActorPbrFrameUniforms {
    view_proj: mat4x4<f32>,
    viewmodel_to_world: mat4x4<f32>,
    // xyz: world eye pos, w: is_viewmodel (0.0 or 1.0)
    eye_pos: vec4<f32>,
    // xyz: sun dir (world Y-up), w: sun min roughness
    sun_dir: vec4<f32>,
    // rgb: linear sun color, w: unused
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
    // x: pearlescent scale (csgo_weapon), y: g_flHairGlossShift, z: g_flHairGlossRoughnessScale, w: g_flHairTransmission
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
@group(0) @binding(3) var samp_repeat: sampler;
@group(0) @binding(4) var samp_clamp: sampler;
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
@group(2) @binding(20) var samp_eye_mirror: sampler;
@group(2) @binding(21) var samp_sss_mask: sampler;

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
const FLAG_HAS_RIM_MASK: u32 = 8388608u;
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
    @location(8) sss_curvature: vec2<f32>,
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
    @location(8) sss_curvature: f32,
    @location(9) @interpolate(flat) has_sss_curvature: f32,
};

fn decode_hemi_oct_normal(rg: vec2<f32>) -> vec3<f32> {
    let xy = vec2<f32>(rg.x + rg.y - 256.0 / 255.0, rg.y - rg.x);
    // Valve `_18354` (w9c1_csgo_character_sss_vrf.vfx:424-426): normalize(vec3(x, y, (1 - |x|) - |y|)), no z floor.
    let z = (1.0 - abs(xy.x)) - abs(xy.y);
    return normalize(vec3<f32>(xy, z));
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
    let smoothness = clamp(1.0 - alpha, 0.0, 1.0);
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

fn sample_actor_local_ibl(
    world_pos: vec3<f32>, world_refl: vec3<f32>, raw_roughness: f32,
    env_normal: vec3<f32>, ambient_luma: f32,
    native_character_ibl: bool, is_viewmodel: bool,
) -> vec3<f32> {
    let roughness = clamp(raw_roughness, 0.0, 1.0);
    let mip_roughness = select(roughness, sqrt(roughness), native_character_ibl);
    var result = vec3<f32>(0.0);
    var remaining: f32 = 1.0;
    // _16308 / _16311 are seeded at 0.01, independently for both hair IBL samples.
    let initial_weight = 0.00999999977648258209228515625;
    var native_weight = initial_weight;
    var normalization_sh = vec4<f32>(0.0);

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
            let mip_level = mip_roughness * max_mip;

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
                if (native_character_ibl) {
                    // Hair PS :1542-1546 and :1688-1692.
                    let ray = vec3<f32>(dot(row_x, dir), dot(row_y, dir), dot(row_z, dir));
                    // Character PS sid 4 dyn 2 :3706-3718. client.dll RVA 0x126cba
                    // registers r_csgo_viewmodel_envmap_position_bias = 0.8500000238418579.
                    let center = pr.proj_mins_fade1.xyz + (pr.proj_maxs_fade2.xyz - pr.proj_mins_fade1.xyz) * 0.5;
                    let origin = select(q, (q - center) * 0.8500000238418579 + center, is_viewmodel);
                    let exit = max((pr.proj_maxs_fade2.xyz - origin) / ray, (pr.proj_mins_fade1.xyz - origin) / ray);
                    let projected = origin - capture + ray * abs(min(exit.x, min(exit.y, exit.z)));
                    let sample_dir = mix(projected, ray, roughness);
                    corrected = row_x * sample_dir.x + row_y * sample_dir.y + row_z * sample_dir.z;
                } else if (roughness < IBL_PARALLAX_MAX_ROUGHNESS) {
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

                if (native_character_ibl) {
                    let w = (weight * weight) * ((-2.0 * weight) + 3.0) * (1.0 - native_weight);
                    result = result + tile_col * w;
                    normalization_sh = normalization_sh + pr.normalization * w;
                    native_weight = native_weight + w;
                    if (native_weight > 0.9900000095367431640625) { break; }
                    continue;
                }
                result = result + tile_col * (remaining * weight);
                remaining = remaining * (1.0 - weight);
                samples = samples + 1u;
                if (samples >= IBL_MAX_SAMPLES || remaining < IBL_REMAINING_CUTOFF) {
                    break;
                }
            }
        }
    }

    if (native_character_ibl) {
        if (native_weight == initial_weight) {
            return vec3<f32>(0.0);
        }
        let radiance = result / native_weight;
        // _13144 / _16308 (or _13148 / _16311), then the corresponding normal in :1771.
        if (normalization_sh.w > 0.0) {
            let captured_luma = max(dot(vec4<f32>(world_to_source(env_normal), 1.0), normalization_sh / native_weight), 1e-5);
            // Installed scenesystem.dll (`r_directional_lightmaps = 1`): linear ramp from 32.0 at r = 0.0
            // to 1.0 at r = 0.1 (`slope = (32 - 1) / (0 - 0.1) = -310`, `intercept = 32 - slope * 0 = 32`),
            // preventing dark reflection probes from over-amplifying smooth character lenses/visors.
            let norm_cap = max(roughness * -310.0 + 32.0, 1.0);
            return radiance * min(ambient_luma / captured_luma, norm_cap);
        }
        return radiance;
    }
    if (remaining > 0.0) {
        let sky_max_lod = select(5.0, ibl_params.ibl_flags.w, ibl_params.ibl_flags.w > 0.0);
        result = result + sample_actor_sky_env(world_refl, mip_roughness * sky_max_lod) * remaining;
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

// Character PS sid 4 dyn 2 :2866-2872, :2949-2960, :3768-3769.
fn character_probe_normal(shade_n: vec3<f32>, geom_n: vec3<f32>, softness: f32, skin_mask: f32) -> vec3<f32> {
    return normalize(mix(shade_n, geom_n, softness * skin_mask));
}

fn sample_probe_face(uvw: vec3<f32>, offset: vec3<f32>) -> vec3<f32> {
    return textureSampleLevel(probe_cube, probe_sampler, uvw + offset, 0.0).rgb;
}

fn probe_axis_irradiance(pos: vec3<f32>, neg: vec3<f32>, axis: vec3<f32>) -> vec3<f32> {
    // Each output channel selects the signed face and squared direction for its own normal.
    return select(pos, neg, axis < vec3<f32>(0.0)) * (axis * axis);
}

// One probe box's 6-direction irradiance and baked sun visibility.
fn sample_actor_probe_box(b: ProbeBoxGpu, box_uv: vec3<f32>, normals: mat3x3<f32>) -> vec4<f32> {
    let size = b.dimensions.xyz;
    let texel = b.atlas_offset.xyz + clamp(box_uv * size, vec3<f32>(0.5), max(size - vec3<f32>(0.5), vec3<f32>(0.5)));
    let face_size = max(probe_params.face_size_and_count.xyz, vec3<f32>(1.0));
    let inv_cube = vec3<f32>(1.0) / (face_size * vec3<f32>(3.0, 2.0, 1.0));
    let uvw = texel * inv_cube;
    let nx = normals[0];
    let ny = normals[1];
    let nz = normals[2];
    let px = sample_probe_face(uvw, vec3<f32>(0.0));
    let py = sample_probe_face(uvw, vec3<f32>(1.0 / 3.0, 0.0, 0.0));
    let pz = sample_probe_face(uvw, vec3<f32>(2.0 / 3.0, 0.0, 0.0));
    let mx = sample_probe_face(uvw, vec3<f32>(0.0, 0.5, 0.0));
    let my = sample_probe_face(uvw, vec3<f32>(1.0 / 3.0, 0.5, 0.0));
    let mz = sample_probe_face(uvw, vec3<f32>(2.0 / 3.0, 0.5, 0.0));
    let sun = textureSampleLevel(probe_sun, probe_sampler, texel / face_size, 0.0).r;
    let irradiance = probe_axis_irradiance(px, mx, nx)
        + probe_axis_irradiance(py, my, ny)
        + probe_axis_irradiance(pz, mz, nz);
    return vec4<f32>(max(irradiance, vec3<f32>(0.0)), sun);
}

// Official CS2 `csgo_character` PS (49d7b58f sid 4 dyn 2, w10g2_character_vrf.vfx:2832-2856):
// Per-axis linear distance to nearest box face divided by `edge_fade_dists` (packed in
// `extents.w`, `atlas_offset.w`, `dimensions.w`), taking the MIN across all six faces followed
// by cubic Hermite smoothstep `edge^2 * (3 - 2*edge)`.
fn actor_probe_box_fade(b: ProbeBoxGpu, q: vec3<f32>) -> f32 {
    let fade = vec3<f32>(b.extents.w, b.atlas_offset.w, b.dimensions.w);
    let inside = max(min(q, vec3<f32>(1.0) - q), vec3<f32>(0.0)) * b.extents.xyz;
    let w = select(min(inside / max(fade, vec3<f32>(1e-6)), vec3<f32>(1.0)), vec3<f32>(1.0), fade <= vec3<f32>(0.0));
    let edge = min(w.x, min(w.y, w.z));
    return (edge * edge) * ((-2.0 * edge) + 3.0);
}

// Residual 6-axis ambient basis (`w10g2_character_vrf.vfx:2924-2939`) evaluated along the
// Source Z-up per-channel normals when accumulated probe coverage is below 0.99.
fn residual_ambient_basis(source_normals: mat3x3<f32>) -> vec3<f32> {
    let sky = frame.sky_color.rgb;
    let ground = frame.ground_color.rgb;
    let horizon = (sky + ground) * 0.5;
    let irradiance = probe_axis_irradiance(horizon, horizon, source_normals[0])
        + probe_axis_irradiance(horizon, horizon, source_normals[1])
        + probe_axis_irradiance(sky, ground, source_normals[2]);
    return max(irradiance, vec3<f32>(0.0));
}

fn evaluate_actor_probe(world_pos: vec3<f32>, world_normal: vec3<f32>, normals: mat3x3<f32>) -> vec4<f32> {
    let source_normals = transpose(mat3x3<f32>(
        world_to_source(normals[0]), world_to_source(normals[1]), world_to_source(normals[2]),
    ));
    let box_count = u32(probe_params.face_size_and_count.w + 0.5);
    if (box_count > 0u) {
        // The character PS uses _10021 directly for volume bounds and atlas coordinates.
        let p = vec4<f32>(world_to_source(world_pos), 1.0);
        // Official CS2 volume accumulation (`w10g2_character_vrf.vfx:2856-2939`):
        // Each containing volume takes `smoothstep(edge) * (1 - acc_weight)`, breaking once
        // `acc_weight > 0.99000001`. Any remaining weight `< 0.99` blends with the 6-axis
        // residual ambient basis instead of snapping onto the last volume.
        var acc = vec4<f32>(0.0);
        var acc_weight: f32 = 0.0;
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
                let fade_w = actor_probe_box_fade(b, q);
                if (fade_w == 0.0) {
                    continue;
                }
                let s = sample_actor_probe_box(b, q, source_normals);
                let share = fade_w * (1.0 - acc_weight);
                acc = acc + s * share;
                acc_weight = acc_weight + share;
                holders = holders + 1u;
                if (acc_weight > 0.99000001 || holders >= ACTOR_PROBE_MAX_BLEND) {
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
            if (acc_weight < 0.99000001) {
                let rem = 1.0 - acc_weight;
                let residual = vec4<f32>(residual_ambient_basis(source_normals), 1.0);
                return acc + residual * rem;
            }
            return acc / acc_weight;
        }
        return sample_actor_probe_box(probe_boxes[selected], box_uv, source_normals);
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

// Six probe faces reduced to the third-person rim gradient `_15330` (w10g2_character_vrf.vfx:2015):
// (lum(-X) - lum(+X), lum(-Y) - lum(+Y), lum(+Z) - lum(-Z)) in Source axes. Linear in the faces, so the
// volume blend, the 0.99 break and the residual basis carry over from `evaluate_actor_probe`.
fn probe_face_gradient(pos: vec3<f32>, neg: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(neg.x - pos.x, neg.y - pos.y, pos.z - neg.z);
}

fn sample_actor_probe_box_gradient(b: ProbeBoxGpu, box_uv: vec3<f32>) -> vec3<f32> {
    let size = b.dimensions.xyz;
    let texel = b.atlas_offset.xyz + clamp(box_uv * size, vec3<f32>(0.5), max(size - vec3<f32>(0.5), vec3<f32>(0.5)));
    let face_size = max(probe_params.face_size_and_count.xyz, vec3<f32>(1.0));
    let inv_cube = vec3<f32>(1.0) / (face_size * vec3<f32>(3.0, 2.0, 1.0));
    let uvw = texel * inv_cube;
    let pos = vec3<f32>(
        dot(sample_probe_face(uvw, vec3<f32>(0.0)), LUMA_REC709),
        dot(sample_probe_face(uvw, vec3<f32>(1.0 / 3.0, 0.0, 0.0)), LUMA_REC709),
        dot(sample_probe_face(uvw, vec3<f32>(2.0 / 3.0, 0.0, 0.0)), LUMA_REC709),
    );
    let neg = vec3<f32>(
        dot(sample_probe_face(uvw, vec3<f32>(0.0, 0.5, 0.0)), LUMA_REC709),
        dot(sample_probe_face(uvw, vec3<f32>(1.0 / 3.0, 0.5, 0.0)), LUMA_REC709),
        dot(sample_probe_face(uvw, vec3<f32>(2.0 / 3.0, 0.5, 0.0)), LUMA_REC709),
    );
    return probe_face_gradient(pos, neg);
}

fn evaluate_actor_probe_gradient(world_pos: vec3<f32>) -> vec3<f32> {
    let box_count = u32(probe_params.face_size_and_count.w + 0.5);
    if (box_count == 0u) {
        return vec3<f32>(0.0);
    }
    let p = vec4<f32>(world_to_source(world_pos), 1.0);
    var acc = vec3<f32>(0.0);
    var acc_weight: f32 = 0.0;
    var holders: u32 = 0u;
    var selected: u32 = 0u;
    var box_uv: vec3<f32> = vec3<f32>(0.5);
    var nearest: f32 = 1e30;
    let max_iter = min(box_count, 512u);
    for (var i: u32 = 0u; i < max_iter; i = i + 1u) {
        let b = probe_boxes[i];
        let q = vec3<f32>(dot(p, b.axis_row0), dot(p, b.axis_row1), dot(p, b.axis_row2));
        let outside_uv = q - clamp(q, vec3<f32>(0.0), vec3<f32>(1.0));
        if (all(outside_uv == vec3<f32>(0.0))) {
            let fade_w = actor_probe_box_fade(b, q);
            if (fade_w == 0.0) {
                continue;
            }
            let share = fade_w * (1.0 - acc_weight);
            acc = acc + sample_actor_probe_box_gradient(b, q) * share;
            acc_weight = acc_weight + share;
            holders = holders + 1u;
            if (acc_weight > 0.99000001 || holders >= ACTOR_PROBE_MAX_BLEND) {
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
        if (acc_weight < 0.99000001) {
            // `residual_ambient_basis` faces: horizon on +-X/+-Y, sky on +Z, ground on -Z.
            let horizon = dot((frame.sky_color.rgb + frame.ground_color.rgb) * 0.5, LUMA_REC709);
            let residual = probe_face_gradient(
                vec3<f32>(horizon, horizon, dot(frame.sky_color.rgb, LUMA_REC709)),
                vec3<f32>(horizon, horizon, dot(frame.ground_color.rgb, LUMA_REC709)),
            );
            return acc + residual * (1.0 - acc_weight);
        }
        return acc / acc_weight;
    }
    return sample_actor_probe_box_gradient(probe_boxes[selected], box_uv);
}

// Third-person probe rim, lobe B of `_10306` (w10g2_character_vrf.vfx:2014-2025):
// `_13159 * pow(1 - dot(normalize(N + V), N)^2, 2.170139) / (G + V' - G * V') * 0.7925341 * G` with
// V' = saturate(max(0, N.V) + 0.001) and G = max(0, N . normalize(_15330)), +Z when the gradient is zero.
// `irradiance` is the probe irradiance along the unsoftened shading normal; N, V and the gradient share axes.
fn csgo_character_probe_rim(irradiance: vec3<f32>, n: vec3<f32>, v: vec3<f32>, gradient: vec3<f32>) -> vec3<f32> {
    let nh = dot(normalize(n + v), n);
    let grazing = max(1.0 - nh * nh, 0.0);
    let nv = clamp(max(0.0, dot(v, n)) + 0.001, 0.0, 1.0);
    let dir = select(gradient, vec3<f32>(0.0, 0.0, 1.0), length(gradient) == 0.0);
    let g = max(0.0, dot(n, normalize(dir)));
    return irradiance * (((pow(grazing, 2.170138835906982421875) / ((g + nv) - (g * nv))) * 0.7925341129302978515625) * g);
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

struct CharacterHair {
    enabled: bool,
    t: vec3<f32>,
    b: vec3<f32>,
    axes: vec2<f32>,
    f0: vec3<f32>,
    transmission: f32,
};

// Shared by sun _24975 and local lights _6670 (hair PS :929-984, :1300-1355).
fn csgo_character_hair_specular(
    hair: CharacterHair, n: vec3<f32>, v: vec3<f32>, l: vec3<f32>,
    min_roughness: f32, f0: vec3<f32>, cloth: f32,
) -> vec3<f32> {
    let h = normalize(l + v);
    let ndotl = max(0.0, dot(n, l));
    let ndotv = max(0.0, dot(n, v));
    let ndoth = dot(h, n);
    let hdot = vec3<f32>(dot(h, hair.t), dot(h, hair.b), ndoth);
    let axes = max(hair.axes, vec2<f32>(min_roughness));
    let regular_ndf_vis = csgo_character_hair_ndf_vis(hdot, axes, ndotl, ndotv);
    var regular_lobe = regular_ndf_vis;
    if (cloth > 0.0) {
        regular_lobe = mix(regular_ndf_vis,
            direct_cloth_lobe(ndoth, ndotl, ndotv, dot(axes, vec2<f32>(0.5))), cloth);
    }
    let edge = 1.0 - max(0.0, dot(l, h));
    let regular_fresnel = f0 + (vec3<f32>(1.0) - f0) * pow(max(9.9999999747524270787835121154785e-07, edge), 5.0);

    let ratio = hair.axes / hair.axes.yx;
    var shifted_hdot = hdot;
    if (step(ratio.y, ratio.x) != 0.0) {
        shifted_hdot.y = dot(h, normalize((hair.b + n * mat.material_extras.y) + vec3<f32>(9.9999997473787516355514526367188e-06)));
    } else {
        shifted_hdot.x = dot(h, normalize((hair.t + n * mat.material_extras.y) + vec3<f32>(9.9999997473787516355514526367188e-06)));
    }
    let shifted_axes = clamp(axes * mat.material_extras.z, vec2<f32>(0.0), vec2<f32>(1.0));
    let shifted_ndf_vis = csgo_character_hair_ndf_vis(shifted_hdot, shifted_axes, ndotl, ndotv);
    let shifted_fresnel = hair.f0 + (vec3<f32>(1.0) - hair.f0) * pow(edge, 5.0);
    return mix(regular_fresnel * regular_lobe, shifted_fresnel * shifted_ndf_vis,
        vec3<f32>(hair.transmission)) * ndotl;
}

fn csgo_character_hair_ndf_vis(hdot: vec3<f32>, r: vec2<f32>, ndotl: f32, ndotv: f32) -> f32 {
    let a = r * r;
    let hv = hdot / vec3<f32>(a, 1.0);
    let d = dot(hv, hv);
    let k1 = max(r.x, r.y) + 1.0;
    let k = k1 * (k1 * 0.125);
    let ik = 1.0 - k;
    return 1.0 / ((d * ((d * a.x) * a.y)) * ((4.0 * ((ndotl * ik) + k)) * ((ndotv * ik) + k)));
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

// Official csgo_character / csgo_weapon PS env composite (w9c1_csgo_character_vrf.vfx:2347,
// w9c1_csgo_weapon_vrf.vfx:2256):
//   env/acc * min(dot(ambientSH(N), (0.2125, 0.7154, 0.0721)) / dot(vec4(N, 1), normSH/acc),
//                 max(_17751 * PVL._m4.x + PVL._m4.y, 1.0)) * (E + Ems) * occ
// with `_17751 = dot(roughness.xy, vec2(0.5))` (character vfx:2147). The engine stand-ins are the probe
// irradiance (ambientSH) and the atlas capture along N (normSH/acc). PVL._m4.xy
// supplies the same per-view roughness ramp as world surfaces.

fn env_map_normalization(roughness: f32, baked_luma: f32, irradiance: vec3<f32>) -> f32 {
    if (baked_luma <= 0.0) {
        return 1.0;
    }
    let cap = csgo_env_normalization_cap(roughness);
    return min(dot(irradiance, LUMA_REC709) / baked_luma, cap);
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

// Official csgo_character S_SUBSURFACE_SCATTERING=1 diffuse, identical for the sun `_10161`
// (w9c1_csgo_character_sss_vrf.vfx:903-913) and every local light `_16563` (:1250-1253):
//   nol = max(0, dot(_17119, L)); d = dot(_16113, L); s = saturate(1 - d)^2;
//   c = saturate(dot(normalize(mix(_17119, _16113, soft.c + s * (1 - soft.c))), L)) per channel;
//   sss = saturate(c + (g_tDiffuseFalloff(d * 0.5 + 0.5, _7515).rgb * 0.5 - 0.25));
//   result = mix(nol, sss, g_tSssMask.y).
fn csgo_character_sss_diffuse(n: vec3<f32>, soft_n: vec3<f32>, l: vec3<f32>, curvature: f32, mask: f32) -> vec3<f32> {
    let nol = max(0.0, dot(n, l));
    let soft_nol = dot(soft_n, l);
    let sat = clamp(vec3<f32>(1.0) - vec3<f32>(soft_nol), vec3<f32>(0.0), vec3<f32>(1.0));
    let sat2 = sat * sat;
    let soft = mat.skin_params.xyz;
    let s = soft + sat2 * (vec3<f32>(1.0) - soft);
    let c = vec3<f32>(
        clamp(dot(normalize(mix(n, soft_n, vec3<f32>(s.x))), l), 0.0, 1.0),
        clamp(dot(normalize(mix(n, soft_n, vec3<f32>(s.y))), l), 0.0, 1.0),
        clamp(dot(normalize(mix(n, soft_n, vec3<f32>(s.z))), l), 0.0, 1.0),
    );
    let falloff = textureSampleLevel(tex_skin_falloff, samp_clamp, vec2<f32>(soft_nol * 0.5 + 0.5, curvature), 0.0).rgb;
    let sss = clamp(c + (falloff * 0.5 - vec3<f32>(0.25)), vec3<f32>(0.0), vec3<f32>(1.0));
    return mix(vec3<f32>(nol), sss, vec3<f32>(mask));
}

// Character PS sid 4 dyn 2 :3222-3235 and :3558-3563.
// DXBC cb4[2].w is set from r_csgo_microshadowing at client.dll RVA 0x12030a3.
// The default is enabled (RVA 0x124824). Apply the authored AO to sun and local horizons.
fn csgo_character_horizon_term(n: vec3<f32>, l: vec3<f32>, ao: f32) -> f32 {
    return smoothstep(0.0, 1.0, clamp(dot(n, l) / sqrt(max(1.0 - ao, 9.9999997473787516355514526367188e-06)), 0.0, 1.0));
}

// Valve `_6616 > 0` wet-skin branch (sun :915-920, local :1255-1260). `_6616 = saturate(_12053 * 2)` and
// `_12053 = _13136 * _16305` exist only when `_12497 = saturate(_21709 + g_flRainExposureToSkyWetness) * 1.1 * PVC._m14 > 0`
// (:330-331, :492-505); otherwise `_6616 = 0` (:509). `_15460` = wet normal, or `_17119` when dry (:900, :685).
//   d = dot(_15460, L); w = saturate(_6616);
//   out = mix(sss, vec3(((0.5 + nol * 0.5) + pow(1 - saturate(d), 4)) * saturate((d + 0.2) * 4)
//             * saturate(mix(dot(mix(_17119, _15460, 10), L), 1, w))), w).
fn csgo_character_wet_skin_diffuse(sss: vec3<f32>, n: vec3<f32>, wet_n: vec3<f32>, l: vec3<f32>, wet: f32) -> vec3<f32> {
    if (!(wet > 0.0)) {
        return sss;
    }
    let nol = max(0.0, dot(n, l));
    let d = dot(wet_n, l);
    let w = clamp(wet, 0.0, 1.0);
    let rim = ((0.5 + nol * 0.5) + pow(1.0 - clamp(d, 0.0, 1.0), 4.0)) * clamp((d + 0.20000000298023223876953125) * 4.0, 0.0, 1.0);
    let wrap = clamp(mix(dot(mix(n, wet_n, vec3<f32>(10.0)), l), 1.0, w), 0.0, 1.0);
    return mix(sss, vec3<f32>(rim * wrap), vec3<f32>(w));
}

// `_12053 = _13136 * _16305` needs the PVC._m11 rain-ripple texture and `_12497` rain exposure (:332-370); those
// are not traced into Vibe's actor inputs (the `wet_weather`/`wet_extra` uniforms do not map 1:1), so `_6616`
// stays at Valve's dry value 0 (:509) and `_15460 = _17119`.
const CSGO_CHARACTER_WET_6616: f32 = 0.0;

// `evaluateBakedLocalLights`: returns base_diffuse * diffuse + specular * spec_scale.
// Third-person actors also sample the local shadow atlas for grounded indoor lamp shading.
// Baked local lights split into diffuse `_15670` and specular `_13212` (w9c1_csgo_character_vrf.vfx
// :1265-1302): the specular half joins `_16324`, which receives the `_10288 * _13436` composition tail
// (character :2319, :2336-2342; weapon w9c1_csgo_weapon_vrf.vfx:2251) at the call site.
struct ActorLocalLighting {
    diffuse: vec3<f32>,
    spec: vec3<f32>,
}

fn eval_actor_local_lights(
    world_pos: vec3<f32>,
    normal: vec3<f32>,
    view_dir: vec3<f32>,
    roughness: f32,
    f0: vec3<f32>,
    base_diffuse: vec3<f32>,
    use_local_shadows: bool,
    sss_n: vec3<f32>,
    skin_curvature: f32,
    skin_mask: f32,
    has_sss: bool,
    surface_ao: f32,
    is_character: bool,
    hair: CharacterHair,
    cloth: f32,
) -> ActorLocalLighting {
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
        // Valve's local-light loop only breaks on a zero light colour (:1196-1201); the SSS diffuse
        // `_16563` (:1253) is non-zero past the terminator, so only non-SSS lights early-out here.
        if (ndotl <= 0.0 && !has_sss) { continue; }
        var vis: f32 = 1.0;
        if (use_local_shadows) {
            let orig_light_idx = i32(round(lt.weight_pad.z));
            if (orig_light_idx >= 0) {
                vis = sample_local_shadow_atlas(orig_light_idx, world_pos, normal);
            }
        }
        if (vis <= 0.0) { continue; }
        // `_22997` horizon term (:1291-1297) scales both `_9982` (spec) and `_22798` (diffuse).
        let horizon = select(1.0, csgo_character_horizon_term(normal, light_dir, surface_ao), is_character);
        let rad = lt.color_shadow.rgb * cookie * (atten * weight * vis * horizon);
        if ((gates & 1) != 0) {
            var light_diffuse = vec3<f32>(ndotl);
            if (has_sss) {
                // `_16563` (:1250-1253) then the `_6616` wet branch `_18224` (:1255-1260).
                light_diffuse = csgo_character_wet_skin_diffuse(
                    csgo_character_sss_diffuse(normal, sss_n, light_dir, skin_curvature, skin_mask),
                    normal, normal, light_dir, CSGO_CHARACTER_WET_6616,
                );
            }
            total_diffuse = total_diffuse + rad * light_diffuse;
        }
        if ((gates & 2) != 0 && ndotl > 0.0) {
            if (hair.enabled) {
                total_specular += rad * csgo_character_hair_specular(
                    hair, normal, view_dir, light_dir, lt.cone_rough.w, f0, cloth,
                );
                continue;
            }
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
    return ActorLocalLighting(base_diffuse * total_diffuse, total_specular);
}

fn actor_fog_height_amount(h_band: vec3<f32>, altitude: f32) -> f32 {
    if (h_band.z <= 0.0) { return 1.0; }
    let base = max(h_band.x + h_band.y * altitude, 0.0);
    return clamp(pow(base, max(h_band.z, 1e-5)), 0.0, 1.0);
}

// `applyMapFog`: gradient + height-attenuated cubemap fog, world actors only.
// Transient combat lights use the same hair BRDF with the shared point-light radiance.
fn evaluate_hair_point_lights(
    world_pos: vec3<f32>, n: vec3<f32>, view_dir: vec3<f32>, hair: CharacterHair, f0: vec3<f32>, cloth: f32,
) -> DynamicPointLightOutput {
    let count = min(u32(shadow_u.sun_crossfade_counts.z + 0.5), 4u);
    var result = DynamicPointLightOutput(vec3<f32>(0.0), vec3<f32>(0.0));
    for (var i = 0u; i < count; i += 1u) {
        let point = sample_dynamic_point_light(i, world_pos, n);
        if (point.ndotl > 0.0) {
            result.diffuse += point.radiance * point.ndotl;
            result.specular += point.radiance * csgo_character_hair_specular(
                hair, n, view_dir, point.direction, 0.0, f0, cloth,
            );
        }
    }
    return result;
}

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
        let ang = mat.spherical_aniso.w;
        var proj: vec3<f32>;
        if ((mat.flags.x & FLAG_IS_HAIR) != 0u) {
            // csgo_character VS sid 47: author normal and tangent are in model space.
            let spherical = cross(mat.spherical_aniso.xyz, in.normal);
            proj = select(spherical, in.tangent.xyz, length(spherical) == 0.0);
            if (ang != 0.0) {
                proj = mix(mix(cross(in.normal, proj), proj, max(0.0, ang)), -proj, max(0.0, -ang));
            }
        } else {
            proj = cross(mat.spherical_aniso.xyz, in.smooth_normal);
            if (ang != 0.0) {
                proj = mix(cross(proj, in.smooth_normal), proj * sign(ang), abs(ang));
            }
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
    out.sss_curvature = in.sss_curvature.x;
    out.has_sss_curvature = in.sss_curvature.y;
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
    // S_USE_PER_VERTEX_CURVATURE=0 curvature (w10d1b_char_sss_nocurv_ps_vrf.vfx:403-405):
    // `_10476 = length(fwidth(input_3.xyz)) / length(fwidth(input_2.xyz))`, input_3 = interpolated VS
    // world normal (no front-face flip), input_2 = camera-relative world position.
    let derivative_curvature = length(fwidth(raw_n)) / length(fwidth(raw_actor_pos));
    let sss_curvature_raw = select(derivative_curvature, in.sss_curvature, in.has_sss_curvature != 0.0);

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
    // Valve `_16113` (w9c1_csgo_character_sss_vrf.vfx:902) without a tangent frame: input_3 (unflipped).
    var sss_n = select(-geom_n, geom_n, front_facing);
    var roughness: f32 = 0.75;
    var metalness: f32 = select(mat.surface_params.y, clamp(base_tex.a, 0.0, 1.0), metal_from_alpha);
    var ao: f32 = 1.0;
    var cloth: f32 = 0.0;
    var sticker_cov: f32 = 0.0;
    let is_weapon = (flags & FLAG_IS_WEAPON) != 0u;
    let is_hair = (flags & FLAG_IS_HAIR) != 0u;

    if ((flags & FLAG_HAS_AO) != 0u && (flags & FLAG_PACKED_SURFACE) == 0u) {
        let ao_s = textureSampleBias(tex_ao, samp_repeat, in.uv, frame.mip_bias);
        // Valve `_19068 = texture(g_tAmbientOcclusion)`, `_17476 = _19068.x` (vfx:407-408): raw sample, no floor.
        ao = select_channel(ao_s, mat.flags.y);
    }
    if ((flags & FLAG_HAS_RM) != 0u) {
        let rm = textureSampleBias(tex_rm, samp_repeat, in.uv, frame.mip_bias);
        roughness = rm.r;
        if (!metal_from_alpha) {
            metalness = mix(mat.metal_and_opacity.x, mat.metal_and_opacity.y, rm.g);
        }
        if ((flags & FLAG_PACKED_SURFACE) != 0u) {
            ao = rm.b;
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
            // Official csgo_character PS (w9c1_csgo_character_sss_vrf.vfx:426, :445-467): Valve decodes
            // nm = (r+g-1.0039216, r-g, ...) and negates nm.y only when `!_24327` (front face), with
            // `_12631` = backface-flipped vertex normal and `_7424` = cross(_12631, T) * sign(T.w).
            // `decode_hemi_oct_normal` returns y = g - r = -nm.y, so front faces use `ts_n.y` and
            // back faces re-negate it (`_15878`).
            let shade_ty = select(-ts_n.y, ts_n.y, front_facing);
            shade_n = normalize(frame_t * ts_n.x + frame_b * shade_ty + geom_n * ts_n.z);
            // `_16113` (:902): the SSS soft normal never applies the y flip and uses the unflipped
            // vertex normal `input_3`: T * nm.x + _7424 * nm.y + input_3 * nm.z.
            sss_n = normalize(frame_t * ts_n.x - frame_b * ts_n.y + select(-geom_n, geom_n, front_facing) * ts_n.z);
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
                let spec_uv = vec2<f32>(base_spec_uv.x + dot(view_dir, shade_n) + dot(view_dir, sun_dir), base_spec_uv.y);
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

    var eye_cov = 0.0;
    var eye_iris = vec3<f32>(0.0);
    // Raytraced character eyeballs.
    if ((flags & FLAG_HAS_EYEBALLS) != 0u) {
        // `_19148 = texture(g_tEyeMask1, g_sAniso, uv, -0.5).x` (w10d1b_char_eyeballs_vrf.vfx:538-539).
        let eye_mask = textureSampleBias(tex_eye_mask, samp_repeat, in.uv, -0.5).r;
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
        let disc = (proj * proj) - (dot(eye_off, eye_off) - (eye_r * eye_r));
        let hit_t = proj - sqrt(max(disc, 0.0));
        // csgo_character S_EYEBALLS=1 PS (w10d1b_char_eyeballs_vrf.vfx:545-597; same maths in csgo_eyeball
        // w10d1b_eyeball_vrf.vfx:241-300): camera-ray sphere hit, no refraction. Evaluated in uniform control
        // flow (dFdx / implicit LOD) and gated by `eye_hit` = Valve's `_19148 > 0 && _23381 > 0`.
        let eye_hit = eye_mask > 0.0 && disc > 0.0 && hit_t > 0.0;
        let sphere_n = normalize(eye_off - view_dir * hit_t);
        let eye_right = normalize(cross(eye_up, eye_fwd));
        let iris_raw = vec2<f32>(dot(sphere_n, eye_right), dot(sphere_n, -eye_up));
        let iris_len = length(iris_raw);
        let iris = mix(iris_raw * (2.0 - mat.eye_shape.y), iris_raw, vec2<f32>(iris_len));
        let iris_ddx = abs(dpdx(iris.x));
        // g_sEyeMirrorAniso = mirror addressing of `_17328 * 0.5 + 0.5`.
        let iris_uv = iris * 0.5 + vec2<f32>(0.5);
        let eye_tex = textureSampleBias(tex_eye_albedo, samp_eye_mirror, iris_uv, -0.5);
        let eye_k = vec3<f32>(0.57735002040863037109375);
        let hue_cos = cos(mat.eye_shape.w);
        let eye_a = vec3<f32>(eye_tex.a);
        let hue_rgb = mix(
            eye_tex.rgb,
            eye_tex.rgb * hue_cos + cross(eye_k, eye_tex.rgb) * sin(mat.eye_shape.w)
                + eye_k * dot(eye_k, eye_tex.rgb) * (1.0 - hue_cos),
            eye_a,
        );
        let facing = clamp(dot(eye_fwd, sphere_n), 0.0, 1.0);
        let eye_luma = dot(hue_rgb, vec3<f32>(0.2125000059604644775390625, 0.7153999805450439453125, 0.07209999859333038330078125));
        var iris_col = mix(hue_rgb, mix(vec3<f32>(eye_luma), hue_rgb, vec3<f32>(mat.eye_extra.x)), eye_a)
            * smoothstep(mat.eye_shape.z, mat.eye_shape.z + 0.02999999932944774627685546875, iris_len) * facing;
        if (iris_ddx > 0.1500000059604644775390625) {
            // Expand the descending smoothstep into its clamped cubic.
            let glint_dist = length(iris - vec2<f32>(mat.eye_shape.z, -mat.eye_shape.z));
            let glint_t = clamp((glint_dist - 0.100000001490116119384765625)
                / (0.07999999821186065673828125 - 0.100000001490116119384765625), 0.0, 1.0);
            let glint = glint_t * glint_t * (3.0 - 2.0 * glint_t);
            iris_col = mix(
                iris_col,
                iris_col * 0.800000011920928955078125 + vec3<f32>(glint),
                vec3<f32>(clamp((length(surface_to_eye) - 100.0) * 0.004999999888241291046142578125, 0.0, 1.0)),
            );
        }
        if (eye_hit) {
            eye_cov = eye_mask * smoothstep(0.100000001490116119384765625, 0.300000011920928955078125, facing);
            eye_iris = iris_col;
            let eye_n = normalize(mix(sphere_n, normalize(sphere_n - eye_fwd * 0.5), eye_a));
            shade_n = normalize(mix(shade_n, eye_n, vec3<f32>(pow(eye_cov, 0.5))));
        }
    }

    // Roughness + Source 2 geometric roughness floor.
    var roughness_axes = vec2<f32>(roughness, roughness);
    if ((flags & FLAG_HAS_ANISO) != 0u) {
        let gloss = textureSampleBias(tex_aniso, samp_repeat, in.uv, frame.mip_bias).rg;
        // The compiled hair gloss texture is read directly as _22872.xy (:427, :516).
        roughness_axes = select(decode_hemi_oct_aniso_roughness(gloss), gloss, is_hair);
    }
    // Eye roughness `_17190 = mix(_17116, vec2(0.1), _4372)` (eyeballs vfx :593), before the geometric floor.
    roughness_axes = mix(roughness_axes, vec2<f32>(0.100000001490116119384765625), vec2<f32>(eye_cov));
    let geom_r = pow(clamp(max(dot(dn_dx, dn_dx), dot(dn_dy, dn_dy)), 0.0, 1.0), 0.333);
    let has_sss = (flags & FLAG_HAS_SKIN_SSS) != 0u;
    let unfloored_axes = roughness_axes;
    // csgo_character SSS PS uses only the derivative floor (_11004) and
    // takes the mean (_17751) directly for the IBL roughness.
    let shader_roughness = is_hair || has_sss;
    roughness_axes = max(roughness_axes, vec2<f32>(select(max(geom_r, 0.04), geom_r, shader_roughness)));
    let mean_roughness = dot(roughness_axes, vec2<f32>(0.5));
    roughness = select(clamp(mean_roughness, 0.04, 0.98), mean_roughness, shader_roughness);

    // csgo_character PS static 4 dyn 2: _9642 / _10021 for diffuse and
    // _9643 / _11008 for reflection probes. In camera-relative coordinates the
    // plane distance is dot(position, forward) + near - clamp_distance.
    // client.dll registers the 16-unit clamp at 0x126e9a and uploads it at 0x1203612.
    var probe_pos = world_pos;
    if (is_viewmodel) {
        let forward = -frame.viewmodel_to_world[2].xyz;
        let plane_distance = dot(raw_actor_pos, forward) + 1.0 - 16.0;
        probe_pos = world_pos - forward * max(plane_distance, 0.0);
    }
    let box_count = u32(probe_params.face_size_and_count.w + 0.5);
    let diffuse_pos = select(frame.viewmodel_anchor.xyz, probe_pos, !is_viewmodel || box_count > 0u);
    var mask = vec2<f32>(0.0);
    if (has_sss || is_hair) {
        // g_tSssMask uses g_sTrilinearWrap. SSS reads .y (SSS PS :468-469), hair reads .x (:469-471).
        mask = textureSample(tex_skin_mask, samp_sss_mask, in.uv).rg;
    }
    let skin_mask = mask.y;
    let probe = evaluate_actor_probe(diffuse_pos, shade_n, mat3x3<f32>(shade_n, shade_n, shade_n));
    var diffuse_irradiance = probe.rgb;
    if (has_sss && box_count > 0u) {
        let normals = mat3x3<f32>(
            character_probe_normal(shade_n, geom_n, mat.skin_params.x, skin_mask),
            character_probe_normal(shade_n, geom_n, mat.skin_params.y, skin_mask),
            character_probe_normal(shade_n, geom_n, mat.skin_params.z, skin_mask),
        );
        diffuse_irradiance = evaluate_actor_probe(diffuse_pos, shade_n, normals).rgb;
    }
    let hair_mask = select(0.0, mask.x, is_hair);
    let ndotl = clamp(dot(shade_n, sun_dir), 0.0, 1.0);
    let ndotv = clamp(dot(shade_n, view_dir), 0.0, 1.0);
    // _10826 = g_flHairTransmission * g_tSssMask.x.
    let hair_trans = mat.material_extras.w * hair_mask;
    // _9186 and _13051 (:475-487). The two direct lobes share the dielectric input.
    let hair_dielectric = mix(mat.surface_params.z, 0.0460000000894069671630859375, hair_mask);
    var hair: CharacterHair;
    hair.enabled = is_hair;
    if (is_hair) {
        if ((flags & FLAG_HAS_SPHERICAL_ANISO) != 0u) {
            // PS sid 8239: _12021 / _15658 supply both direct and IBL tangent axes.
            let sph = select(in.spherical_tangent, (frame.viewmodel_to_world * vec4<f32>(in.spherical_tangent, 0.0)).xyz, is_viewmodel);
            hair.t = normalize(cross(sph, shade_n));
            hair.b = normalize(cross(shade_n, hair.t));
        } else {
            hair.t = normalize(cross(frame_b, shade_n));
            hair.b = normalize(cross(shade_n, frame_t));
        }
        hair.axes = roughness_axes;
        hair.f0 = normalize(albedo + vec3<f32>(0.001000000047497451305389404296875)) * hair_dielectric;
        hair.transmission = hair_trans;
    }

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
        // The eye combo mixes the iris into the diffuse colour (:591).
        base_diffuse = mix(albedo * (1.0 - metalness), eye_iris, vec3<f32>(eye_cov));
        let sheen = select(
            min(sqrt(max(albedo, vec3<f32>(0.0))) * 0.667, vec3<f32>(1.0)),
            clamp(sqrt(max(albedo, vec3<f32>(0.0))) * mat.cloth_sheen.rgb * mat.cloth_sheen.a, vec3<f32>(0.0), vec3<f32>(1.0)),
            (flags & FLAG_HAS_CLOTH_SHEEN) != 0u,
        );
        // The csgo_character VCS expression sets g_flReflectance to ((1.5 - 1) / (1.5 + 1))².
        dielectric = mix(vec3<f32>(select(0.04, hair_dielectric, is_hair)), sheen, cloth);
    }
    let f0 = mix(dielectric, albedo, metalness);
    // _17120 is the full surface albedo after the weather paths (:505, :515, :565, :673).
    // The current dry actor path takes _17115 = _21103.
    let env_f0 = f0 * mix(vec3<f32>(1.0),
        normalize(albedo + vec3<f32>(0.001000000047497451305389404296875)), vec3<f32>(hair_trans));

    // Split-sum BRDF LUT + multiscatter + cloth energy lobe (matching 968dc392 playerMaterials.ts).
    var indirect_fresnel: vec3<f32>;
    var diffuse_weight: vec3<f32>;
    if (ibl_params.ibl_flags.z > 0.5) {
        let lut_v = select(max(1.0 - ndotv, 0.0), 1.0 - max(0.0, dot(view_dir, shade_n)), is_hair);
        let lut_uv = vec2<f32>(roughness, sqrt(lut_v)) * BRDF_LUT_SCALE + vec2<f32>(BRDF_LUT_BIAS);
        let endpoints = textureSampleLevel(tex_brdf_lut, samp_clamp, lut_uv, 0.0).rg;
        var single = mix(vec3<f32>(endpoints.x), vec3<f32>(endpoints.y), env_f0);
        if (cloth > 0.0) {
            let h = normalize(view_dir + shade_n);
            let cloth_noh = select(dot(h, view_dir), dot(h, shade_n), is_hair);
            let r2 = max(roughness * roughness, 1e-5);
            let v = clamp(max(0.0, dot(view_dir, shade_n)) + 0.001, 0.0, 1.0);
            let sin2 = 1.0 - cloth_noh * cloth_noh;
            let d = (2.0 + 1.0 / r2) * pow(select(max(0.0, sin2), sin2, is_hair), 0.5 / r2);
            let cloth_env = d / select(1.0, (1.0 + v) - v, is_hair) * 0.124999918;
            single = mix(single, env_f0 * cloth_env, cloth);
        }
        let missing = 1.0 - endpoints.y;
        let average = env_f0 + (vec3<f32>(1.0) - env_f0) * BRDF_MULTI_SCATTER_FACTOR;
        let denominator = vec3<f32>(1.0) - average * missing;
        let multiple = single * average / select(max(denominator, vec3<f32>(1e-5)), denominator, is_hair) * missing;
        diffuse_weight = mix(vec3<f32>(1.0), vec3<f32>(1.0) - (single + multiple), 1.0 - cloth);
        indirect_fresnel = single + multiple * (1.0 - cloth);
    } else {
        var fallback = env_fresnel(env_f0, ndotv, roughness);
        if (cloth > 0.0) {
            let cloth_noh = dot(normalize(view_dir + shade_n), view_dir);
            let r2 = max(roughness * roughness, 1e-5);
            let cloth_env = (2.0 + 1.0 / r2) * pow(max(0.0, 1.0 - cloth_noh * cloth_noh), 0.5 / r2) * 0.124999918;
            fallback = mix(fallback, env_f0 * cloth_env, cloth);
        }
        diffuse_weight = mix(vec3<f32>(1.0), vec3<f32>(1.0) - fallback, 1.0 - cloth);
        indirect_fresnel = fallback;
    }

    // Indirect diffuse (from 6-direction probe) + local parallax IBL / sky specular.
    // `_10306` edge fade (w10g2_character_vrf.vfx:2017-2025): screen derivatives of the shading normal
    // `_19251` and of the vertex normal `_10560`, plus the optional `g_tMetalness.a` rim mask sample,
    // taken here in uniform control flow.
    let rim_dn = max(dot(dpdx(shade_n), dpdx(shade_n)), dot(dpdy(shade_n), dpdy(shade_n)));
    let rim_dg = max(dot(dpdx(geom_n), dpdx(geom_n)), dot(dpdy(geom_n), dpdy(geom_n)));
    let rim_mask_sample = textureSampleBias(tex_ao, samp_repeat, in.uv, frame.mip_bias).a;
    let indirect_ao = ao * (sample_dynamic_ao(in.clip_pos, geom_n) * sample_screen_sao(in.clip_pos.xy));
    var indirect = base_diffuse * diffuse_weight * diffuse_irradiance * indirect_ao;
    var env_spec = vec3<f32>(0.0);
    if (ibl_params.ibl_flags.x > 0.5 || frame.sky_color.w > 0.5) {
        // Every `csgo_character` material (not only hair/SSS) uses the native SH-normalized local IBL path
        // when local probes exist (w9c1_csgo_character_vrf.vfx:2347); sky-only maps keep the fallback.
        let native_character_ibl = (is_hair || has_sss) || (!is_weapon && ibl_params.ibl_flags.x > 0.5);
        // One IBL path for characters, weapons, knives, gloves and viewmodels (VRF lighting.slang:761-805).
        var env_normals = array(shade_n, shade_n);
        var env_roughness = vec2<f32>(roughness);
        var lobe_count = 1u;
        if (is_hair) {
            // _23064, _20315 and _24379 (:1399-1405) use the ratio before the geometric floor.
            let ratio = unfloored_axes / unfloored_axes.yx;
            let axis = mix(hair.t, hair.b, step(ratio.y, ratio.x));
            let bent = normalize(cross(cross(view_dir, axis), axis));
            let bend = (1.0 - min(ratio.x, ratio.y)) * 0.5;
            let env_n = mix(normalize(mix(shade_n, bent, bend)), shade_n, cloth);
            // _18402, _20248 and _15561 (:1416-1426, :1573).
            let floored_ratio = hair.axes / hair.axes.yx;
            let shift_axis = select(hair.b, hair.t, step(floored_ratio.y, floored_ratio.x) != 0.0);
            let shifted = normalize(shade_n - shift_axis * mat.material_extras.y);
            let hair_env_n = normalize(mix(shifted, bent, bend));
            let hair_env_roughness = clamp(roughness * mat.material_extras.z, 0.0, 1.0);
            env_normals = array(env_n, hair_env_n);
            env_roughness.y = hair_env_roughness;
            lobe_count = 2u;
        }
        let ambient_luma = dot(probe.rgb, LUMA_REC709);
        var sampled: array<vec3<f32>, 2>;
        for (var i = 0u; i < lobe_count; i += 1u) {
            let env_n = env_normals[i];
            let r = env_roughness[i];
            let ray = specular_direction(env_n, view_dir, r);
            let sample_r = select(sqrt(r), r, native_character_ibl);
            sampled[i] = sample_actor_local_ibl(probe_pos, ray, sample_r, env_n, ambient_luma, native_character_ibl, is_viewmodel);
        }
        // _15733 (:1771): blend the sampled radiance before applying the shared BRDF and AO.
        var radiance = mix(sampled[0], sampled[1], vec3<f32>(hair_trans));
        if (!native_character_ibl && ibl_params.ibl_flags.x > 0.5 && box_count > 0u) {
            // VRF lighting.slang:773 + :802: baked luma = the capture along the normal; ratio vs probe irradiance.
            let captured = dot(sample_actor_local_ibl(world_pos, shade_n, 1.0, shade_n, ambient_luma, false, false), LUMA_PLAYER_REC709);
            radiance = radiance * env_map_normalization(roughness, captured, probe.rgb);
        }
        env_spec = indirect_fresnel * radiance;
    }
    // Third-person probe rim `_10306` (w10g2_character_vrf.vfx:1767-2025, under `!_6495`):
    // env specular becomes max(rim * mask, env) per channel before the shared `* _13436`, and the rim is
    // not multiplied by albedo. Applies `g_tMetalness.a` rim mask (`_17118`) and `g_flAmbientOcclusionMasking`
    // (`saturate(_17476 - masking) / (1 - masking)`).
    if (!is_viewmodel && !is_weapon && !is_hair) {
        let rim_gradient = evaluate_actor_probe_gradient(diffuse_pos);
        let rim_edge = 1.0 - clamp(max(pow(clamp(rim_dg, 0.0, 1.0), 0.333000004291534423828125), rim_dn), 0.0, 1.0);
        let rim_mask = select(1.0, rim_mask_sample, (flags & FLAG_HAS_RIM_MASK) != 0u);
        let ao_masking = mat.detail_u.w;
        let ao_mask = clamp(ao - ao_masking, 0.0, 1.0) / max(1.0 - ao_masking, 1e-4);
        let rim = csgo_character_probe_rim(probe.rgb, world_to_source(shade_n), world_to_source(view_dir), rim_gradient);
        env_spec = max(rim * (rim_mask * ao_mask * rim_edge), env_spec);
    }
    // Env specular `* _13436` (plain indirect AO): w9c1_csgo_character_vrf.vfx:2347 / w9c1_csgo_weapon_vrf.vfx:2256.
    indirect = indirect + env_spec * indirect_ao;

    // Direct sun lighting + anisotropic GGX + skin SSS + CSM.
    var visibility = probe.a;
    if (is_viewmodel) {
        let csm = sample_viewmodel_world_sun_shadow(world_pos, geom_n, in.clip_pos.xy);
        let world_csm = particle_sun_visibility(csm, length(surface_to_eye), in.clip_pos.xy);
        let smoke_occ = evaluate_smoke_sun_occlusion(world_pos);
        // Character PS sid 4 dyn 2 takes min(CSM, particle shadow), then applies baked visibility.
        let sun_shadow = min(world_csm, smoke_occ);
        // scenesystem.dll 0x138a4–0x138c7 defaults csm_viewmodel_shadows to 0.
        // The 0x497cb6 branch skips the extra viewmodel cascade at that setting.
        visibility = select(min(visibility, world_csm) * smoke_occ, visibility * sun_shadow, has_sss);
    } else {
        let csm = sample_sun_shadow_csm(in.world_pos, geom_n, in.clip_pos.xy);
        let world_csm = particle_sun_visibility(csm, length(surface_to_eye), in.clip_pos.xy);
        let smoke_occ = evaluate_smoke_sun_occlusion(in.world_pos);
        let sun_shadow = min(world_csm, smoke_occ);
        visibility = select(min(visibility, world_csm) * smoke_occ, visibility * sun_shadow, has_sss);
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

    // Valve `_7515` (w10d1b_char_sss_nocurv_ps_vrf.vfx:903): _10476 * g_flCurvatureScale * 0.39767775
    // - 0.01010101, sampled through g_sTrilinearClamp (no explicit clamp). This is the
    // S_USE_PER_VERTEX_CURVATURE=0 input, or the interpolated scalar from the =1 VS (:302).
    let skin_curvature = sss_curvature_raw * mat.skin_params.w * 0.3976777493953704833984375 + (-0.0101010091602802276611328125);
    var diffuse_sun = vec3<f32>(ndotl);
    if (has_sss) {
        // Sun term `_10161` (:913).
        diffuse_sun = csgo_character_wet_skin_diffuse(
            csgo_character_sss_diffuse(shade_n, sss_n, sun_dir, skin_curvature, skin_mask),
            shade_n, shade_n, sun_dir, CSGO_CHARACTER_WET_6616,
        );
    }

    var direct = vec3<f32>(0.0);
    var direct_spec = vec3<f32>(0.0);
    // Official sun gate (w9c1_csgo_character_vrf.vfx:1549 + :1717, same in csgo_weapon):
    // `_8634 = dot(L, N)`; the sun block runs only when `_8634 * _12320 > 0` (_12320 = sun shadow).
    // Viewmodels use the same gate with their world CSM sample.
    // The F_SUBSURFACE_SCATTERING variant has no such gate (w9c1_csgo_character_sss_vrf.vfx:900-913
    // evaluates the wrapped sun term unconditionally), so SSS skin is lit wherever the shadow allows.
    if (has_sss || dot(sun_dir, shade_n) * visibility > 0.0) {
        var fresnel = fresnel_schlick(f0, clamp(dot(view_dir, half_vec), 0.0, 1.0));
        var ndf_vis = dist * ggx_visibility(ndotl, ndotv, max(roughness_axes.x, roughness_axes.y));
        let sun_axes = select(roughness_axes, max(roughness_axes, vec2<f32>(frame.sun_dir.w)), has_sss);
        let sun_noh = select(ndoth, dot(shade_n, half_vec), has_sss);
        if (has_sss) {
            // Character PS _17301 through _15806.
            ndf_vis = csgo_sun_ggx(sun_axes.x, sun_noh, ndotl, ndotv);
            fresnel = csgo_sun_fresnel(f0, dot(sun_dir, half_vec));
        }
        // csgo_weapon has no g_bClothShading (w9c1_csgo_weapon_vrf.vfx): weapon sun cloth is always 0.
        let sun_cloth = select(cloth, 0.0, is_weapon);
        if (sun_cloth > 0.0) {
            ndf_vis = mix(ndf_vis, direct_cloth_lobe(sun_noh, ndotl, ndotv, dot(sun_axes, vec2<f32>(0.5))), sun_cloth);
        }
        let sun_energy = frame.sun_color.rgb * visibility;
        // VRF pbr.slang:461-479 CalculateShading + :297 SpecularLighting: diffuse = NoL * light (no 1 - F),
        // specular = NdfVis * NoL * F * light, identical for csgo_character and csgo_weapon (both call
        // DefaultSurfaceOptions/RenderSurface). Direct-AO weights (lighting.slang:969-982) are not in vrf_ref.
        // `_22996` horizon term (:956-964) scales both sun spec `_9716` and diffuse `_24878` (csgo_character only).
        let sun_horizon = select(1.0, csgo_character_horizon_term(shade_n, sun_dir, ao), !is_weapon);
        // Diffuse `_24878 * _16808` and spec `_9716 * _16808` are kept apart (:1775-1776) because only
        // the specular half `_16324` receives the composition-tail boost (:2342).
        direct = base_diffuse * diffuse_sun * sun_energy * sun_horizon;
        var spec_lobe = fresnel * ndf_vis * ndotl;
        if (is_hair) {
            spec_lobe = csgo_character_hair_specular(hair, shade_n, view_dir, sun_dir, 0.0, f0, sun_cloth);
        }
        direct_spec = spec_lobe * sun_energy * sun_horizon;
    }

    // Dynamic point lights + baked local lights at `worldPosition` (viewmodel: eye + rotated offset).
    // Valve local-light loop (w9c1_csgo_character_sss_vrf.vfx:1265-1302): spec roughness is
    // max(_11004, per-light min roughness `_m11`) and the light is accumulated as
    // `_13212 += _9982 * _19630` / `_15670 += _22798 * _19630` with no viewmodel/arms/cloth spec scale.
    // Dynamic point lights carry no per-light min roughness, so the material roughness is used as-is.
    // Cloth lobe on point lights: character sss vfx:1278-1289 (csgo_weapon has no g_bClothShading).
    // Valve applies no AO to local-light diffuse; specular AO is the shared `_13436` tail below, so the
    // old viewmodel-weapon `* ao` on point lights is gone.
    var dyn_pt: DynamicPointLightOutput;
    if (is_hair) {
        dyn_pt = evaluate_hair_point_lights(world_pos, shade_n, view_dir, hair, f0, cloth);
    } else {
        dyn_pt = evaluate_dynamic_point_lights_pbr(world_pos, shade_n, view_dir, roughness, f0, 1.0, select(cloth, 0.0, is_weapon), dot(roughness_axes, vec2<f32>(0.5)), shade_n);
    }
    let dyn_pt_light = dyn_pt.diffuse;
    let dyn_pt_spec = dyn_pt.specular;
    // Composition tail (w9c1_csgo_character_vrf.vfx:2132-2146, :2319, :2336-2342; w9c1_csgo_weapon_vrf.vfx:2251):
    // _17138 = rough.x + rough.y; _19582 = _17138^2;
    // _22447 = 1 + F0 * ((0.125 * (_19582 * _19582)) * saturate(dot(N, V)));
    // character: _10288 = g_bClothShading ? mix(_22447, 1, cloth) : _22447; weapon: _22447 (no cloth mix).
    // _13436 = _21713 (screen AO) * _17476 (g_tAmbientOcclusion) = indirect_ao;
    // out = (diffuse + indirectDiffuse) * albedo + spec * _10288 * _13436 + env.
    let rough_sum = roughness_axes.x + roughness_axes.y;
    let rough_sum_sq = rough_sum * rough_sum;
    let spec_boost = vec3<f32>(1.0) + f0 * ((0.125 * (rough_sum_sq * rough_sum_sq)) * clamp(dot(shade_n, view_dir), 0.0, 1.0));
    let spec_tail = select(mix(spec_boost, vec3<f32>(1.0), vec3<f32>(cloth)), spec_boost, is_weapon) * indirect_ao;
    let local_lighting = eval_actor_local_lights(
        world_pos, shade_n, view_dir, roughness, f0, base_diffuse, !is_viewmodel,
        sss_n, skin_curvature, skin_mask, has_sss, ao, !is_weapon, hair, cloth,
    );
    // Sun, dynamic and baked local-light specular all sum into `_16324` and share `_16324 * _10288 * _13436`.
    let spec_sum = direct_spec + dyn_pt_spec + local_lighting.spec;
    var outgoing = indirect + direct + spec_sum * spec_tail + base_diffuse * dyn_pt_light + local_lighting.diffuse + sticker_self_illum;
    // Self-illum is added to linear HDR radiance before fog, as in the world shader.
    if ((flags & FLAG_HAS_SELF_ILLUM) != 0u) {
        outgoing = outgoing + actor_self_illum(albedo, in.uv);
    }

    if (!is_viewmodel) {
        outgoing = apply_actor_map_fog(outgoing, world_pos, frame.eye_pos.xyz);
    }

    return vec4<f32>(max(outgoing, vec3<f32>(0.0)), out_alpha);
}
