// Full Native Source 2 Map Uber-Shader (`map_full.wgsl`) for Vibe CS (wgpu / Vulkan + DX12).
//
// Implements complete CS2 / Source 2 surface shading:
// - Local IBL: 3D lookup grid + OBB parallax-corrected octahedral mip atlas + SH normalization + RG16F split-sum BRDF LUT
// - Baked Local Lights: Barn / Omni / Rect / Spot (up to 128 active, froxel-clustered) with 2D array cookie projection & illumination clip boxes
// - Atmospheric Fog: Gradient + Cubemap height-attenuated fog transfer
// - Multi-layer Height & Mask Blending (up to 3 layers): 3x4 ColorMatrix correct/tinted, tint mask contrast,
//   vertex color modes, color overlay/replace, facing mask, border roughness/color, layer AO/bevel, distance softness
// - Water (`csgo_water_fancy` & `csgo_water` flow): animated wave octaves, flow map, opaque-copy depth refraction,
//   SSR raymarching, caustics, shore foam, debris + oil sheen, skybox fade
// - Physical Glass (`csgo_glass`), 2-layer Interior Parallax Windows (`csgo_simple_3layer_parallax`)
// - Detail Textures (6 modes), Self-Illumination, Two-Texture Blend, UV Scroll & Sprite-Sheet Animation
// - Environment Wetness / Puddles / Rain Ripples
// - Foliage Wind (3D noise volume Sway/Flutter & 2-layer Noise), Back-lit Transmission, Mip Coverage Cutoffs & A2C

// ── Group 0: Frame, Lightmaps, Sky & Opaque Scene Copy ───────────────────────────────────

struct FullFrameUniforms {
    view_proj: mat4x4<f32>,
    view: mat4x4<f32>,
    proj: mat4x4<f32>,
    eye_pos: vec4<f32>,            // xyz = eye (Y-up), w = time_sec
    sun_dir: vec4<f32>,            // xyz = toward sun (Y-up), w = has_lightmap
    sun_color: vec4<f32>,          // rgb = linear sun color, w = has_dir_lightmap
    sky_color: vec4<f32>,          // rgb = hemisphere sky, w = has_lm_shadows
    ground_color: vec4<f32>,       // rgb = hemisphere ground, w = has_sky_cube
    clip_plane: vec4<f32>,         // xyz = normal, w = constant
    render_params: vec4<f32>,      // x = unused, y = shadow_mode_all, z = is_sky_pass, w = sky_max_lod
    shadow_mask: vec4<f32>,        // baked sun shadow channel mask
    backdrop_intensity: vec4<f32>, // rgb = linear sky intensity, w = backdrop_yaw_rad
    opaque_info: vec4<f32>,        // x = screen_w, y = screen_h, z = z_near, w = z_far
    opaque_flags: vec4<f32>,       // x = has_opaque_scene (0/1), y = wind_speed, z = wind_dir_x, w = wind_dir_z
    wind_dir_extra: vec4<f32>,     // x = wind_dir_y (Source Z), y = alpha_to_coverage (0/1), z = temporal mip bias, w = sun min roughness
};

@group(0) @binding(0) var<uniform> frame: FullFrameUniforms;
@group(0) @binding(1) var lm_irradiance: texture_2d<f32>;
@group(0) @binding(2) var lm_directional: texture_2d<f32>;
@group(0) @binding(3) var lm_shadows: texture_2d<f32>;
@group(0) @binding(4) var sky_cube: texture_cube<f32>;
@group(0) @binding(5) var opaque_color: texture_2d<f32>;
@group(0) @binding(6) var opaque_depth: texture_2d<f32>;
@group(0) @binding(9) var smoke_moments: texture_2d<f32>;
@group(0) @binding(7) var samp_repeat: sampler;
@group(0) @binding(8) var samp_clamp: sampler;

// ── Group 1: Extended Material Uniforms & Textures ───────────────────────────────────────

// Feature flags in `mat.flags.x` (u32):
//   bit 0  (1):     unlit
//   bit 1  (2):     batch_has_lightmap
//   bit 2  (4):     has_normal0
//   bit 3  (8):     has_normal1
//   bit 4  (16):    has_normal2
//   bit 5  (32):    has_vlight
//   bit 6  (64):    is_water
//   bit 7  (128):   is_water_flow (vs fancy)
//   bit 8  (256):   is_glass
//   bit 9  (512):   is_cutout
//   bit 10 (1024):  is_mod2x
//   bit 11 (2048):  is_multiply
//   bit 12 (4096):  is_sky
//   bit 13 (8192):  is_dynamic_prop
//   bit 14 (16384): height_new_blending
//   bit 15 (32768): is_decal_multiply
//   bit 16 (65536): has_ao0
//   bit 17 (131072): has_ao1
//   bit 18 (262144): has_ao2
//   bit 19 (524288): has_tint_mask
//   bit 20 (1048576): has_metalness_tex
//   bit 21 (2097152): has_parallax
//   bit 22 (4194304): has_detail
//   bit 23 (8388608): has_self_illum
//   bit 24 (16777216): has_wetness
//   bit 25 (33554432): is_foliage
//   bit 26 (67108864): has_transmissive
//   bit 27 (134217728): has_two_texture
//   bit 28 (268435456): has_animation
//   bit 29 (536870912): dont_flip_backface_normals
//   bit 30 (1073741824): has_blend_color_overlay
//   bit 31 (2147483648): has_blend_mask

// Secondary flags in `mat.flags.y` (u32):
//   bit 0 (1):  foliage_wind_sway
//   bit 1 (2):  foliage_wind_noise
//   bit 2 (4):  foliage_wind_use_env
//   bit 3 (8):  transmissive_use_albedo
//   bit 4 (16): transmissive_disable_shadows
//   bit 5 (32): water_has_debris
//   bit 6 (64): water_has_foam
//   bit 7 (128): water_has_caustics
//   bit 8 (256): water_has_ssr
//   bit 9 (512): water_has_skybox_fade
//   bit 10 (1024): water_triplanar_caustics
//   bit 11 (2048): detail_gamma22
//   bit 12 (4096): detail_has_color
//   bit 13 (8192): detail_has_normal
//   bit 14 (16384): detail_has_mask
//   bit 15 (32768): self_illum_secondary_uv
//   bit 16 (65536): wet_vertical_puddles
//   bit 17 (131072): wet_has_height
//   bit 18 (262144): has_alpha_cutoffs
//   bit 19 (524288): is_additive
//   bit 20 (1048576): mask_has_border
//   bit 21 (2097152): has_border_roughness
//   bit 22 (4194304): water_has_debris_normal
//   bit 25 (33554432): wet_has_waves (`g_tWetnessWaves` bound to tex_aux)
//   bit 26: csgo_lightmappedgeneric or csgo_vertexlitgeneric
//   bit 27: S_SPECULAR_DIRECT
//   bit 28: S_SPECULAR_INDIRECT

struct MapMaterialUniforms {
    model: mat4x4<f32>,
    // x = flags0, y = flags1, z = blend_kind (0=none,1=h1,2=h2,3=h3,4=mask,5=decal), w = detail_mode (0..5)
    flags: vec4<u32>,
    // x = alpha_cutoff, y = opacity, z = fade_opacity, w = overlay_depth_bias
    alpha_params: vec4<f32>,
    // x = metalness, y = reflectance, z = model_tint_amount, w = mask_channel
    pbr_params: vec4<f32>,
    // Base UV transform (scale_x, scale_y, offset_x, offset_y) + scroll (scroll_x, scroll_y, anim_cols, anim_rows)
    uv_xform: vec4<f32>,
    scroll_anim: vec4<f32>,
    // x = anim_frames, y = anim_frame_sec, z = anim_offset_sec, w = alpha_edge_strength (-1 if none)
    anim_extra: vec4<f32>,
    // Per-mip coverage alpha cutoffs (up to 8 mips packed in two vec4s; w of cutoffs1 = count)
    alpha_cutoffs0: vec4<f32>,
    alpha_cutoffs1: vec4<f32>,
    generic_ao_scale: vec4<f32>,

    // Layer affine UVs: u' = dot(row_u.xyz, vec3(uv, 1)), row_u.w = uv_set (0=proj,1=uv1,2=uv2)
    l0_u: vec4<f32>, l0_v: vec4<f32>,
    l1_u: vec4<f32>, l1_v: vec4<f32>,
    l2_u: vec4<f32>, l2_v: vec4<f32>,
    // Height blend bands: (height_scale, height_zero, softness, mask_with_height)
    hband0: vec4<f32>, hband1: vec4<f32>, hband2: vec4<f32>,
    // Normal affine rows for layers 0, 1, 2
    n0_u: vec4<f32>, n0_v: vec4<f32>,
    n1_u: vec4<f32>, n1_v: vec4<f32>,
    n2_u: vec4<f32>, n2_v: vec4<f32>,
    // AO affine rows for layers 0, 1, 2 (row_v.w = channel 0=R,2=B,3=A)
    ao0_u: vec4<f32>, ao0_v: vec4<f32>,
    ao1_u: vec4<f32>, ao1_v: vec4<f32>,
    ao2_u: vec4<f32>, ao2_v: vec4<f32>,

    // Material/blend tints
    color_tint: vec4<f32>, // rgb = tint, w = distance_softness
    tint1: vec4<f32>,      // rgb = mask tint1, w = mask softness mode (0=const,1=maskR,2=paintA)
    tint2: vec4<f32>,      // rgb = mask tint2, w = mask softness constant

    // Height layer per-layer tint_mask (x=contrast, y=brightness), underlying (z), color_overlay (w)
    hmeta0: vec4<f32>, hmeta1: vec4<f32>, hmeta2: vec4<f32>,
    // Height layer extra: x = color_replace, y = vertex_color_mode, z = model_tint (0/1), w = border_roughness
    hextra0: vec4<f32>, hextra1: vec4<f32>, hextra2: vec4<f32>,
    // Height layer 3x4 tinted ColorMatrix (3 rows per layer, 3 layers = 9 vec4s)
    tinted_m0_r0: vec4<f32>, tinted_m0_r1: vec4<f32>, tinted_m0_r2: vec4<f32>,
    tinted_m1_r0: vec4<f32>, tinted_m1_r1: vec4<f32>, tinted_m1_r2: vec4<f32>,
    tinted_m2_r0: vec4<f32>, tinted_m2_r1: vec4<f32>, tinted_m2_r2: vec4<f32>,
    // Height layer facing masks for layers 1 & 2: xyz = dir (world), w = spread; facing_soft = (soft1, soft2, border_spread1, border_soft1)
    facing1: vec4<f32>,
    facing2: vec4<f32>,
    facing_border: vec4<f32>,
    // Blend mask affine UV & border tint (used by Mask blend or ColorOverlay)
    mask_u: vec4<f32>, mask_v: vec4<f32>,
    mask_border: vec4<f32>,      // Mask: x=offset, y=softness, z=strength; overlay: xyz=mask_strength, w=darkness
    mask_border_tint: vec4<f32>, // rgb=border tint (or overlay layer_strength), w=brightness (overlay)

    // Detail texture params
    detail_u: vec4<f32>, detail_v: vec4<f32>,
    detail_params: vec4<f32>, // x=strength, y=blend_factor, z=blend_to_full, w=layer
    detail_tint: vec4<f32>,   // rgb=tint, w=0

    // Self-illum params
    self_illum_tint: vec4<f32>,   // rgb=tint, w=brightness_stops
    self_illum_params: vec4<f32>, // x=albedo_factor, y=scale, z=scroll_x, w=scroll_y

    // Glass & Parallax params
    glass_params: vec4<f32>,    // x=opacity_min, y=opacity_max, z=roughness, w=emissive_fresnel
    parallax_l0: vec4<f32>,     // x=offset, y=refraction, z=blur_x, w=blur_y
    parallax_l0_em: vec4<f32>,  // rgb=emissive0, w=0
    parallax_l1: vec4<f32>,     // x=offset, y=refraction, z=blur_x, w=blur_y
    parallax_l1_em: vec4<f32>,  // rgb=emissive1, w=0

    // Foliage surface & wind params
    foliage_surface: vec4<f32>, // x=normal_scale, y=rough_contrast, z=rough_scale, w=0
    foliage_vlight: vec4<f32>,  // x=ao_amt, y=ao_pow, z=height_amt, w=height_pow
    foliage_wind0: vec4<f32>,   // sway (amp, speed, scale, pow) OR noise0 (scale.xyz, strength)
    foliage_wind1: vec4<f32>,   // flutter (amp, speed, scale, pow) OR noise0_speed (speed.xyz, falloff)
    foliage_wind2: vec4<f32>,   // noise1 (scale.xyz, strength)
    foliage_wind3: vec4<f32>,   // noise1_speed (speed.xyz, falloff)

    // Wetness params
    wet_darkening: vec4<f32>, // x=g_flWetnessDarkeningStrength1 (yz=2/3), w=g_fPuddleSedimentHeight
    wet_sediment: vec4<f32>,  // rgb=sediment_tint, w=sediment_opacity
    wet_puddle: vec4<f32>,    // x=puddle_strength, y=puddle_softness, z=puddle_roughness, w=sheen_strength
    wet_rain: vec4<f32>,      // x=g_fRainStrength, y=g_fRippleStrength, z=g_fWetEdgeSpread, w=g_fWetEdgeStrength

    // Water params (Fancy & Flow)
    water_column: vec4<f32>,  // x=depth, y=max_depth, z=fog_strength, w=decay_strength
    water_fog: vec4<f32>,     // rgb=fog_color, w=fog_shadow_strength
    water_decay: vec4<f32>,   // rgb=decay_color, w=darkening
    water_waves0: vec4<f32>,  // x=scale_x, y=scale_y, z=direction_rad, w=speed
    water_waves1: vec4<f32>,  // x=iterations, y=sharpness, z=normal_strength, w=phase_offset
    water_glint: vec4<f32>,   // x=reflectance, y=fresnel_exp, z=spec_power, w=refraction_limit
    water_rough: vec4<f32>,   // x=rough0, y=rough1, z=cube_intensity, w=env_brightness
    water_flow0: vec4<f32>,   // x=world_pos_scale, y=world_uv_scale, z=normal_uv_scale, w=noise_uv_scale
    water_flow1: vec4<f32>,   // x=time_scale, y=phase_interval, z=scroll_dist, w=lerp_exp
    water_flow2: vec4<f32>,   // x=noise_strength, y=bump_strength, z=refraction_amt, w=flow_refl_power
    water_foam: vec4<f32>,    // rgb=foam_color, w=foam_depth
    water_caustic: vec4<f32>, // x=caustic_scale, y=caustic_strength, z=caustic_sharpness, w=caustic_depth_falloff
    water_ssr: vec4<f32>,     // x=steps, y=step_size, z=thickness, w=brightness
    water_fade: vec4<f32>,    // xy=min_xy, zw=inv_size_xy (skybox_fade_range in water_rough.w when fade active)
    // Height layer 3x4 `correct` ColorMatrix (layer-major, 3 rows per layer)
    correct_rows: array<vec4<f32>, 9>,
    // Per-layer environment AO remap [min, power, max, enabled]
    env_ao_levels: array<vec4<f32>, 3>,
    // Upper-layer environment AO composition [combine1, replace1, combine2, replace2]
    env_ao_blend: vec4<f32>,
    water_debris: vec4<f32>,      // x=scale, y=min, z=max, w=edge_sharpness (`g_tDebris`)
    water_debris_tint: vec4<f32>, // rgb=debris_tint, w=debris_reflectance
    water_debris_ext: vec4<f32>,  // x=oilyness, y=debris_wobble, z=debris_normal_strength
    water_foam_ext: vec4<f32>,    // x=foam_scale, y=foam_min, z=foam_max, w=foam_wobble
    glass_options: vec4<f32>,     // model tint amount, opaque cubemap refraction, fog enabled
    water_ssr_ext: vec4<f32>,     // x=g_flSSRSampleJitter, y=g_flSSRBoostThreshold, z=g_flSSRBoost
    wet_height_u: vec4<f32>, wet_height_v: vec4<f32>, // NativeWetHeight affine uv (u.w = uv set, v.w = g_bWetnessUseHeightmapAdjustments)
    water_caustic_ext: vec4<f32>,  // x=g_flCausticDistortion, y=g_flCausticShadowCutOff
    water_caustic_tint: vec4<f32>, // rgb=g_vCausticsTint
    border_shape: array<vec4<f32>, 2>, // [roughness, spread, softness, offset] for layers 1/2
    border_layer: array<vec4<f32>, 2>, // [layer_amount.xy, tint_mask, enabled]
    border_color: array<vec4<f32>, 2>, // [tint.rgb, mode] (-1 none, 0 multiply, 1 replace, 2 mod2x, 3 hue)
    border_flags: vec4<f32>,           // xy = border roughness enabled for layers 1/2
    wet_blend: vec4<f32>,              // x=g_fPuddleHeight, y=g_fWetEdgeSoftness, z=g_flHorizontalSurfaceTolerance, w=g_flWetnessUnderlyingHeightMapInfluence
};

// `csgo_water_fancy` `g_nSSRMaxForwardSteps` default (crates/source-assets material/water.rs, VRF
// param default 20): the forward-march budget; per-material values are clamped to it.

@group(1) @binding(0) var<uniform> mat: MapMaterialUniforms;
@group(1) @binding(1) var tex_base: texture_2d<f32>;
@group(1) @binding(2) var tex_layer1: texture_2d<f32>;
@group(1) @binding(3) var tex_layer2: texture_2d<f32>;
@group(1) @binding(4) var tex_height0: texture_2d<f32>;
@group(1) @binding(5) var tex_height1: texture_2d<f32>;
@group(1) @binding(6) var tex_height2: texture_2d<f32>;
@group(1) @binding(7) var tex_normal0: texture_2d<f32>;
@group(1) @binding(8) var tex_normal1: texture_2d<f32>;
@group(1) @binding(9) var tex_normal2: texture_2d<f32>;
@group(1) @binding(10) var tex_ao0: texture_2d<f32>;
@group(1) @binding(11) var tex_ao1: texture_2d<f32>;
@group(1) @binding(12) var tex_ao2: texture_2d<f32>;
@group(1) @binding(13) var tex_aux: texture_2d<f32>;
@group(1) @binding(14) var tex_foliage_vol: texture_3d<f32>;
@group(1) @binding(15) var tex_overlay: texture_2d<f32>;
@group(1) @binding(16) var tex_detail_normal: texture_2d<f32>;
@group(1) @binding(17) var tex_detail_color: texture_2d<f32>;
@group(1) @binding(18) var tex_metalness: texture_2d<f32>;
@group(1) @binding(19) var tex_self_illum: texture_2d<f32>;
@group(1) @binding(20) var tex_wet_waves: texture_2d<f32>;

// ── Group 2: Local IBL, Baked Local Lights, Fog & Wet Weather ────────────────────────────

struct GpuReflectionProbe {
    // OBB world->local rows (in Source space) with translation in w;
    // when mins_slice.w < 0, probe is axis-aligned and row0.xyz = capture_origin, row1.xyz = inv_fade.
    row0: vec4<f32>,
    row1: vec4<f32>,
    row2: vec4<f32>,
    mins_slice: vec4<f32>,      // xyz = mins, w = slice (or -(slice+1) when axis-aligned)
    maxs_fade0: vec4<f32>,      // xyz = maxs, w = inv_fade.x
    proj_mins_fade1: vec4<f32>, // xyz = proj_mins, w = inv_fade.y
    proj_maxs_fade2: vec4<f32>, // xyz = proj_maxs, w = inv_fade.z
    normalization: vec4<f32>,   // band 0+1 SH diffuse luminance normalization (Source space)
};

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
    // x = wind_dir_rad, y = has_fog_cube, zw = atlas UV to UNORM16 for the lightmap hash
    wet_extra: vec4<f32>,
    // Main-camera view-projection locating the fragment's local-light froxel cluster.
    cluster_view_proj: mat4x4<f32>,
    // x = cluster near w, y = log-depth slice scale
    cluster_params: vec4<f32>,
};

@group(2) @binding(0) var<uniform> lighting: LightingUniforms;
@group(2) @binding(1) var ibl_atlas: texture_2d<f32>;
@group(2) @binding(2) var ibl_grid: texture_3d<u32>;
@group(2) @binding(3) var<storage, read> ibl_probe_indices: array<u32>;
@group(2) @binding(4) var<storage, read> ibl_probes: array<GpuReflectionProbe>;
@group(2) @binding(5) var brdf_lut: texture_2d<f32>;
@group(2) @binding(6) var<storage, read> local_lights: array<GpuLocalLight>;
// 16x9x16 froxel grid; each cell packs up to 16 active-light slots as bytes (0xFF = end).
@group(2) @binding(15) var<uniform> light_clusters: array<vec4<u32>, 2304>;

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
@group(2) @binding(7) var light_cookies: texture_2d_array<f32>;
@group(2) @binding(8) var fog_cube: texture_cube<f32>;

// 6-direction actor light probes (shared with actor_pbr.wgsl `evaluate_actor_probe`).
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

@group(2) @binding(9) var<uniform> probe_params: ActorProbeUniforms;
@group(2) @binding(10) var<storage, read> probe_boxes: array<ProbeBoxGpu>;
@group(2) @binding(11) var probe_cube: texture_3d<f32>;
@group(2) @binding(12) var probe_sun: texture_3d<f32>;
@group(2) @binding(13) var probe_grid: texture_3d<f32>;
@group(2) @binding(14) var probe_sampler: sampler;

// One oriented probe box at box-local `q`: RGB irradiance + sun visibility in `.a`.
fn sample_map_probe_box(b: ProbeBoxGpu, box_uv: vec3<f32>, world_normal: vec3<f32>) -> vec4<f32> {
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

// `edge_fade_dists` weight at box-local `q` (packed in `extents.w`, `atlas_offset.w`, `dimensions.w`),
// identical to actor_pbr.wgsl `actor_probe_box_fade` and map_render `Volume::fade`.
fn map_probe_box_fade(b: ProbeBoxGpu, q: vec3<f32>) -> f32 {
    let fade = vec3<f32>(b.extents.w, b.atlas_offset.w, b.dimensions.w);
    let inside = max(min(q, vec3<f32>(1.0) - q), vec3<f32>(0.0)) * b.extents.xyz;
    let w = select(min(inside / max(fade, vec3<f32>(1e-6)), vec3<f32>(1.0)), vec3<f32>(1.0), fade <= vec3<f32>(0.0));
    return w.x * w.y * w.z;
}

const MAP_PROBE_MAX_BLEND: u32 = 4u;

// Same volume blend as actor_pbr.wgsl `evaluate_actor_probe`: RGB irradiance + sun visibility in `.a`.
// Overlapping volumes blend in priority order across their `edge_fade_dists`.
fn evaluate_map_actor_probe(world_pos: vec3<f32>, world_normal: vec3<f32>) -> vec4<f32> {
    let box_count = u32(probe_params.face_size_and_count.w + 0.5);
    if (box_count > 0u) {
        let p = vec4<f32>(world_pos.x, -world_pos.z, world_pos.y, 1.0);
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
            let q = vec3<f32>(dot(p, b.axis_row0), dot(p, b.axis_row1), dot(p, b.axis_row2));
            let outside_uv = q - clamp(q, vec3<f32>(0.0), vec3<f32>(1.0));
            if (all(outside_uv == vec3<f32>(0.0))) {
                let s = sample_map_probe_box(b, q, world_normal);
                let share = left * map_probe_box_fade(b, q);
                acc = acc + s * share;
                left = left - share;
                last = s;
                holders = holders + 1u;
                if (left <= 0.0 || holders >= MAP_PROBE_MAX_BLEND) {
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
        return sample_map_probe_box(probe_boxes[selected], box_uv, world_normal);
    }

    if (probe_params.grid_origin_has_grid.w > 0.5) {
        let src = vec3<f32>(world_pos.x, -world_pos.z, world_pos.y);
        let uvw = (src - probe_params.grid_origin_has_grid.xyz) * probe_params.grid_inv_size.xyz
            + probe_params.grid_half_texel.xyz;
        let g = textureSampleLevel(probe_grid, probe_sampler, clamp(uvw, vec3<f32>(0.0), vec3<f32>(1.0)), 0.0);
        return vec4<f32>(g.rgb * g.rgb * 4.0, g.a);
    }

    return vec4<f32>(0.5, 0.5, 0.5, 1.0);
}

// ── Vertex I/O ───────────────────────────────────────────────────────────────────────────

struct VertexInput {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) uv2: vec2<f32>,
    @location(4) lm_uv: vec2<f32>,
    @location(5) tint: vec4<f32>,
    @location(6) vlight: vec4<f32>,
    @location(7) paint: vec4<f32>,
    @location(8) vcolor: vec4<f32>,
    @location(9) tangent: vec4<f32>,
};

struct VertexOutput {
    // `@invariant`: the depth prepass and the LessEqual colour pass compile `vs_main` into separate
    // pipelines; invariance guarantees bit-identical depth so the colour pass never rejects itself.
    @invariant @builtin(position) clip_pos: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) world_normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) uv2: vec2<f32>,
    @location(4) @interpolate(perspective, centroid) lm_uv: vec4<f32>, // xy atlas UV, zw hash
    @location(5) tint: vec4<f32>,
    @location(6) vlight: vec4<f32>,
    @location(7) paint: vec4<f32>,
    @location(8) vcolor: vec4<f32>,
    @location(9) tangent: vec4<f32>,
};

// ── Math & Space Helpers ─────────────────────────────────────────────────────────────────

const LUMA = vec3<f32>(0.2125, 0.7154, 0.0721);

fn srgb_to_linear(c: vec3<f32>) -> vec3<f32> {
    let lo = c / 12.92;
    let hi = pow(max((c + 0.055) / 1.055, vec3<f32>(0.0)), vec3<f32>(2.4));
    return select(hi, lo, c <= vec3<f32>(0.04045));
}

// GLSL `smoothstep` as Valve's compiled F_WETNESS uses it, including reversed edges
// (`w9c2b_env_wet_vrf.vfx:812-813`): t = clamp((x - e0) / (e1 - e0), 0, 1), t * t * (3 - 2t).
fn wet_smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = clamp((x - e0) / (e1 - e0), 0.0, 1.0);
    return t * t * (3.0 - 2.0 * t);
}

fn world_to_source(w: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(w.x, -w.z, w.y);
}

fn source_to_world_vec(s: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(s.x, s.z, -s.y);
}

fn to_sky_cube_dir(world_dir: vec3<f32>, yaw: f32) -> vec3<f32> {
    let src = world_to_source(world_dir);
    let c = cos(yaw);
    let s = sin(yaw);
    return normalize(vec3<f32>(c * src.x + s * src.y, -s * src.x + c * src.y, src.z));
}

fn eval_affine(row_u: vec4<f32>, row_v: vec4<f32>, uv1: vec2<f32>, uv2: vec2<f32>, world_pos: vec3<f32>, base_n: vec3<f32>) -> vec2<f32> {
    var src = uv1;
    if (row_u.w > 1.5) {
        src = uv2;
    } else if (row_u.w < 0.5) {
        let sp = world_to_source(world_pos);
        let sn = abs(world_to_source(base_n));
        if (sn.z >= sn.x && sn.z >= sn.y) {
            src = sp.xy / 64.0;
        } else if (sn.x >= sn.y) {
            src = sp.yz / 64.0;
        } else {
            src = sp.xz / 64.0;
        }
    }
    return vec2<f32>(
        dot(row_u.xyz, vec3<f32>(src, 1.0)),
        dot(row_v.xyz, vec3<f32>(src, 1.0)),
    );
}

// The authored tangent belongs to mesh UV0: layers sampling UV2 or the world-planar projection
// (the other `eval_affine` sources) fall back to the screen-derivative frame.
fn layer_tangent(row_u: vec4<f32>, tangent: vec4<f32>) -> vec4<f32> {
    return select(vec4<f32>(0.0), tangent, row_u.w >= 0.5 && row_u.w <= 1.5);
}

fn decode_hemi_oct_normal(rg: vec2<f32>) -> vec3<f32> {
    let xy = vec2<f32>(rg.x + rg.y - 256.0 / 255.0, rg.y - rg.x);
    let z = 1.0 - abs(xy.x) - abs(xy.y);
    return normalize(vec3<f32>(xy, max(z, 0.001)));
}

fn build_tbn(world_pos: vec3<f32>, base_n: vec3<f32>, uv: vec2<f32>, tangent: vec4<f32>) -> mat3x3<f32> {
    // Authored vertex tangent first: Gram-Schmidt against the shading normal with the bitangent
    // `cross(N, T) * sign(w)` (VRF `GetBitangent`). The screen-derivative cotangent frame below
    // is only the fallback for vertices that carry no authored tangent.
    if (dot(tangent.xyz, tangent.xyz) > 0.01) {
        let authored_t = tangent.xyz - base_n * dot(tangent.xyz, base_n);
        let authored_len_sq = dot(authored_t, authored_t);
        if (authored_len_sq > 1e-12) {
            let at = authored_t * inverseSqrt(authored_len_sq);
            let ab = cross(base_n, at) * select(1.0, -1.0, tangent.w < 0.0);
            return mat3x3<f32>(at, ab, base_n);
        }
    }
    // Matches `968dc392:mapSurfaceResponse.ts::tslMappedSurfaceNormal` / `tslTangentFrame` directly
    // in WGSL screen derivatives without flipping bitangent handedness.
    let dp1 = dpdx(world_pos);
    let dp2 = dpdy(world_pos);
    let duv1 = dpdx(uv);
    let duv2 = dpdy(uv);
    let det = duv1.x * duv2.y - duv1.y * duv2.x;
    let handedness = select(1.0, -1.0, det < 0.0);
    let raw_t = (dp1 * duv2.y - dp2 * duv1.y) * handedness;
    let ortho_t = raw_t - base_n * dot(raw_t, base_n);
    let len_sq = dot(ortho_t, ortho_t);
    if (abs(det) <= 1e-12 || len_sq < 1e-12) {
        let up = select(vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(1.0, 0.0, 0.0), abs(base_n.y) > 0.9);
        let fallback_t = normalize(cross(up, base_n));
        let fallback_b = cross(base_n, fallback_t);
        return mat3x3<f32>(fallback_t, fallback_b, base_n);
    }
    let t = ortho_t * inverseSqrt(len_sq);
    let b = cross(base_n, t) * handedness;
    return mat3x3<f32>(t, b, base_n);
}

fn remap_environment_ao(raw_ao: f32, levels: vec4<f32>) -> f32 {
    if (levels.w < 0.5) {
        return raw_ao;
    }
    // CS2 `csgo_environment` `g_vAmbientOcclusionLevels = [min, midtone, max]` (default `[0, 0.5, 1]` -> identity):
    // midtone slider maps to exponent `-log2(1 - mid)` (`0.5 -> 1.0`), then remaps into `[min, max]`.
    let exp_val = -1.442695 * log(max(1e-4, 1.0 - clamp(levels.y, 0.0, 0.9999)));
    let val = pow(clamp(raw_ao, 0.0, 1.0), exp_val);
    return clamp(mix(levels.x, levels.z, val), 0.0, 1.0);
}

fn combine_environment_ao(below: f32, above: f32, weight: f32, comp_combine: f32, comp_replace: f32) -> f32 {
    if (weight <= HB_WEIGHT_CUTOFF) {
        return below;
    }
    return mix(below * mix(1.0, above, weight * comp_combine), above, weight * comp_replace);
}

// Glass-only: 968dc392 blends the pane roughness toward the mapped roughness by the share of
// normal-mapped layers. It no longer gates specular; VRF has no such gate (see step 10).

struct ParallaxResult {
    color: vec3<f32>,
    emission: vec3<f32>,
}

fn parallax_shift(view_ts: vec2<f32>, no_v: f32) -> vec2<f32> {
    return view_ts * pow(clamp(no_v, 0.025, 1.0), -0.3);
}

fn parallax_interior(world_pos: vec3<f32>, base_n: vec3<f32>, uv: vec2<f32>, view_dir: vec3<f32>, outside: vec3<f32>, has_normal0: bool, tangent: vec4<f32>) -> ParallaxResult {
    let tbn_p = build_tbn(world_pos, base_n, uv, tangent);
    let no_v = clamp(dot(view_dir, base_n), 0.025, 1.0);
    let shift = parallax_shift((transpose(tbn_p) * view_dir).xy, no_v);
    var refraction = vec2<f32>(0.0);
    var rough: f32 = 0.0;
    if (has_normal0) {
        let n_tex = textureSampleBias(tex_normal0, samp_repeat, uv, frame.wind_dir_extra.z).rgb;
        let hemi = vec2<f32>(n_tex.x + n_tex.y - 1.00392163, n_tex.x - n_tex.y);
        refraction = normalize(vec3<f32>(hemi, 1.0 - abs(hemi.x) - abs(hemi.y))).xy;
        rough = n_tex.b;
    }
    let a = textureSampleBias(
        tex_layer1,
        samp_repeat,
        uv + shift * mat.parallax_l0.x + refraction * mat.parallax_l0.y,
        mix(mat.parallax_l0.z, mat.parallax_l0.w, rough) + frame.wind_dir_extra.z,
    );
    let b = textureSampleBias(
        tex_layer2,
        samp_repeat,
        uv + shift * mat.parallax_l1.x + refraction * mat.parallax_l1.y,
        mix(mat.parallax_l1.z, mat.parallax_l1.w, rough) + frame.wind_dir_extra.z,
    ).rgb;
    let mask = textureSampleBias(tex_height2, samp_repeat, uv, frame.wind_dir_extra.z).r;
    var r: ParallaxResult;
    r.emission = mix(
        b * mat.parallax_l1_em.rgb * pow(no_v, mat.glass_params.w),
        a.rgb * mat.parallax_l0_em.rgb,
        a.a,
    ) * (1.0 - mask);
    r.color = mix(mix(b, a.rgb, a.a), outside, mask);
    return r;
}

fn eval_directional_lightmap(packed: vec3<f32>, tangent_n: vec3<f32>) -> f32 {
    let min_z = 0.0872;
    let max_xy = sqrt(1.0 - min_z * min_z);
    let raw_xy = packed.rg * 2.0 - 1.0;
    let len_xy = length(raw_xy);
    let xy = raw_xy * (max_xy / max(max_xy, len_xy));
    let z = sqrt(max(1.0 - dot(xy, xy), min_z * min_z));
    return mix(max(dot(vec3<f32>(xy, z), tangent_n), 0.0) / z, 1.0, packed.b);
}

// S_SHADER_QUALITY=1, D_BAKED_LIGHTING_FROM_LIGHTMAP=1.
// w10g2_lightmapped_quality_vrf.vfx:461-490 and w10g2_vertexlit_quality_vrf.vfx:2745-2774.
fn generic_directional_irradiance(irradiance: vec3<f32>, packed: vec3<f32>, tangent_n: vec3<f32>, curvature: f32) -> vec3<f32> {
    let max_xy = 0.996190845966339111328125;
    let raw_xy = packed.xy * 2.0 - 1.0;
    let xy = raw_xy * (max_xy / max(max_xy, length(raw_xy)));
    let z = sqrt(1.0 - dot(xy, xy));
    // Valve smoothstep(0.1, 0.01, curvature) lowers or raises the direction's Z at low curvature.
    let t = saturate((curvature - 0.1) / (0.01 - 0.1));
    let weight = t * t * (3.0 - 2.0 * t) * 0.8;
    let direction = normalize(vec3<f32>(xy, z * mix(1.0, mix(0.1, 2.0, saturate((1.0 - z) * 1.5)), weight)));
    // DXBC cb3[4].x is byte 0x40 of the buffer copied at scenesystem.dll RVA 0x1b0ccc.
    // RVA 0x1af939 writes 0 for the default enabled r_directional_lightmaps.
    let ambient = irradiance * saturate(packed.z);
    return ambient + ((irradiance - ambient) / direction.z) * max(0.0, dot(direction, tangent_n));
}

// CS2 uses the interpolated vertex hash to detect triangles mapped to a
// single lightmap row, column or point. Keep the original UV for sampling.
fn lightmap_vertex_hash(uv: vec2<f32>) -> vec2<f32> {
    let codes = round(uv * lighting.wet_extra.zw);
    let bits = bitcast<vec2<u32>>(codes / 65535.0);
    let a = bits ^ (bits << vec2<u32>(13u));
    let b = a ^ (a >> vec2<u32>(17u));
    let hi = (b ^ (b << vec2<u32>(5u))) >> vec2<u32>(9u);
    return vec2<f32>(hi) * (65535.0 / 8388608.0);
}

// csgo_lightmappedgeneric PS 0x1826 dyn 4, lightmap 8.2. Narrow atlases
// and collapsed charts use one clamped tap instead of the four-tap spline.
fn sample_lightmap_shadows(uv: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>, hash_width: vec2<f32>) -> vec4<f32> {
    let dims = textureDimensions(lm_shadows, 0);
    if (dims.x <= 4096u || min(hash_width.x, hash_width.y) <= 0.1) {
        return textureSampleGrad(lm_shadows, samp_clamp, uv, dx, dy);
    }
    let size = vec2<f32>(dims);
    let texel = uv * size - 0.5;
    let base = floor(texel);
    let f = texel - base;
    let f2 = f * f;
    let f3 = f2 * f;
    let w0 = (1.0 - 3.0 * f + 3.0 * f2 - f3) / 6.0;
    let w1 = (4.0 - 6.0 * f2 + 3.0 * f3) / 6.0;
    let w2 = (1.0 + 3.0 * f + 3.0 * f2 - 3.0 * f3) / 6.0;
    let w3 = f3 / 6.0;
    let g0 = w0 + w1;
    let g1 = w2 + w3;
    // csgo_lightmappedgeneric PS quality one, dyn 4, _21221 and _19629.
    let p0 = (base + (w1 / g0 - vec2<f32>(1.0)) - vec2<f32>(0.5)) / size;
    let p1 = (base + (w3 / g1 + vec2<f32>(1.0)) - vec2<f32>(0.5)) / size;
    let s00 = textureSampleGrad(lm_shadows, samp_clamp, vec2<f32>(p0.x, p0.y), dx, dy);
    let s10 = textureSampleGrad(lm_shadows, samp_clamp, vec2<f32>(p1.x, p0.y), dx, dy);
    let s01 = textureSampleGrad(lm_shadows, samp_clamp, vec2<f32>(p0.x, p1.y), dx, dy);
    let s11 = textureSampleGrad(lm_shadows, samp_clamp, vec2<f32>(p1.x, p1.y), dx, dy);
    return ((s00 * g0.x) * g0.y) + ((s10 * g1.x) * g0.y)
        + ((s01 * g0.x) * g1.y) + ((s11 * g1.x) * g1.y);
}

fn select_channel(s: vec4<f32>, ch: f32) -> f32 {
    if (ch > 2.5) { return s.a; }
    if (ch > 1.5) { return s.b; }
    if (ch > 0.5) { return s.g; }
    return s.r;
}

fn apply_color_matrix(c: vec3<f32>, r0: vec4<f32>, r1: vec4<f32>, r2: vec4<f32>) -> vec3<f32> {
    let v = vec4<f32>(c, 1.0);
    return max(vec3<f32>(dot(r0, v), dot(r1, v), dot(r2, v)), vec3<f32>(0.0));
}

// ── Height blend helpers (1:1 with `mapSceneShaders.ts` tintMaskOf / layerAlbedo / combineLayer) ──
const HB_WEIGHT_CUTOFF: f32 = 0.05;
// 968dc392 mapSceneShaders.ts MAP_SHADER_CONFIG (hb.newBlending path).
const HB_PAINT_REMAP_SCALE: f32 = 1.1;
const HB_PAINT_REMAP_BIAS: f32 = 0.05;
const HB_HEIGHT_SOFTNESS_BIAS: f32 = 0.0125;
const HB_HEIGHT_SOFTNESS_GAIN: f32 = 0.02;

fn hb_paint_remap(p: f32) -> f32 {
    return clamp(p * HB_PAINT_REMAP_SCALE - HB_PAINT_REMAP_BIAS, 0.0, 1.0);
}

// blendHeightSoftness: mip-LOD squared * fwidth(height) scaled by blendDistanceSoftness.
fn hb_height_softness(h_val: f32, coord: vec2<f32>, res: vec2<f32>, distance_softness: f32) -> f32 {
    let x = dpdx(coord) * res;
    let y = dpdy(coord) * res;
    let lod = log2(max(1.0, max(dot(x, x), dot(y, y)))) * 0.5;
    return lod * lod * (fwidth(h_val) + HB_HEIGHT_SOFTNESS_BIAS) * HB_HEIGHT_SOFTNESS_GAIN * distance_softness;
}

// bandWeight: crossfade with high/low paint clamps, modulated by mask_with_height.
fn hb_band_weight(diff: f32, pt: f32, raw_h: f32, soft: f32, mask_with_h: f32) -> f32 {
    let quarter = soft * 0.25;
    let edge = quarter + 0.02;
    let crossfade = clamp(diff / (soft * 2.0) + 0.5, 0.0, 1.0);
    let high = clamp((clamp(pt + diff * 0.1 + 0.2, 0.0, 1.0) - (0.98 - quarter)) / edge, 0.0, 1.0);
    let cf1 = mix(crossfade, 1.0, high);
    let low = clamp((edge - clamp(pt + diff * 0.05 - 0.05, 0.0, 1.0)) / edge, 0.0, 1.0);
    let cf2 = mix(cf1, 0.0, low);
    return clamp(cf2 * mix(0.5, raw_h, mask_with_h) * 2.0, 0.0, 1.0);
}

fn detail_srgb_to_linear(c: vec3<f32>) -> vec3<f32> {
    let x = max(c, vec3<f32>(0.0));
    return select(pow((x + vec3<f32>(0.055)) / 1.055, vec3<f32>(2.4)), x / 12.92, x <= vec3<f32>(0.04045));
}

// tslDetailOverlay (968dc392 mapSurfaceResponse.ts): overlay in encoded albedo space, detail * 0.9961.
fn detail_overlay(albedo: vec3<f32>, detail: vec3<f32>, gamma22: bool) -> vec3<f32> {
    let safe = max(albedo, vec3<f32>(0.0));
    let enc = select(hb_linear_to_srgb(safe), pow(safe, vec3<f32>(1.0 / 2.2)), gamma22);
    let c = detail * 0.9961;
    let low = c * enc * 2.0;
    let high = vec3<f32>(1.0) - (vec3<f32>(1.0) - c) * (vec3<f32>(1.0) - enc) * 2.0;
    let ov = max(select(low, high, enc >= vec3<f32>(0.5)), vec3<f32>(0.0));
    if (gamma22) {
        return pow(ov, vec3<f32>(2.2));
    }
    return detail_srgb_to_linear(ov);
}

// Environment blend, original height-range variant. The endpoints come
// from the extrema of both materials. The upper band has a signed
// thickness, so the transition direction can differ from the paint ramp.
// The third layer compares to the first two bands before normalizing.
struct HbGround {
    h: f32,
    centered: f32,
    low: f32,
    high: f32,
}

fn hb_ground(raw: f32, band: vec4<f32>, extra: f32, softness: f32) -> HbGround {
    let zero = band.y + extra * 0.5;
    let scale = band.x + softness;
    return HbGround((raw - zero) * scale, raw - zero, -zero * scale, (1.0 - zero) * scale);
}

struct HbRelief {
    h: f32,
    centered: f32,
    local: f32,
}

fn hb_relief(base: HbGround, raw: f32, band: vec4<f32>, extra: f32, softness: f32, paint: f32) -> HbRelief {
    let zero = band.y + extra * 0.5;
    let full = band.x + softness;
    let thickness = full - 2.0 * softness;
    let scale = select(thickness, 1e-4, thickness == 0.0);
    let bias = mix(base.low - (1.0 - zero) * full - softness, base.high + zero * full, paint);
    let local = (raw - zero) * scale;
    return HbRelief(local + bias, raw - zero, local);
}

fn hb_relief_border(shape: vec4<f32>, layer: vec4<f32>, paint: f32, base: HbGround, top: HbRelief, softness: f32, mask: f32) -> vec2<f32> {
    if (layer.w <= 0.0) { return vec2<f32>(0.0); }
    let lb = base.h + base.centered * shape.z;
    let ub = top.h - (top.centered + 1.0) * shape.z;
    let falloff = saturate(paint * 10.0) * saturate((1.0 - paint) * 10.0);
    let width = softness + shape.z;
    let a = vec2<f32>(lb, ub + (shape.y + shape.w) * falloff);
    let b = vec2<f32>(lb + (shape.y - shape.w) * falloff, ub);
    let l = max(a - max(a.x, a.y) + width, vec2<f32>(0.0));
    let r = max(b - max(b.x, b.y) + width, vec2<f32>(0.0));
    let amount = (l.y / (l.x + 0.001 + l.y)) * ((r.x + 0.001) / (r.x + 0.001 + r.y));
    return saturate(layer.xy * mask * 2.0) * amount;
}

// blendBand carry state: weight, signed paint, carried signed paint, under height, height difference.
struct HbBand { w: f32, s_raw: f32, s_carry: f32, under: f32, diff: f32 }

fn hb_blend_band(prev: HbBand, pt: f32, raw_h: f32, band: vec4<f32>, underlying: f32, soft: f32) -> HbBand {
    var o = HbBand(0.0, 0.0, 0.0, prev.under, 0.0);
    if (pt > 0.0) {
        let sp = pt * 2.0 - 1.0;
        let h = (raw_h - band.y) * band.x + sp + max(prev.s_raw, 0.0);
        let diff = h - mix(prev.s_carry, prev.under, underlying);
        let w = hb_band_weight(diff, pt, raw_h, soft, band.w);
        o.w = w;
        o.diff = diff;
        o.s_raw = sp;
        if (w > HB_WEIGHT_CUTOFF) {
            o.s_carry = sp * w;
            o.under = mix(prev.under, max(prev.under, h), w);
        }
    }
    return o;
}

fn hb_tint_mask(h: f32, m: vec4<f32>) -> f32 {
    return clamp(((h - 0.5) * m.x + 0.5) * m.y, 0.0, 1.0);
}

fn hb_linear_to_srgb(c: vec3<f32>) -> vec3<f32> {
    let x = max(c, vec3<f32>(0.0));
    return select(1.055 * pow(x, vec3<f32>(1.0 / 2.4)) - 0.055, x * 12.92, x <= vec3<f32>(0.0031308));
}

fn hb_layer_albedo(rgb: vec3<f32>, t_mask: f32, layer: u32, model_tint: f32, inst: vec3<f32>) -> vec3<f32> {
    let c = vec4<f32>(rgb, 1.0);
    let r = layer * 3u;
    let corrected = vec3<f32>(dot(mat.correct_rows[r], c), dot(mat.correct_rows[r + 1u], c), dot(mat.correct_rows[r + 2u], c));
    var tr0 = mat.tinted_m0_r0; var tr1 = mat.tinted_m0_r1; var tr2 = mat.tinted_m0_r2;
    if (layer == 1u) { tr0 = mat.tinted_m1_r0; tr1 = mat.tinted_m1_r1; tr2 = mat.tinted_m1_r2; }
    if (layer == 2u) { tr0 = mat.tinted_m2_r0; tr1 = mat.tinted_m2_r1; tr2 = mat.tinted_m2_r2; }
    let tinted = vec3<f32>(dot(tr0, c), dot(tr1, c), dot(tr2, c));
    let albedo = mix(corrected, tinted, t_mask);
    let amount = mat.pbr_params.z * (1.0 - min(min(inst.r, inst.g), inst.b)) * t_mask * model_tint;
    let hue = normalize(max(inst, vec3<f32>(0.001)));
    let luma = dot(albedo, LUMA);
    let level = min(luma / max(dot(hue, LUMA), 1e-5), luma * 3.0 * max(max(inst.r, inst.g), inst.b));
    return clamp(mix(albedo, hue * level, amount), vec3<f32>(0.0), vec3<f32>(1.0));
}

// 968dc392 mapSceneShaders.ts ovAmt: per-layer overlay amount from tint mask, mask/layer strength and layer share.
fn hb_overlay_amount(t_mask: f32, m_str: f32, l_str: f32, share: f32) -> f32 {
    let m = select(1.0 - t_mask, t_mask, m_str > 0.0);
    return mix(1.0, m, abs(m_str)) * l_str * share;
}

// 968dc392 mapSceneShaders.ts overlay contrast factor; ov_col is the sRGB-decoded overlay sample.
fn hb_overlay_factor(ov_col: vec3<f32>, darkness: f32, brightness: f32) -> vec3<f32> {
    let overlay = ov_col * 2.0 - vec3<f32>(1.0);
    let bright_term = (vec3<f32>(1.0) - pow(max(vec3<f32>(1.0) - max(vec3<f32>(0.0), overlay), vec3<f32>(1e-9)), vec3<f32>(brightness))) * brightness;
    let dark_term = (pow(max(vec3<f32>(1.0) + min(vec3<f32>(0.0), overlay), vec3<f32>(1e-9)), vec3<f32>(darkness)) - vec3<f32>(1.0)) * darkness;
    return max(vec3<f32>(0.0), vec3<f32>(1.0) + bright_term + dark_term);
}

// VRF `surface_height_blend.slang` new-blending seam border band (968dc392 `mapWetness.ts::tslNewBorder`):
// paint scale 5, width attenuation 0.01, transition max 4 are the reference's `WETNESS_CONFIG.border`.
fn hb_new_border(shape: vec4<f32>, layer: vec4<f32>, paint: f32, difference: f32, height_scale: f32, softness: f32, weight: f32, mask: f32) -> vec2<f32> {
    if (layer.w <= 0.0 || shape.y <= 0.0) { return vec2<f32>(0.0); }
    let transition = clamp(paint * 5.0, 0.0, 1.0) * clamp((1.0 - paint) * 5.0, 0.0, 1.0);
    let spread = shape.y * (0.5 + height_scale * 0.5) * transition;
    // Zero authored softness collapses `smoothstep` to equal edges (0/0 = NaN); NaN then poisons
    // albedo/roughness of every pixel on the seam and tone-maps to pure white.
    let width = max(softness + shape.z, 1e-4);
    let band = (1.0 - smoothstep(spread - width, spread + width, abs(difference + shape.w)))
        * (1.0 - clamp(width / max(shape.y, 1e-5) * 0.01, 0.0, 1.0));
    let layer_amount = clamp(layer.xy * mask * 2.0, vec2<f32>(0.0), vec2<f32>(1.0));
    let amount = band * clamp(transition * mix(4.0, 1.0, clamp(width * 0.5, 0.0, 1.0)), 0.0, 1.0)
        * mix(layer_amount.x, layer_amount.y, weight);
    return vec2<f32>(amount);
}

// 968dc392 `mapSceneShaders.ts::tintBorder` (`g_nLayerBorderColorMode`: 0 multiply, 1 replace, 2 mod2x, 3 hue).
fn hb_tint_border(color: vec3<f32>, border_col: vec4<f32>, amount: f32, mask: f32) -> vec3<f32> {
    if (border_col.w < 0.0 || amount <= 0.0) { return color; }
    if (border_col.w == 3.0) {
        let hue_vec = normalize(max(border_col.rgb, vec3<f32>(0.001)));
        let luma = dot(color, LUMA);
        let level = min(luma / max(dot(hue_vec, LUMA), 1e-5), luma * 3.0 * max(border_col.r, max(border_col.g, border_col.b)));
        return mix(color, clamp(mix(color, hue_vec * level, mask), vec3<f32>(0.0), vec3<f32>(1.0)), amount);
    }
    if (border_col.w == 1.0) { return mix(color, border_col.rgb, amount * mask); }
    let mult = select(1.0, 2.0, border_col.w == 2.0);
    return color * mix(vec3<f32>(1.0), border_col.rgb * mult, amount * mask);
}

fn hb_combine(color: vec3<f32>, upper: vec3<f32>, weight: f32, overlay: f32, replace: f32) -> vec3<f32> {
    let composite = select(0.0, weight, weight > HB_WEIGHT_CUTOFF);
    var overlaid = color;
    if (overlay > 0.0) {
        overlaid = color * mix(vec3<f32>(1.0), hb_linear_to_srgb(upper) * 2.0, composite * overlay);
    }
    return mix(overlaid, upper, composite * replace);
}

// ── Foliage Wind Vertex Displacement (CS2 `csgo_foliage_vulkan_60_vs`) ───────────────────

fn sample_signed_wind_noise(p: vec3<f32>) -> vec3<f32> {
    return textureSampleLevel(tex_foliage_vol, samp_repeat, p, 0.0).rgb * 2.0 - vec3<f32>(1.0);
}

fn eval_foliage_wind_offset(source_pos: vec3<f32>, paint: vec4<f32>) -> vec3<f32> {
    let flags1 = mat.flags.y;
    let t = frame.eye_pos.w;
    let wind_dir = normalize(vec3<f32>(frame.opaque_flags.z, frame.opaque_flags.w, frame.wind_dir_extra.x) + vec3<f32>(1e-5, 0.0, 0.0));
    // An explicitly calm env_wind (0) stays still; maps without one get the CPU default.
    let wind_str = max(frame.opaque_flags.y, 0.0);

    if ((flags1 & 1u) != 0u) {
        // Sway + Flutter mode
        let sw = mat.foliage_wind0;
        let fl = mat.foliage_wind1;
        let height = paint.y * 2.0 - 1.0;
        let sway_uv = (source_pos + vec3<f32>(100.0, 0.0, 50.0) * height) * vec3<f32>(0.00075, 0.00075, 0.00005) * sw.z
            + vec3<f32>(-0.3, 0.0, -0.03) * sw.y * t;
        let raw_mask = textureSampleLevel(tex_foliage_vol, samp_repeat, sway_uv * vec3<f32>(0.4, 0.4, 0.125), 0.0).b;
        let mask = clamp(raw_mask * raw_mask * 1.5, 0.0, 1.0);
        let noise = sample_signed_wind_noise(sway_uv).xy;
        let sway_dir = vec3<f32>(noise, noise.y * 0.5) * 0.5;
        let sway = (sway_dir * mask + wind_dir) * pow(max(paint.x, 0.001), sw.w) * wind_str * (sw.x * 150.0) * mask;

        let fl_uv = (source_pos + vec3<f32>(10.0, 5.0, 5.0) * height) * vec3<f32>(0.0025, 0.0025, 0.0005) * fl.z
            + vec3<f32>(-0.35, 0.0, 0.1) * fl.y * t;
        let flutter = sample_signed_wind_noise(fl_uv) * (wind_dir + sway_dir) * wind_str * (fl.x * 25.0) * pow(max(paint.z, 0.001), fl.w);
        let sag = (length(sway.xy) + length(flutter.xy)) * 0.314;
        return sway + flutter - vec3<f32>(0.0, 0.0, sag);
    }

    if ((flags1 & 2u) != 0u) {
        // 2-layer Noise mode
        let use_env = (flags1 & 4u) != 0u;
        let s0 = sample_signed_wind_noise(source_pos * mat.foliage_wind0.xyz * 0.001 + mat.foliage_wind1.xyz * t);
        let g0 = select(s0, s0 * mix(0.33, 1.0, dot(s0, wind_dir)) * wind_str, use_env);
        let o0 = g0 * mat.foliage_wind0.w * pow(max(paint.x, 0.001), mat.foliage_wind1.w);

        let s1 = sample_signed_wind_noise(source_pos * mat.foliage_wind2.xyz * 0.001 + mat.foliage_wind3.xyz * t);
        let g1 = select(s1, s1 * mix(0.33, 1.0, dot(s1, wind_dir)) * wind_str, use_env);
        let o1 = g1 * mat.foliage_wind2.w * pow(max(paint.z, 0.001), mat.foliage_wind3.w);
        return o0 + o1;
    }

    return vec3<f32>(0.0);
}

// ── Local IBL (Octahedral Atlas + 3D Lookup Grid + OBB Parallax + BRDF LUT) ──────────────

fn octahedron_uv(dir: vec3<f32>) -> vec2<f32> {
    let p = dir / max(dot(abs(dir), vec3<f32>(1.0)), 1e-5);
    let signs = vec2<f32>(select(-1.0, 1.0, p.x >= 0.0), select(-1.0, 1.0, p.y >= 0.0));
    let folded = (vec2<f32>(1.0) - abs(vec2<f32>(p.y, p.x))) * signs;
    let oct = select(p.xy, folded, p.z < 0.0);
    return oct * 0.375 + vec2<f32>(0.5);
}

fn sample_sky_env(world_dir: vec3<f32>, lod: f32) -> vec3<f32> {
    if (frame.ground_color.w > 0.5) {
        let cd = to_sky_cube_dir(world_dir, frame.backdrop_intensity.w);
        return max(
            textureSampleLevel(sky_cube, samp_clamp, cd, clamp(lod, 0.0, frame.render_params.w)).rgb * frame.backdrop_intensity.rgb,
            vec3<f32>(0.0),
        );
    }
    return mix(frame.ground_color.rgb, frame.sky_color.rgb, clamp(world_dir.y * 0.5 + 0.5, 0.0, 1.0));
}

struct IblSample {
    color: vec3<f32>,
    normalization: vec4<f32>,
    coverage: f32,
};

const IBL_STANDARD: u32 = 0u;
const IBL_WET: u32 = 1u;
const IBL_GENERIC: u32 = 2u;

fn sample_local_ibl_detailed(world_pos: vec3<f32>, world_refl: vec3<f32>, roughness_in: f32, mode: u32) -> IblSample {
    let generic = mode == IBL_GENERIC;
    let normalized = mode != IBL_STANDARD;
    let roughness = clamp(roughness_in, 0.0, 1.0);
    var result = vec3<f32>(0.0);
    var norm_sh = vec4<f32>(0.0);
    // Lightmapped PS sid 6150 dyn 4 :2281-2283 seeds the accumulated weight.
    var remaining = select(1.0, 1.0 - 0.00999999977648258209228515625, generic);

    if (lighting.ibl_flags.x > 0.5) {
        let p = world_to_source(world_pos);
        let dir = world_to_source(world_refl);
        let cell_f = floor((p - lighting.ibl_origin_cell.xyz) / max(lighting.ibl_origin_cell.w, 1e-3));
        let dims = lighting.ibl_grid_meta.xyz;

        if (all(cell_f >= vec3<f32>(0.0)) && all(cell_f < dims)) {
            let cell = vec3<i32>(cell_f);
            let entry = textureLoad(ibl_grid, cell, 0);
            let offset = entry.x;
            let count = min(entry.y, 16u);
            let cols = max(lighting.ibl_grid_meta.w, 1.0);
            let max_mip = lighting.ibl_flags.y;
            let mip_level = sqrt(roughness) * max_mip;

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
                var weight = min(edge.x, min(edge.y, edge.z));
                if (weight <= 0.0) {
                    continue;
                }
                if (normalized) {
                    weight = weight * weight * (3.0 - 2.0 * weight);
                }

                var corrected = dir;
                if (generic) {
                    // Lightmapped PS sid 6150 dyn 4 :2345-2352.
                    let ray = vec3<f32>(dot(row_x, dir), dot(row_y, dir), dot(row_z, dir));
                    let exit = max((pr.proj_maxs_fade2.xyz - q) / ray, (pr.proj_mins_fade1.xyz - q) / ray);
                    let projected = q - capture + ray * abs(min(exit.x, min(exit.y, exit.z)));
                    let sample_dir = mix(projected, ray, roughness);
                    corrected = row_x * sample_dir.x + row_y * sample_dir.y + row_z * sample_dir.z;
                } else if (roughness < 1.0) {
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
                            let world_hit = select(
                                row_x * hit.x + row_y * hit.y + row_z * hit.z,
                                hit,
                                axis_aligned,
                            );
                            corrected = mix(normalize(world_hit), dir, roughness);
                        }
                    }
                }

                let slice = select(pr.mins_slice.w, -pr.mins_slice.w - 1.0, axis_aligned);
                let tile = vec2<f32>(slice % cols, floor(slice / cols));
                let atlas_uv = (tile + octahedron_uv(corrected)) / cols;
                let tile_col = textureSampleLevel(ibl_atlas, samp_clamp, atlas_uv, mip_level).rgb;

                let contrib = remaining * weight;
                result = result + tile_col * contrib;
                norm_sh = norm_sh + pr.normalization * contrib;
                remaining = remaining * (1.0 - weight);

                samples = samples + 1u;
                if (remaining < 0.01 || (!normalized && samples >= 2u)) {
                    break;
                }
            }
        }
    }

    let coverage = 1.0 - remaining;
    if (normalized) {
        if (coverage > 0.0) {
            result = result / coverage;
            norm_sh = norm_sh / coverage;
            remaining = 0.0;
        }
    }

    if (remaining > 0.0) {
        result = result + sample_sky_env(world_refl, roughness * frame.render_params.w) * remaining;
    }

    return IblSample(result, norm_sh, coverage);
}

fn specular_dominant_dir(n: vec3<f32>, view: vec3<f32>, roughness: f32) -> vec3<f32> {
    let r2 = roughness * roughness; // :1665 _17225
    let s = saturate(1.0 - r2); // :1666 _20711
    return normalize(mix(n, reflect(-view, n), vec3<f32>(s * (sqrt(s) + r2)))); // :1722
}

// ── Baked Local Lights (Barn / Omni / Rect / Spot + Cookies) ─────────────────────────────

fn soft_edge(p: vec2<f32>, core: vec2<f32>, roundness: f32) -> f32 {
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

fn project_cookie(layer: i32, ndc: vec2<f32>) -> vec3<f32> {
    let uv = vec2<f32>(-ndc.x, ndc.y) * vec2<f32>(0.5, -0.5) + vec2<f32>(0.5);
    return textureSampleLevel(light_cookies, samp_clamp, clamp(uv, vec2<f32>(0.0), vec2<f32>(1.0)), layer - 1, 0.0).rgb;
}

struct LocalLightsOut {
    diffuse: vec3<f32>,
    specular: vec3<f32>,
    transmitted: vec3<f32>,
};

fn eval_baked_local_lights(
    world_pos: vec3<f32>,
    normal: vec3<f32>,
    spec_normal: vec3<f32>, // wet n2 (`w9c2b_env_wet_vrf.vfx:1605,1621`); == normal when dry
    sheen: f32, // _17119 (`w9c2b:952`, blend `:1231` puddle_scatter); 0 when dry
    view_dir: vec3<f32>,
    roughness: f32,
    f0: vec3<f32>,
    shadow_sample: vec4<f32>,
    has_transmissive: bool,
    trans_normal: vec3<f32>,
    generic_specular: bool,
) -> LocalLightsOut {
    let count = min(u32(lighting.ibl_flags.w + 0.5), MAX_ACTIVE_LOCAL_LIGHTS);
    let cluster = local_light_cluster(world_pos);
    let iter_count = select(count, min(count, LIGHT_CLUSTER_MAX), cluster >= 0);
    var diffuse = vec3<f32>(0.0);
    var specular = vec3<f32>(0.0);
    var transmitted = vec3<f32>(0.0);
    let ndotv = max(0.0, dot(spec_normal, view_dir));

    for (var k: u32 = 0u; k < iter_count; k = k + 1u) {
        let i = local_light_slot(cluster, k);
        if (i >= count) { break; }
        let lt = local_lights[i];
        let weight = lt.weight_pad.x;
        if (weight <= 0.0) { continue; }

        let ch = i32(round(lt.color_shadow.w));
        var vis: f32 = 1.0;
        if (ch >= 0 && frame.sky_color.w > 0.5) {
            var occ: f32 = shadow_sample.x;
            if (ch == 1) { occ = shadow_sample.y; }
            else if (ch == 2) { occ = shadow_sample.z; }
            else if (ch >= 3) { occ = shadow_sample.w; }
            vis = 1.0 - clamp(occ, 0.0, 1.0);
        }
        let orig_light_idx = i32(round(lt.weight_pad.z));
        if (orig_light_idx >= 0) {
            vis = vis * sample_local_shadow_atlas(orig_light_idx, world_pos, normal);
        }
        if (vis <= 0.0) { continue; }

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
                    * inv_proj / max(vec2<f32>(lt.right_half_w.w, lt.up_half_h.w), vec2<f32>(1e-5));
                let xy = abs(ndc);
                if (max(xy.x, xy.y) < 1.0) {
                    let z = select(depth / range, (depth * (near_p + range)) / (range * (near_p + depth)), near_p > 0.0);
                    let far_fade = select(1.0, smoothstep(0.0, 1.0, (1.0 - z) * lt.soft_skirts.z), lt.soft_skirts.z > 0.0);
                    let near_fade = select(1.0, smoothstep(0.0, 1.0, z * lt.soft_skirts.w), lt.soft_skirts.w > 0.0);
                    let fade = far_fade * near_fade;
                    if (cookie_layer > 0) {
                        cookie = project_cookie(cookie_layer, ndc);
                    } else {
                        cookie = vec3<f32>(soft_edge(xy, lt.soft_skirts.xy, lt.cone_rough.z));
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
            // Omni (1) / Rect (2) / Spot (3)
            let d2 = dot(delta, delta);
            if (d2 < range * range && d2 >= 1e-8) {
                let dist = sqrt(d2);
                light_dir = -delta / dist;
                var angle: f32 = 1.0;
                if (lt.cone_rough.y > 0.0) {
                    var cone_delta = delta;
                    if (lt.proj_seg.w > 0.0) {
                        let axis_t = clamp(dot(delta, lt.right_half_w.xyz), -lt.proj_seg.w, lt.proj_seg.w);
                        cone_delta = delta - lt.right_half_w.xyz * axis_t;
                    }
                    let cos_a = dot(normalize(cone_delta), lt.dir_kind.xyz);
                    angle = clamp(cos_a * lt.cone_rough.y + lt.cone_rough.x, 0.0, 1.0);
                }
                if (kind == 2 && dot(delta, lt.dir_kind.xyz) <= 0.0) {
                    angle = 0.0;
                }
                if (lt.falloff_gates.x + lt.falloff_gates.y + lt.falloff_gates.z > 0.0) {
                    let cd = max(dist, 1.0);
                    atten = angle / max(dot(lt.falloff_gates.xyz, vec3<f32>(1.0, cd, cd * cd)), 1.0);
                } else {
                    let skirt = lt.soft_skirts.z;
                    let fade = select(1.0, smoothstep(0.0, 1.0, (1.0 - dist / range) * skirt), skirt > 0.0);
                    atten = (angle * fade) / max(d2, 1.0);
                }
                if (kind == 2 && cookie_layer > 0 && lt.right_half_w.w > 0.0 && lt.up_half_h.w > 0.0) {
                    let ndc = vec2<f32>(dot(delta, lt.right_half_w.xyz), dot(delta, lt.up_half_h.xyz))
                        / vec2<f32>(lt.right_half_w.w, lt.up_half_h.w);
                    if (dot(delta, lt.dir_kind.xyz) <= 0.0 || any(abs(ndc) >= vec2<f32>(1.0))) {
                        atten = 0.0;
                    } else {
                        cookie = project_cookie(cookie_layer, ndc);
                    }
                }
            }
        }

        if (atten <= 0.0 || all(cookie == vec3<f32>(0.0))) { continue; }

        let rad = lt.color_shadow.rgb * cookie * (atten * vis * weight);
        if (has_transmissive) {
            let back_nol = clamp(-dot(trans_normal, light_dir), 0.0, 1.0);
            transmitted = transmitted + rad * back_nol;
        }

        let ndotl = max(0.0, dot(normal, light_dir)); // :1606 _13812 (base normal)
        if (ndotl <= 0.0 && sheen <= 0.0) { continue; }

        if ((gates & 1) != 0) {
            var l_diff = ndotl; // :1607
            if (sheen > 0.0) { // :1609-1613 wet sheen diffuse
                let l_n2l = dot(spec_normal, light_dir); // :1611
                let l_s = saturate(sheen); // :1612
                l_diff = mix(ndotl, (((0.5 + (ndotl * 0.5)) + pow(1.0 - saturate(l_n2l), 4.0)) * saturate((l_n2l + 0.2) * 4.0)) * saturate(mix(dot(mix(normal, spec_normal, vec3<f32>(10.0)), light_dir), 1.0, l_s)), l_s); // :1613
            }
            diffuse = diffuse + rad * l_diff; // :1628
        }
        if ((gates & 2) != 0) {
            // Valve barn-light lobe `w9c2b_env_wet_vrf.vfx:1619-1627` (blend `:1791-1799`, complex `:1365`): plain light
            // vector `_11182` (:1484/:1489, no representative point / area normalisation), r = max(_21818, light._m11).
            let l_r = max(roughness, lt.cone_rough.w); // :1619
            let h = normalize(light_dir + view_dir); // :1620
            let ndoth = dot(h, spec_normal); // :1621 dot(H, n2)
            let l_ldoth = max(0.0, dot(light_dir, h)); // :1622
            if (generic_specular) {
                // csgo_lightmappedgeneric quality one, dyn 4 (_9842, _24199).
                // Local lights share the sun BRDF but have their own roughness floor.
                let brdf = csgo_sun_fresnel(f0, l_ldoth) * csgo_sun_ggx(l_r, ndoth, ndotl, ndotv);
                specular += brdf * ndotl * rad;
            } else {
                let l_r4 = (l_r * l_r) * (l_r * l_r); // :1624-1625
                let l_d = ((ndoth * ndoth) * (l_r4 - 1.0)) + 1.0; // :1626
                specular = specular + (f0 * (l_r4 / (((l_d * l_d) * (l_ldoth * l_ldoth)) * ((l_r * 4.0) + 2.0)))) * ndotl * rad; // :1627
            }
        }
    }

    return LocalLightsOut(diffuse, specular, transmitted);
}

// ── Gradient + Cubemap Atmospheric Fog ───────────────────────────────────────────────────

fn fog_height_amount(h_band: vec3<f32>, altitude: f32) -> f32 {
    if (h_band.z <= 0.0) { return 1.0; }
    let base = max(h_band.x + h_band.y * altitude, 0.0);
    return clamp(pow(base, max(h_band.z, 1e-6)), 0.0, 1.0);
}

struct FogLayers {
    gradient: f32,
    cube_amount: f32,
    cube_color: vec3<f32>,
};

fn eval_fog_layers(world_pos: vec3<f32>, eye_pos: vec3<f32>) -> FogLayers {
    let ray = world_pos - eye_pos;
    let world_scale = lighting.grad_fog_height.w;
    let dist = length(ray) * world_scale;
    let altitude = world_pos.y * world_scale + lighting.grad_fog_color.w;

    var gradient: f32 = 0.0;
    if (lighting.grad_fog.z > 0.0) {
        let t = clamp(lighting.grad_fog.x + lighting.grad_fog.y * dist, 0.0, 1.0);
        gradient = pow(t, max(lighting.grad_fog.w, 1e-6))
            * fog_height_amount(lighting.grad_fog_height.xyz, altitude)
            * lighting.grad_fog.z;
    }

    var fog = FogLayers(gradient, 0.0, vec3<f32>(0.0));

    let dist_in = lighting.cube_fog.x + lighting.cube_fog.y * dist;
    if (lighting.cube_fog.w > 0.0 && dist_in > 0.0 && dist > 0.0 && lighting.wet_extra.y > 0.5) {
        let h_amt = fog_height_amount(lighting.cube_fog_height.xyz, altitude);
        if (h_amt > 0.0) {
            let raw_amt = clamp(pow(dist_in, max(lighting.cube_fog.z, 1e-6)), 0.0, 1.0) * h_amt;
            let opac = raw_amt * lighting.cube_fog.w;
            // Matches `968dc392:mapAtmosphereShader.ts`: `max_lod * clamp(1 - raw_amt * fog_lod, 0, 1)`.
            let lod = lighting.cube_fog_intensity.w * clamp(1.0 - raw_amt * lighting.cube_fog_height.w, 0.0, 1.0);
            let cube_dir = normalize(vec3<f32>(
                dot(lighting.fog_cube_r0.xyz, ray),
                dot(lighting.fog_cube_r1.xyz, ray),
                dot(lighting.fog_cube_r2.xyz, ray),
            ));
            let cube_col = textureSampleLevel(fog_cube, samp_clamp, cube_dir, lod).rgb * lighting.cube_fog_intensity.rgb;
            fog.cube_amount = opac;
            fog.cube_color = cube_col;
        }
    }

    return fog;
}

fn eval_map_fog(world_pos: vec3<f32>, eye_pos: vec3<f32>) -> vec4<f32> {
    let fog = eval_fog_layers(world_pos, eye_pos);
    let scatter = mix(lighting.grad_fog_color.rgb * fog.gradient, fog.cube_color, fog.cube_amount);
    return vec4<f32>(scatter, (1.0 - fog.gradient) * (1.0 - fog.cube_amount));
}

// ── Water Shading (`csgo_water_fancy` & `csgo_water` flow) ───────────────────────────────

fn linearize_opaque_depth(raw_d: f32) -> f32 {
    let n = frame.opaque_info.z;
    let f = frame.opaque_info.w;
    return (n * f) / max(mix(f, n, raw_d), 1e-6);
}

// Tangent frame of a water surface whose waves are authored in the Source XY plane: T follows
// Source +X, B follows Source +Y (world -Z) and both tilt with the surface, so sloped and
// vertical flow water (waterfalls) shade around their own normal instead of a flat Y-up one.
fn water_surface_frame(n: vec3<f32>) -> mat3x3<f32> {
    var t = vec3<f32>(1.0, 0.0, 0.0) - n * n.x;
    if (dot(t, t) < 1e-4) {
        t = vec3<f32>(0.0, 0.0, -1.0) + n * n.z;
    }
    t = normalize(t);
    return mat3x3<f32>(t, cross(n, t), n);
}

// csgo_water_fancy PS static 92/860. The depth texture uses g_sPointClamp.
fn fancy_water_point_depth(uv: vec2<f32>) -> f32 {
    let extent = vec2<i32>(textureDimensions(opaque_depth));
    let pixel = clamp(vec2<i32>(floor(uv * vec2<f32>(extent))), vec2<i32>(0), extent - 1);
    return textureLoad(opaque_depth, pixel, 0).r;
}

fn water_reflection_uv(view_pos: vec3<f32>) -> vec2<f32> {
    let clip = frame.proj * vec4<f32>(view_pos, 1.0);
    return (clip.xy / clip.w) * vec2<f32>(0.5, -0.5) + vec2<f32>(0.5);
}

// PS static 92/860 uses four unrolled probes per batch. The state transition
// stops at the first accepted probe, so a single loop preserves the hit order.
fn fancy_water_ssr(in: VertexOutput, surface_normal: vec3<f32>, view_dir: vec3<f32>, fallback: vec3<f32>) -> vec3<f32> {
    let view_forward = -vec3<f32>(frame.view[0].z, frame.view[1].z, frame.view[2].z);
    let view_fade = saturate((view_forward.y + 0.75) * 4.0);
    let steps = u32(mat.water_ssr.x * view_fade);
    if steps == 0u {
        return fallback;
    }

    let noise_dims = textureDimensions(tex_layer2);
    let noise_pixel = vec2<u32>(in.clip_pos.xy) & (noise_dims - 1u);
    let noise = textureLoad(tex_layer2, vec2<i32>(noise_pixel), 0).r;
    let jitter = (noise - 0.5) * 2.0 * mat.water_ssr_ext.x;
    let max_thickness = mat.water_ssr.z + jitter;
    let distortion = vec2<f32>(view_dir.x, -view_dir.z) / view_dir.y;
    let source_xy = vec2<f32>(in.world_pos.x, -in.world_pos.z);
    let wave_uv = (source_xy + distortion * (0.5 - mat.water_flow0.w)) * 0.033333335;
    let dx = dpdx(wave_uv);
    let dy = dpdy(wave_uv);
    let distance_effect = 0.5 * pow(max(dot(dx, dx), dot(dy, dy)), 0.1) * mat.water_ssr_ext.w;
    let water_normal = normalize(surface_normal * vec3<f32>(3.0, 1.0, 3.0));
    let facing = saturate(dot(view_dir, water_normal));
    let ray_normal_world = normalize(surface_normal * vec3<f32>(6.0, 1.0, 6.0));
    let ray_normal = normalize((frame.view * vec4<f32>(ray_normal_world, 0.0)).xyz * vec3<f32>(1.0, 2.0, 2.0));

    var position = (frame.view * vec4<f32>(in.world_pos, 1.0)).xyz;
    let ray = normalize(reflect(normalize(position), ray_normal));
    var step_size = (mat.water_ssr.y + jitter) / (1.0 + distance_effect * 2.0) * mix(20.0, 1.0, facing);
    var previous_uv = water_reflection_uv(position);
    var previous_difference = 0.0;
    for (var step_index = 1u; step_index <= steps; step_index += 1u) {
        step_size *= 1.15;
        position += ray * step_size;
        let uv = water_reflection_uv(position);
        let difference = -position.z - linearize_opaque_depth(fancy_water_point_depth(uv));
        if difference >= 0.0 && difference < max_thickness * step_size {
            let fraction = saturate(difference / (difference - previous_difference));
            let hit_uv = mix(uv, previous_uv, fraction);
            let progress = (f32(step_index) - fraction) / f32(steps);
            let weight = saturate(1.0 - pow(progress, 4.0)) * saturate(hit_uv.y * 8.0) * saturate(view_fade * 2.0);
            let offset = progress * 0.00390625;
            let taps = array(
                hit_uv - vec2<f32>(offset),
                hit_uv + vec2<f32>(0.001953125, -offset),
                hit_uv + vec2<f32>(-offset, 0.001953125),
                hit_uv + vec2<f32>(0.001953125),
            );
            let reflection =
                textureSampleLevel(opaque_color, samp_clamp, saturate(taps[0]), 0.0).rgb * 0.4444443881511688
                + textureSampleLevel(opaque_color, samp_clamp, saturate(taps[1]), 0.0).rgb * 0.2222221940755844
                + textureSampleLevel(opaque_color, samp_clamp, saturate(taps[2]), 0.0).rgb * 0.2222221940755844
                + textureSampleLevel(opaque_color, samp_clamp, saturate(taps[3]), 0.0).rgb * 0.1111110970377922;
            let luma = dot(reflection, vec3<f32>(0.2125, 0.7154, 0.0721));
            let boost = normalize(reflection + vec3<f32>(0.001))
                * max(0.0, luma - mat.water_ssr_ext.y) * mat.water_ssr_ext.z;
            return mix(fallback, (reflection + boost) * mat.water_ssr.w, weight);
        }
        previous_uv = uv;
        previous_difference = difference;
    }
    return fallback;
}

fn shade_water(
    in: VertexOutput,
    base_n: vec3<f32>,
    view_dir: vec3<f32>,
    sun_dir: vec3<f32>,
    baked_irr: vec3<f32>,
    sun_vis: f32,
) -> vec4<f32> {
    let flags0 = mat.flags.x;
    let flags1 = mat.flags.y;
    let is_flow = (flags0 & 128u) != 0u;
    let t = frame.eye_pos.w;
    let src_xy = vec2<f32>(in.world_pos.x, -in.world_pos.z);

    // Skybox edge dither fade (fade range stored in `water_debris_ext.w` so `water_rough.w` stays `env_brightness`).
    if ((flags1 & 512u) != 0u) {
        let auth_uv = (src_xy - mat.water_fade.xy) * mat.water_fade.zw;
        let extent = abs(auth_uv * 2.0 - vec2<f32>(1.0));
        let fade = clamp((1.0 - max(extent.x, extent.y)) / max(mat.water_debris_ext.w, 1e-5), 0.0, 1.0);
        let dither = fract(52.9829189 * fract(dot(in.clip_pos.xy, vec2<f32>(0.06711056, 0.00583715))));
        if (fade < dither) { discard; }
    }

    var water_n = base_n;
    var wave_height: f32 = 0.0;
    var roughness = clamp(mix(mat.water_rough.x, mat.water_rough.y, in.paint.r), 0.02, 0.95);

    if (is_flow) {
        // Dual-phase flow-map water (`csgo_water 19-4`, 1:1 with `968dc392:mapWaterShader.ts` WATER_CONFIG.flow)
        let flow_frame = water_surface_frame(base_n);
        let plane_xy = vec2<f32>(dot(in.world_pos, flow_frame[0]), dot(in.world_pos, flow_frame[1]));
        let w_pos = plane_xy * mat.water_flow0.x * vec2<f32>(1.0, -1.0);
        let base_uv = w_pos * mat.water_flow0.z;
        let flow_vec = textureSampleBias(tex_layer1, samp_repeat, in.uv * mat.water_flow0.y, frame.wind_dir_extra.z).rg * 2.0 - vec2<f32>(1.0);
        let noise_val = textureSampleBias(tex_layer2, samp_repeat, w_pos * mat.water_flow0.w, frame.wind_dir_extra.z).g;
        let clock = (t * mat.water_flow1.x) / max(mat.water_flow1.y * 2.0, 1e-4) + noise_val * mat.water_flow2.x;
        let phase = fract(clock);
        let second = clock + 0.5;
        let travel = flow_vec * mat.water_flow1.z;
        let n1 = textureSampleBias(tex_height0, samp_repeat, base_uv + vec2<f32>(floor(clock) * 0.311) + travel * phase, frame.wind_dir_extra.z).ag;
        let n2 = textureSampleBias(tex_height0, samp_repeat, base_uv + vec2<f32>(floor(second) * 0.311 + 0.5) + travel * fract(second), frame.wind_dir_extra.z).ag;
        let blend = pow(abs(phase * 2.0 - 1.0), max(mat.water_flow1.w, 0.1));
        var slope = (mix(n1, n2, blend) * 2.0 - vec2<f32>(1.0)) * ((dot(flow_vec, flow_vec) + 0.1) * mat.water_flow2.y);
        let sl2 = dot(slope, slope);
        if (sl2 > 1.0) { slope = slope * inverseSqrt(sl2); }
        let ts_n = vec3<f32>(slope, sqrt(max(1.0 - dot(slope, slope), 0.001)));
        water_n = normalize(flow_frame * ts_n);

        let screen_uv = in.clip_pos.xy / max(frame.opaque_info.xy, vec2<f32>(1.0));
        let has_opaque = frame.opaque_flags.x > 0.5;
        var column = mat.water_column.x;
        let surf_z = linearize_opaque_depth(in.clip_pos.z);
        if (has_opaque) {
            let bed_raw = textureSampleLevel(opaque_depth, samp_clamp, screen_uv, 0.0).r;
            let bed_z = linearize_opaque_depth(bed_raw);
            // 968dc392 `waterBed`: vertical column to the bed on the same pixel ray (bed = eye + ray * bed_z / surf_z).
            column = (in.world_pos.y - frame.eye_pos.y) * (1.0 - bed_z / max(surf_z, 1e-4));
        }

        let depth_start = mat.water_waves0.x;
        let depth_end = mat.water_waves0.y;
        let clip_adj = mat.water_waves0.z;
        let water_depth = select(
            clamp(column / max(mat.water_column.y, 1.0), 0.0, 1.0),
            clamp((column - clip_adj + depth_start) / max(depth_end - depth_start, 1e-4), 0.0, 1.0),
            depth_end > depth_start + 1e-4,
        );

        var refracted = vec3<f32>(0.0);
        if (has_opaque) {
            let flow_off = ts_n.xy * (mat.water_flow2.z * water_depth);
            var offset_uv = clamp(
                screen_uv - flow_off,
                vec2<f32>(0.001),
                vec2<f32>(0.999),
            );
            let off_depth = textureSampleLevel(opaque_depth, samp_clamp, offset_uv, 0.0).r;
            if (off_depth < in.clip_pos.z) {
                offset_uv = screen_uv;
            }
            refracted = textureSampleLevel(opaque_color, samp_clamp, offset_uv, 0.0).rgb;
        }

        let nol = max(dot(water_n, sun_dir), 0.0);
        let baked_fog = mat.water_fog.rgb * (baked_irr + frame.sun_color.rgb * (nol * sun_vis));
        let water_tint = mat.water_decay.rgb;
        let refract_tint = mix(vec3<f32>(1.0), water_tint, clamp(water_depth * 3.5, 0.0, 1.0));
        var col = select(baked_fog, mix(refracted * refract_tint, baked_fog, water_depth), has_opaque);

        let fresnel = mix(
            mat.water_glint.x,
            1.0,
            pow(1.0 - clamp(dot(view_dir, water_n), 0.0, 1.0), 5.0),
        );
        let reflected_vec = reflect(-view_dir, water_n);
        // Near-normal rough IBL lookup matching `WATER_CONFIG.flow` (SSR intentionally skipped).
        let refl_dir = normalize(mix(water_n, reflected_vec, 0.02231119));
        let local_refl = sample_local_ibl_detailed(in.world_pos, refl_dir, 0.9949874, IBL_WET).color;
        let edge_fade = clamp((water_depth - 0.05) * 20.0, 0.0, 1.0);
        col = col + local_refl * clamp(water_depth * 2.0, 0.0, 1.0) * (fresnel * edge_fade);

        let refl_hint_dir = mat.water_waves1.xyz;
        if (dot(refl_hint_dir, refl_hint_dir) > 0.01) {
            let align = clamp(dot(normalize(refl_hint_dir), -reflected_vec), 0.0, 1.0);
            col = col + mat.water_ssr.rgb * pow(align, max(mat.water_ssr.w, 1.0));
        }

        // `csgo_water` saturates the surface colour before atmospheric fog (968dc392 flow path).
        col = clamp(col, vec3<f32>(0.0), vec3<f32>(1.0));
        let fog = eval_map_fog(in.world_pos, frame.eye_pos.xyz);
        col = col * fog.a + fog.rgb;
        let out_alpha = select(water_depth, 1.0, has_opaque);
        return vec4<f32>(max(col, vec3<f32>(0.0)), out_alpha);
    } else {
        // Multi-octave fancy wave height + slope feedback (`08e0becc:mapWaterShader.ts` + `mapSceneMath.ts::waveOctaves`).
        let iters = clamp(i32(round(mat.water_waves1.x)), 1, 4);
        let phase_shrink = max(mat.water_waves1.w, 0.05);
        let freq_low = mat.water_flow0.x;
        let freq_med = mat.water_flow0.y;
        let freq_high = mat.water_flow0.z;
        let travelled = (t * mat.water_waves0.w) * 0.5;
        let base = src_xy / 30.0;
        var angle = mat.water_waves0.z;
        var slope = vec2<f32>(0.0);
        var phase = vec2<f32>(0.0);
        var h_acc: f32 = 0.0;
        for (var oct: i32 = 0; oct < 4; oct = oct + 1) {
            if (oct >= iters) { break; }
            let shrink = pow(phase_shrink, f32(oct));
            let scale = max(mat.water_waves0.xy * shrink, vec2<f32>(0.05));
            let progress = select(0.0, f32(oct) / f32(iters - 1), iters > 1);
            let first = clamp(progress * 2.0, 0.0, 1.0);
            let second = clamp(progress * 2.0 - 1.0, 0.0, 1.0);
            let w_wt = mix(mix(freq_low, freq_med, first), freq_high * roughness, second);
            let offset = fract(vec2<f32>(
                sin(angle) * travelled / sqrt(scale.x),
                cos(angle) * travelled / sqrt(scale.y),
            ));
            angle = angle + 3.5 / f32(oct + 1);
            let wuv = (base + phase) / scale + offset;
            let s = textureSampleBias(tex_height0, samp_repeat, wuv, frame.wind_dir_extra.z).rgb - vec3<f32>(0.5);
            h_acc = h_acc + s.b * w_wt * length(scale) * 0.01;
            let aniso = min(vec2<f32>(1.0), vec2<f32>(scale.y, scale.x) / scale);
            let oct_slope = s.rg * 2.0 * aniso * (w_wt * 0.1 * mat.water_waves1.z);
            phase = phase + oct_slope * mat.water_waves1.y * scale * phase_shrink;
            slope = slope + oct_slope;
        }
        wave_height = h_acc * roughness * 60.0;
        water_n = normalize(vec3<f32>(slope.x, 1.0, -slope.y));
    }

    let ndotv = max(dot(water_n, view_dir), 0.001);
    let fresnel = clamp(
        mat.water_glint.x + (1.0 - mat.water_glint.x) * pow(1.0 - ndotv, max(mat.water_glint.y, 1.0)),
        0.02,
        0.98,
    );

    // Opaque scene depth & refraction + optional SSR
    let screen_uv = in.clip_pos.xy / max(frame.opaque_info.xy, vec2<f32>(1.0));
    var water_depth = mat.water_column.x;
    var refracted = mat.water_fog.rgb * baked_irr;
    let has_opaque = frame.opaque_flags.x > 0.5;

    if (has_opaque) {
        let surf_z = linearize_opaque_depth(in.clip_pos.z);
        let refract_off = water_n.xz * clamp(0.035 / max(surf_z * 0.01, 0.25), 0.0, 0.04);
        var refr_uv = clamp(screen_uv + refract_off, vec2<f32>(0.001), vec2<f32>(0.999));
        var bed_raw = fancy_water_point_depth(refr_uv);
        // Reject foreground occluders sticking out of the water surface.
        if (bed_raw < in.clip_pos.z) {
            refr_uv = screen_uv;
            bed_raw = fancy_water_point_depth(screen_uv);
        }
        let bed_z = linearize_opaque_depth(bed_raw);
        let measured = max(bed_z - surf_z, 0.0);
        // `g_flWaterMaxDepth` is authored in metres (`water_depth.rs` caps at `max_depth * 100`).
        water_depth = min(measured, mat.water_column.y * 100.0);
        let scene_col = textureSampleLevel(opaque_color, samp_clamp, refr_uv, 0.0).rgb;

        // Exponential absorption & depth fog
        let fog_t = 1.0 - exp(-water_depth * mat.water_column.z * 0.01);
        let decay = exp(-water_depth * mat.water_column.w * 0.01 * (vec3<f32>(1.0) - mat.water_decay.rgb));
        refracted = mix(scene_col * decay, mat.water_fog.rgb * baked_irr, clamp(fog_t, 0.0, 1.0));

        // 3-octave underwater chromatic caustics (`08e0becc:mapWaterShader.ts::tslWaterCaustics`)
        if ((flags1 & 128u) != 0u && mat.water_caustic.y > 0.0) {
            var c_dir = sun_dir;
            if ((flags1 & 1024u) != 0u) {
                let an = abs(base_n);
                let axis = select(
                    select(vec3<f32>(1.0, 1.0, 0.0), vec3<f32>(0.0, 1.0, -1.0), an.z < an.x),
                    vec3<f32>(0.0, 1.0, 0.0),
                    an.y > max(an.x, an.z),
                );
                c_dir = mix(c_dir, axis, 0.65);
            }
            let c_base = (src_xy + vec2<f32>(c_dir.x, -c_dir.z) * (water_depth * max(c_dir.y, 0.1))) * (mat.water_caustic.x / 30.0)
                + water_n.xz * mat.water_caustic_ext.x; // `g_flCausticDistortion` wave-normal lookup offset (derived)
            var c_sum = 0.0;
            var c_angle = mat.water_waves0.z;
            let c_travel = (t * mat.water_waves0.w) * 0.5;
            for (var coct: i32 = 0; coct < 3; coct = coct + 1) {
                let c_shrink = pow(max(mat.water_waves1.w, 0.05), f32(coct));
                let c_scale = max(mat.water_waves0.xy * c_shrink, vec2<f32>(0.05));
                let c_off = fract(vec2<f32>(sin(c_angle) * c_travel / sqrt(c_scale.x), cos(c_angle) * c_travel / sqrt(c_scale.y)));
                c_angle = c_angle + 3.5 / f32(coct + 1);
                let c_wt = mix(0.4, 0.1, f32(coct) * 0.5);
                c_sum = c_sum + textureSampleBias(tex_height0, samp_repeat, c_base / c_scale + c_off, frame.wind_dir_extra.z).b * c_wt;
            }
            // `g_flCausticShadowCutOff`: no caustics where bed sun visibility is below the cutoff (derived);
            // `g_vCausticsTint` multiplies the glow (968dc392 `mapWaterShader.ts`).
            let c_shadow = select(0.0, sun_vis, sun_vis > mat.water_caustic_ext.y);
            let caust_pow = pow(clamp(c_sum, 0.0, 1.0), max(mat.water_caustic.z * 5.0, 1.0));
            let c_fade = exp(-water_depth * mat.water_caustic.w * 0.05);
            let chroma = vec3<f32>(1.0) + vec3<f32>(1.25, -0.25, -1.0) * (clamp(caust_pow * 0.15, 0.0, 0.35));
            refracted = refracted + frame.sun_color.rgb * chroma * mat.water_caustic_tint.rgb * (caust_pow * mat.water_caustic.y * 0.1 * 8.0 * c_fade * c_shadow);
        }
    }

    // Reflection: Local IBL + Sky + optional Screen-Space Reflections (SSR)
    let refl_dir = reflect(-view_dir, water_n);
    var reflected = sample_local_ibl_detailed(in.world_pos, refl_dir, roughness, IBL_WET).color
        * (mat.water_rough.z * mat.water_rough.w);

    if ((flags1 & 256u) != 0u && has_opaque) {
        reflected = fancy_water_ssr(in, water_n, view_dir, reflected);
    }

    // Floating debris (`g_tDebris`, alpha = coverage) and its iridescent oil film
    // (`g_flDebrisOilyness`), applied to the reflection lobe before the Fresnel mix.
    var debris_amt: f32 = 0.0;
    var debris_col = vec3<f32>(0.0);
    if ((flags1 & 32u) != 0u) {
        let d_uv = src_xy * (0.02 * max(mat.water_debris.x, 1e-3)) + water_n.xz * (mat.water_debris_ext.y * 0.05);
        let d_tex = textureSampleBias(tex_base, samp_repeat, d_uv, frame.wind_dir_extra.z);
        let d_lo = mat.water_debris.y;
        let d_hi = max(mat.water_debris.z, d_lo + 1e-3);
        let coverage = clamp((d_tex.a - d_lo) / (d_hi - d_lo), 0.0, 1.0);
        debris_amt = clamp((coverage - 0.5) * max(mat.water_debris.w, 1.0) * 0.25 + 0.5, 0.0, 1.0) * step(1e-3, coverage);
        var d_n = water_n;
        if ((flags1 & 4194304u) != 0u) {
            let dn = textureSampleBias(tex_height2, samp_repeat, d_uv, frame.wind_dir_extra.z).rg * 2.0 - vec2<f32>(1.0);
            d_n = normalize(water_n + vec3<f32>(dn.x, 0.0, -dn.y) * mat.water_debris_ext.z);
        }
        let d_light = baked_irr + frame.sun_color.rgb * (max(dot(d_n, sun_dir), 0.0) * sun_vis);
        debris_col = d_tex.rgb * mat.water_debris_tint.rgb * d_light + reflected * (mat.water_debris_tint.w * fresnel);
        // CS2 oil sheen (`08e0becc:mapWaterShader.ts` HSV hue ramp with saturation 0.75).
        let oil_fres = pow(1.0 - ndotv, max(mat.water_glint.y, 1.0));
        let oil_hue = fract(oil_fres * 20.0 + (d_tex.a - 0.5) * 8.0 + t * 0.1);
        let oil_rgb = clamp(abs(fract(vec3<f32>(oil_hue) + vec3<f32>(0.0, 2.0 / 3.0, 1.0 / 3.0)) * 6.0 - 3.0) - 1.0, vec3<f32>(0.0), vec3<f32>(1.0)) * 0.75;
        let dist_eye = length(in.world_pos - frame.eye_pos.xyz);
        let submerged = smoothstep(0.0, max(d_lo, 0.05) + 0.2, d_tex.a) * (1.0 - debris_amt);
        let oil_film = clamp(submerged * 20.0, 0.0, 1.0) * mat.water_debris_ext.x
            / (1.0 + dist_eye * 0.005)
            * clamp(1.0 - water_depth * 0.01 * 5.0, 0.0, 1.0);
        reflected = mix(reflected, reflected * oil_rgb, clamp(oil_film, 0.0, 1.0));
    }

    // Sun specular glint
    let align = clamp(dot(refl_dir, sun_dir), 0.0, 1.0);
    let spec_pow = max(mat.water_glint.z, 16.0);
    let glint = pow(align, spec_pow) * 0.1 + pow(align, spec_pow * 10.0);
    var col = mix(refracted, reflected, fresnel) + frame.sun_color.rgb * (glint * sun_vis * fresnel);
    col = mix(col, debris_col, debris_amt);

    // Shore foam (dual tap at `foamSecondaryScale = 0.731` matching `08e0becc:mapWaterShader.ts`)
    if ((flags1 & 64u) != 0u && mat.water_foam.w > 0.0) {
        let foam_edge = clamp(1.0 - water_depth / max(mat.water_foam.w, 1.0), 0.0, 1.0);
        let foam_mask = smoothstep(mat.water_foam_ext.y, max(mat.water_foam_ext.z, mat.water_foam_ext.y + 1e-3), foam_edge);
        let foam_uv = src_xy * (0.02 * max(mat.water_foam_ext.x, 1e-3)) + water_n.xz * (mat.water_foam_ext.w * 0.05)
            + vec2<f32>(t * 0.02, wave_height * 0.01);
        let foam_a = textureSampleBias(tex_height1, samp_repeat, foam_uv, frame.wind_dir_extra.z).b;
        let foam_b = textureSampleBias(tex_height1, samp_repeat, foam_uv.yx * 0.731, frame.wind_dir_extra.z).b;
        let foam_tex = clamp(max(foam_a, foam_b), 0.0, 1.0);
        let foam_amt = clamp(foam_mask * foam_tex * 0.25 + clamp(foam_mask - (1.0 - foam_tex), 0.0, 1.0) * 0.75, 0.0, 1.0);
        col = mix(col, mat.water_foam.rgb * (1.0 + foam_amt * 0.5) * (baked_irr + frame.sun_color.rgb * sun_vis), foam_amt);
    }

    let fog = eval_map_fog(in.world_pos, frame.eye_pos.xyz);
    col = col * fog.a + fog.rgb;
    let keep_fallback = clamp(
        exp(-water_depth * mat.water_column.z * 0.01) * (1.0 - fresnel),
        0.0,
        1.0,
    );
    let out_alpha = select(clamp(1.0 - keep_fallback, 0.0, 1.0), 1.0, has_opaque);
    return vec4<f32>(max(col, vec3<f32>(0.0)), out_alpha);
}

// ── Vertex Shader ────────────────────────────────────────────────────────────────────────

@vertex
fn vs_main(in: VertexInput) -> VertexOutput {
    var out: VertexOutput;
    var wp = (mat.model * vec4<f32>(in.pos, 1.0)).xyz;

    // Foliage vertex wind displacement
    if ((mat.flags.x & 33554432u) != 0u && (mat.flags.y & 3u) != 0u) {
        if (max(in.vcolor.r, in.vcolor.b) > 0.001) {
            let src_pos = world_to_source(wp);
            let offset_src = eval_foliage_wind_offset(src_pos, in.vcolor);
            wp = wp + source_to_world_vec(offset_src);
        }
    }

    out.clip_pos = frame.view_proj * vec4<f32>(wp, 1.0);
    out.world_pos = wp;
    out.world_normal = (mat.model * vec4<f32>(in.normal, 0.0)).xyz;
    // The authored tangent rotates with the normal and stays unnormalized so an absent (zero)
    // tangent remains zero; a mirroring model matrix flips the bitangent sign.
    let model_basis = mat3x3<f32>(mat.model[0].xyz, mat.model[1].xyz, mat.model[2].xyz);
    out.tangent = vec4<f32>(model_basis * in.tangent.xyz, select(in.tangent.w, -in.tangent.w, determinant(model_basis) < 0.0));

    // Base UV + scroll + optional sprite-sheet animation
    var base_uv = in.uv * mat.uv_xform.xy + mat.uv_xform.zw + mat.scroll_anim.xy * frame.eye_pos.w;
    if ((mat.flags.x & 268435456u) != 0u && mat.anim_extra.x > 1.0) {
        let cols = max(mat.scroll_anim.z, 1.0);
        let rows = max(mat.scroll_anim.w, 1.0);
        let total = mat.anim_extra.x;
        let idx = floor(((frame.eye_pos.w + mat.anim_extra.z) / max(mat.anim_extra.y, 1e-4)) % total);
        let col = idx % cols;
        let row = floor(idx / cols);
        base_uv = (fract(base_uv) + vec2<f32>(col, row)) / vec2<f32>(cols, rows);
    }
    out.uv = base_uv;
    out.uv2 = in.uv2;
    out.lm_uv = vec4<f32>(in.lm_uv, lightmap_vertex_hash(in.lm_uv));
    out.tint = vec4<f32>(srgb_to_linear(in.tint.rgb), in.tint.a);
    out.vlight = vec4<f32>(in.vlight.rgb * in.vlight.rgb * 25.0, in.vlight.a);
    out.paint = in.paint;
    // Keep raw vertex paint: foliage reads .g/.a as linear height/AO data.
    out.vcolor = in.vcolor;
    return out;
}

// ── Fragment Shader ──────────────────────────────────────────────────────────────────────

// Fast depth-only alpha-test entry point for cutout geometry (foliage, fences, grates) so XeGTAO
// receives exact cutout contact depth without executing full PBR / shadow / IBL shading.
@fragment
fn fs_depth_cutout(in: VertexOutput) {
    // The prepass keep-set must be a subset of `fs_main`'s, otherwise depth is written where colour
    // is discarded and the HDR clear shows through. Height-blend / layered (`blend_kind != 0`) and
    // two-texture materials derive alpha from transformed/blended layers, so they write no prepass
    // depth here; their depth-writing cutout colour pipelines produce it instead.
    let flags0 = mat.flags.x;
    if (mat.flags.z != 0u || (flags0 & 134217728u) != 0u) {
        discard;
    }
    let is_sky = (flags0 & 4096u) != 0u;
    let is_dynamic_prop = (flags0 & 8192u) != 0u;
    if (!is_sky && !is_dynamic_prop && dot(frame.clip_plane.xyz, in.world_pos) + frame.clip_plane.w < 0.0) {
        discard;
    }
    let base_s = textureSampleBias(tex_base, samp_repeat, in.uv, frame.wind_dir_extra.z);
    let alpha = base_s.a * in.tint.a * mat.alpha_params.y * mat.alpha_params.z;
    var cutoff = mat.alpha_params.x;
    if ((mat.flags.y & 262144u) != 0u) {
        let tsize = vec2<f32>(textureDimensions(tex_base, 0));
        let dx_uv = dpdx(in.uv) * tsize;
        let dy_uv = dpdy(in.uv) * tsize;
        let footprint = max(min(dot(dx_uv, dx_uv), dot(dy_uv, dy_uv)), max(dot(dx_uv, dx_uv), dot(dy_uv, dy_uv)) / 64.0);
        let max_idx = clamp(mat.alpha_cutoffs1.w - 1.0, 0.0, 6.0);
        let lod = clamp(log2(max(footprint, 1.0)) * 0.5, 0.0, max_idx);
        let lo = i32(floor(lod));
        let hi = min(lo + 1, i32(max_idx));
        let c_arr = array<f32, 7>(
            mat.alpha_cutoffs0.x, mat.alpha_cutoffs0.y, mat.alpha_cutoffs0.z, mat.alpha_cutoffs0.w,
            mat.alpha_cutoffs1.x, mat.alpha_cutoffs1.y, mat.alpha_cutoffs1.z,
        );
        cutoff = mix(c_arr[lo], c_arr[hi], fract(lod));
    }
    if (alpha < cutoff) {
        discard;
    }
}

// csgo_glass sid 2, dyn 0 (:889–969). The spatial probe list and
// octahedral atlas represent the clustered cubemap array.
fn sample_glass_refraction(p: vec3<f32>, ray: vec3<f32>, r: f32, ambient: vec3<f32>) -> vec3<f32> {
    if (lighting.ibl_flags.x <= 0.5) { return vec3<f32>(0.0); }
    let source_pos = world_to_source(p);
    let source_ray = world_to_source(ray);
    let cell = floor((source_pos - lighting.ibl_origin_cell.xyz) / lighting.ibl_origin_cell.w);
    if (any(cell < vec3<f32>(0.0)) || any(cell >= lighting.ibl_grid_meta.xyz)) {
        return vec3<f32>(0.0);
    }
    let entry = textureLoad(ibl_grid, vec3<i32>(cell), 0);
    for (var i = 0u; i < entry.y; i++) {
        let probe = ibl_probes[ibl_probe_indices[entry.x + i]];
        let aa = probe.mins_slice.w < 0.0;
        let basis = transpose(mat3x3<f32>(probe.row0.xyz, probe.row1.xyz, probe.row2.xyz));
        let translation = vec3<f32>(probe.row0.w, probe.row1.w, probe.row2.w);
        let local = select(basis * source_pos + translation, source_pos, aa);
        let inv_fade = select(
            vec3<f32>(probe.maxs_fade0.w, probe.proj_mins_fade1.w, probe.proj_maxs_fade2.w),
            probe.row1.xyz, aa,
        );
        let lo = clamp((local - probe.mins_slice.xyz) * inv_fade, vec3<f32>(0.0), vec3<f32>(1.0));
        let hi = clamp((probe.maxs_fade0.xyz - local) * inv_fade, vec3<f32>(0.0), vec3<f32>(1.0));
        if (any(min(lo, hi) == vec3<f32>(0.0))) { continue; }
        let d = select(basis * source_ray, source_ray, aa);
        let far = max((probe.maxs_fade0.xyz - local) / d, (probe.mins_slice.xyz - local) / d);
        let capture = select(vec3<f32>(0.0), probe.row0.xyz, aa);
        let lookup = mix(local - capture + d * abs(min(far.x, min(far.y, far.z))), d, r);
        let atlas_dir = select(transpose(basis) * lookup, lookup, aa);
        let slice = select(probe.mins_slice.w, -probe.mins_slice.w - 1.0, aa);
        let cols = lighting.ibl_grid_meta.w;
        let uv = (vec2<f32>(slice % cols, floor(slice / cols)) + octahedron_uv(atlas_dir)) / cols;
        let weight = 1.0 - 0.01;
        let normalization = dot(vec4<f32>(source_ray, 1.0), probe.normalization * weight);
        if (normalization > 0.0) {
            let ratio = min(dot(ambient, LUMA) / normalization, csgo_env_normalization_cap(r));
            return textureSampleLevel(ibl_atlas, samp_clamp, uv, lighting.ibl_flags.y * sqrt(r)).rgb * weight * ratio;
        }
        break;
    }
    return vec3<f32>(0.0);
}

fn shade_glass(in: VertexOutput, geom_n: vec3<f32>, v: vec3<f32>, l: vec3<f32>, flipped: bool) -> vec4<f32> {
    // w10d2_csgo_glass_refract_vrf.vfx:257–331. Roughness for refraction
    // uses the raw normal-map B lane, before reflection's geometric specular AA.
    let raw = textureSample(tex_normal0, samp_repeat, in.uv);
    let xy = vec2<f32>(raw.r + raw.g - 256.0 / 255.0, raw.r - raw.g);
    let ts_n = normalize(vec3<f32>(xy.x, select(-xy.y, xy.y, flipped), 1.0 - abs(xy.x) - abs(xy.y)));
    let n = normalize(build_tbn(in.world_pos, geom_n, in.uv, in.tangent) * ts_n);
    let raw_r = raw.b * in.tint.a;
    let dx = dpdx(geom_n);
    let dy = dpdy(geom_n);
    let r = max(raw_r, pow(saturate(max(dot(dx, dx), dot(dy, dy))), 0.333));
    let dust = textureSample(tex_base, samp_repeat, in.uv);
    let tint_tex = textureSample(tex_layer1, samp_repeat, in.uv);
    let vertex_tint = mix(vec3<f32>(1.0), in.tint.rgb, mat.glass_options.x);
    let opaque = mat.glass_options.y != 0.0;
    // Sid 2 applies a second vertex-color multiplication; sid 0 uses only
    // the model-tint mix (w10d2_csgo_glass_0_vrf.vfx, _23714).
    let tint = tint_tex.rgb * vertex_tint * select(vec3<f32>(1.0), in.tint.rgb, opaque);
    let opacity = mix(mat.glass_params.x, mat.glass_params.y, saturate(dust.a * in.tint.a));

    var ambient = vec3<f32>(0.0);
    if ((mat.flags.x & 2u) != 0u && frame.sun_dir.w > 0.5) {
        ambient = textureSample(lm_irradiance, samp_clamp, in.lm_uv.xy).rgb;
    } else if ((mat.flags.x & 32u) != 0u) {
        ambient = in.vlight.rgb;
    } else if (probe_params.face_size_and_count.w > 0.0 || probe_params.grid_origin_has_grid.w > 0.0) {
        ambient = evaluate_map_actor_probe(in.world_pos, n).rgb;
    }

    // sid 2:471–512 and 777–816, with the shared renderer light inputs.
    let sun = frame.sun_color.rgb * sample_sun_shadow_csm(in.world_pos, geom_n, in.clip_pos.xy);
    let f0 = vec3<f32>(mat.pbr_params.y);
    let h = normalize(l + v);
    let no_h = dot(h, n);
    let lo_h = max(0.0, dot(l, h));
    let r2 = r * r;
    let r4 = r2 * r2;
    let d = no_h * no_h * (r4 - 1.0) + 1.0;
    let local = eval_baked_local_lights(in.world_pos, n, n, 0.0, v, r, f0, vec4<f32>(0.0), false, geom_n, false);
    var specular = local.specular;
    let no_l = max(0.0, dot(n, l));
    if (no_l > 0.0) {
        specular += f0 * (r4 / ((d * d) * (lo_h * lo_h) * (r * 4.0 + 2.0))) * no_l * sun;
    }
    let front_lighting = local.diffuse + no_l * sun;
    let back_lighting = max(0.0, -dot(geom_n, l)) * sun;
    let dust_light = front_lighting + ambient + back_lighting * (tint_tex.a * opacity);
    let env_c = vec4<f32>(-1.0, -0.0275, -0.572, 0.022) * r + vec4<f32>(1.0, 0.0425, 1.04, -0.04);
    let no_v = max(0.0, dot(v, n));
    let ab = vec2<f32>(-1.04, 1.04) * (min(env_c.x * env_c.x, exp2(-9.28 * no_v)) * env_c.x + env_c.y) + env_c.zw;
    let env_brdf = mix(vec3<f32>(ab.y), vec3<f32>(ab.x + ab.y), f0);
    let env_light = front_lighting + ambient;
    let env_norm = normalize(env_light + vec3<f32>(0.001)) * clamp(length(env_light), 0.0, 1.75)
        * (vec3<f32>(1.0) + normalize(ambient + vec3<f32>(0.001)) * 0.5);
    var reflection = vec3<f32>(0.0);
    if (frame.ground_color.w > 0.5) {
        let reflected = specular_dominant_dir(n, v, r);
        let sky_dir = to_sky_cube_dir(reflected, frame.backdrop_intensity.w);
        reflection = textureSampleLevel(sky_cube, samp_clamp, sky_dir, frame.render_params.w * sqrt(r)).rgb
            * frame.backdrop_intensity.rgb * env_brdf * env_norm;
    }

    let geom_nov = max(0.0, dot(v, geom_n));
    let path_exp = 1.0 / max(0.01, sqrt(1.0 - 0.4444444477558136 * (1.0 - geom_nov * geom_nov)));
    let fresnel = mix(0.04, 1.0, pow(1.0 - no_v, 5.0));
    var transmission = (1.0 - fresnel) * pow(tint, vec3<f32>(path_exp)) * (1.0 - opacity);
    let dust_color = opacity * dust.rgb * dust_light;
    var radiance = dust_color + specular + reflection + transmission * dust_color * pow(tint, vec3<f32>(1.6));

    if (mat.glass_options.z != 0.0) {
        let fog = eval_fog_layers(in.world_pos, frame.eye_pos.xyz);
        let fog_weight = select(1.0 - opacity, 1.0, opaque);
        radiance = mix(radiance, lighting.grad_fog_color.rgb, fog.gradient * fog_weight);
        radiance = mix(radiance, fog.cube_color, fog.cube_amount * fog_weight);
        transmission *= (1.0 - fog.gradient) * (1.0 - fog.cube_amount);
    }
    if (opaque) {
        let refracted = refract(-v, n, 0.66);
        let refract_roughness = mix(mat.glass_params.z, 1.0, raw_r);
        return vec4<f32>(radiance + transmission * sample_glass_refraction(in.world_pos, refracted, refract_roughness, ambient), 1.0);
    }
    // Store the complement of Valve's transmission luminance as opacity
    // for the equivalent destination factor in the premultiplied blend.
    return vec4<f32>(radiance, 1.0 - dot(transmission, LUMA));
}

// The forward pass is already drawing onto smoke. A wall overlay behind
// the cloud must lose opacity, but glass in front must retain its full
// contribution. Compare each tap against the surface's own view depth.
fn smoke_transmission(pos: vec4<f32>) -> f32 {
    let z = 1.0 / pos.w;
    let pixel = pos.xy * 0.5 - 0.5;
    let base = vec2<i32>(floor(pixel));
    let limit = vec2<i32>(textureDimensions(smoke_moments)) - 1;
    let f = fract(pixel);
    var opacity = 0.0;
    for (var i = 0; i < 4; i++) {
        let offset = vec2<i32>(i & 1, i >> 1);
        let pixel_id = clamp(base + offset, vec2<i32>(0), limit);
        let m = textureLoad(smoke_moments, pixel_id, 0);
        let fraction = saturate((z - m.z) / max(m.y - m.z, 0.001));
        let w = select(1.0 - f, f, offset == vec2<i32>(1));
        opacity += w.x * w.y * fraction * m.w;
    }
    return saturate(1.0 - opacity);
}

@fragment
fn fs_main(in: VertexOutput, @builtin(front_facing) front_facing: bool) -> @location(0) vec4<f32> {
    let color = shade_surface(in, front_facing);
    // Opaque, sky and dry frames bind the 1x1 fallback. Water precedes smoke.
    if (textureDimensions(smoke_moments).x <= 1u || (mat.flags.x & 64u) != 0u) { return color; }
    let tr = smoke_transmission(in.clip_pos);
    if ((mat.flags.x & 256u) != 0u) { return color * tr; } // premultiplied glass
    if ((mat.flags.x & 3072u) != 0u) {
        let neutral = select(1.0, 0.5, (mat.flags.x & 1024u) != 0u);
        return vec4<f32>(mix(vec3<f32>(neutral), color.rgb, tr), color.a * tr);
    }
    return vec4<f32>(color.rgb, color.a * tr);
}

fn shade_surface(in: VertexOutput, front_facing: bool) -> vec4<f32> {
    let flags0 = mat.flags.x;
    let flags1 = mat.flags.y;
    let is_sky = (flags0 & 4096u) != 0u;
    let is_dynamic_prop = (flags0 & 8192u) != 0u;

    // Cutaway clip plane
    if (!is_sky && !is_dynamic_prop && dot(frame.clip_plane.xyz, in.world_pos) + frame.clip_plane.w < 0.0) {
        discard;
    }

    let blend_kind = mat.flags.z;
    let unlit = (flags0 & 1u) != 0u;
    let use_lm = (flags0 & 2u) != 0u && frame.sun_dir.w > 0.5;
    let has_normal0 = (flags0 & 4u) != 0u;
    let has_normal1 = (flags0 & 8u) != 0u;
    let has_normal2 = (flags0 & 16u) != 0u;
    let has_vlight = (flags0 & 32u) != 0u;
    let is_water = (flags0 & 64u) != 0u;
    let is_glass = (flags0 & 256u) != 0u;
    let is_cutout = (flags0 & 512u) != 0u;
    let is_mod2x = (flags0 & 1024u) != 0u;
    let is_multiply = (flags0 & 2048u) != 0u;
    let has_ao0 = (flags0 & 65536u) != 0u;
    let has_ao1 = (flags0 & 131072u) != 0u;
    let has_ao2 = (flags0 & 262144u) != 0u;
    let has_tint_mask = (flags0 & 524288u) != 0u;
    let has_metalness_tex = (flags0 & 1048576u) != 0u;
    let has_parallax = (flags0 & 2097152u) != 0u;
    let has_detail = (flags0 & 4194304u) != 0u;
    let has_self_illum = (flags0 & 8388608u) != 0u;
    let has_wetness = (flags0 & 16777216u) != 0u;
    let is_foliage = (flags0 & 33554432u) != 0u;
    let has_transmissive = (flags0 & 67108864u) != 0u;
    let has_two_texture = (flags0 & 134217728u) != 0u;
    let keep_backface_n = (flags0 & 536870912u) != 0u;

    // Geometric normal
    // WGSL dpdy is screen-down; swap operands so the face normal points toward the camera.
    let face_n = normalize(cross(dpdy(in.world_pos), dpdx(in.world_pos)) + vec3<f32>(0.0, 1e-6, 0.0));
    // Baseline parity (968dc392 mapSceneShaders.ts:884-897): the derivative face normal is
    // already camera-facing, so it is flipped by facing only when keepBackfaceNormal is set;
    // the interpolated vertex normal is flipped on back faces only when it is NOT set.
    let has_vertex_n = dot(in.world_normal, in.world_normal) > 0.01;
    var base_n = select(face_n, normalize(in.world_normal), has_vertex_n);
    let backface_flip = !front_facing && (keep_backface_n != has_vertex_n);
    if (backface_flip) {
        base_n = -base_n;
    }
    // Flipping N for a back face flips the authored bitangent sign too, so
    // `cross(N, T) * sign(w)` keeps following the mesh's +V direction.
    let authored_tangent = vec4<f32>(in.tangent.xyz, select(in.tangent.w, -in.tangent.w, backface_flip));

    let view_dir = normalize(frame.eye_pos.xyz - in.world_pos);
    let sun_dir = normalize(frame.sun_dir.xyz);

    let lm_dx = dpdx(in.lm_uv.xy);
    let lm_dy = dpdy(in.lm_uv.xy);
    let lm_hash_width = fwidth(in.lm_uv.zw);
    if (is_glass) {
        return shade_glass(in, base_n, view_dir, sun_dir, backface_flip);
    }

    // Pre-sample baked lightmap & shadow mask
    var shadow_sample = vec4<f32>(0.0);
    if (use_lm && frame.sky_color.w > 0.5) {
        shadow_sample = sample_lightmap_shadows(in.lm_uv.xy, lm_dx, lm_dy, lm_hash_width);
    }

    // Water fast-branch
    if (is_water) {
        var irr = mix(frame.ground_color.rgb, frame.sky_color.rgb, base_n.y * 0.5 + 0.5);
        var s_vis: f32 = 1.0;
        if (use_lm) {
            irr = textureSample(lm_irradiance, samp_clamp, in.lm_uv.xy).rgb;
            if (frame.sky_color.w > 0.5) {
                s_vis = clamp(1.0 - dot(shadow_sample, frame.shadow_mask), 0.0, 1.0);
            }
        } else if (has_vlight) {
            irr = in.vlight.rgb;
            s_vis = in.vlight.a;
        }
        return shade_water(in, base_n, view_dir, sun_dir, irr, s_vis);
    }

    // 1. Evaluate material albedo, normal, roughness, AO, metalness across all blend modes
    var albedo = vec3<f32>(1.0);
    var alpha: f32 = 1.0;
    var roughness: f32 = 0.72;
    var ao: f32 = 1.0;
    var metalness = clamp(mat.pbr_params.x, 0.0, 1.0);
    var reflectance = clamp(mat.pbr_params.y, 0.01, 0.16);
    var shade_n = base_n;
    var w1: f32 = 0.0;
    var w2: f32 = 0.0;
    var border2 = vec2<f32>(0.0);
    var border3 = vec2<f32>(0.0);
    // `S_USE_NEW_BLENDING=1` wetness height `_17128` (`w10a_env_blend_vrf.vfx:1030/:1042`), set by the height blend.
    var nb_wet = false;
    var nb_wet_h: f32 = 0.0;

    if (blend_kind == 1u || blend_kind == 2u || blend_kind == 3u) {
        // csgo_environment[_blend] uses height for blend weights, borders and
        // wetness. Albedo, normals and occlusion keep their authored UVs.
        // A view-dependent offset here makes even single-layer surfaces swim.
        let uv0 = eval_affine(mat.l0_u, mat.l0_v, in.uv, in.uv2, in.world_pos, base_n);
        let c0_raw = textureSampleBias(tex_base, samp_repeat, uv0, frame.wind_dir_extra.z);
        let h0_s = textureSampleBias(tex_height0, samp_repeat, uv0, frame.wind_dir_extra.z);
        let tm0 = hb_tint_mask(h0_s.g, mat.hmeta0);
        let col0 = hb_layer_albedo(c0_raw.rgb, tm0, 0u, mat.hextra0.z, in.tint.rgb);
        albedo = col0;
        var tm1_eff: f32 = 0.0;
        var tm2_eff: f32 = 0.0;
        alpha = c0_raw.a;

        // Both environment modes remap vertex paint and accumulate mip-dependent
        // softness. Bit 14 selects the signed band instead of range overlap.
        let new_blend = (flags0 & 16384u) != 0u;
        let nb_rp2 = hb_paint_remap(in.paint.r);
        let nb_rp3 = select(0.0, hb_paint_remap(in.paint.g), blend_kind >= 3u);
        let nb_hw = normalize(max(vec3<f32>(max(1.0 - nb_rp2 - nb_rp3, 0.0), nb_rp2, nb_rp3), vec3<f32>(1e-6)));
        var nb_dist = hb_height_softness(h0_s.r * mat.hband0.x, uv0, vec2<f32>(textureDimensions(tex_height0)), mat.color_tint.w) * nb_hw.x;
        let base_soft = clamp(in.paint.a + mat.hband1.z, 1e-4, 1.0) + nb_dist;
        let base_relief = hb_ground(h0_s.r, mat.hband0, nb_dist, base_soft);
        var mid_h = base_relief.h;
        var carry_h = base_relief.h;
        var nb_band = HbBand(0.0, 0.0, 0.0, (h0_s.r - mat.hband0.y) * mat.hband0.x, 0.0);
        nb_wet = new_blend;
        // `w10a_env_blend_vrf.vfx:566-567`: _17383 = (h1 - g_flHeightMapZeroPoint1) * g_flHeightMapScale1;
        // _20943 = _17383 * g_flWetnessUnderlyingHeightMapInfluence + 0.5 (:1042 `_17128 = _20943` without layer 2).
        nb_wet_h = ((h0_s.r - mat.hband0.y) * mat.hband0.x) * mat.wet_blend.w + 0.5;

        if (blend_kind >= 2u) {
            let uv1 = eval_affine(mat.l1_u, mat.l1_v, in.uv, in.uv2, in.world_pos, base_n);
            let c1_raw = textureSampleBias(tex_layer1, samp_repeat, uv1, frame.wind_dir_extra.z);
            let h1_s = textureSampleBias(tex_height1, samp_repeat, uv1, frame.wind_dir_extra.z);
            let tm1 = hb_tint_mask(h1_s.g, mat.hmeta1);
            let col1 = hb_layer_albedo(c1_raw.rgb, tm1, 1u, mat.hextra1.z, in.tint.rgb);
            var paint1 = nb_rp2;
            if (mat.facing1.w > 0.0) {
                let f_dot = dot(base_n, normalize(mat.facing1.xyz));
                let f_mask = smoothstep(mat.facing1.w - mat.facing_border.x, mat.facing1.w + mat.facing_border.x, f_dot);
                paint1 = paint1 * f_mask;
            }
            let d2 = nb_dist + hb_height_softness(h1_s.r * mat.hband1.x, uv1, vec2<f32>(textureDimensions(tex_height1)), mat.color_tint.w) * nb_hw.y;
            let soft_nb2 = base_soft + d2;
            nb_dist = d2;
            if (new_blend) {
                nb_band = hb_blend_band(nb_band, paint1, h1_s.r, mat.hband1, mat.hmeta1.z, soft_nb2);
                w1 = nb_band.w;
                // :752 _6911 = (h2 - g_flHeightMapZeroPoint2) * g_flHeightMapScale2;
                // :1012 _17125 = mix(_20943, _6911 * g_flWetnessUnderlyingHeightMapInfluence + 0.5, _20790); :1030 _17128 = _17125.
                nb_wet_h = mix(nb_wet_h, ((h1_s.r - mat.hband1.y) * mat.hband1.x) * mat.wet_blend.w + 0.5, w1);
                border2 = hb_new_border(mat.border_shape[0], mat.border_layer[0], paint1, nb_band.diff, mat.hband1.x, soft_nb2, w1, mix(0.5, h1_s.r, mat.hband1.w));
            } else {
                let upper = hb_relief(base_relief, h1_s.r, mat.hband1, d2, soft_nb2, paint1);
                let levels = vec2<f32>(base_relief.h, upper.h);
                let contribution = max(levels - max(levels.x, levels.y) + soft_nb2, vec2<f32>(0.0));
                let mask = mix(0.5, h1_s.r, mat.hband1.w);
                w1 = saturate(contribution.y / (contribution.x + 1e-4 + contribution.y) * mask * 2.0);
                mid_h = upper.h;
                carry_h = select(base_relief.h, mix(base_relief.h, upper.local, w1), w1 > HB_WEIGHT_CUTOFF);
                border2 = hb_relief_border(mat.border_shape[0], mat.border_layer[0], paint1, base_relief, upper, soft_nb2, mask);
            }
            tm1_eff = select(h1_s.g, tm1, w1 > HB_WEIGHT_CUTOFF);
            // combineLayer: color_overlay (layerMix.y) + color_replace (layerMix.z)
            let bmask2 = mix(1.0, mix(tm0, tm1_eff, w1), mat.border_layer[0].z);
            let lower1 = hb_tint_border(albedo, mat.border_color[0], border2.x, bmask2);
            let upper1 = hb_tint_border(col1, mat.border_color[0], border2.y, bmask2);
            border2 = border2 * mat.border_flags.x * bmask2;
            albedo = hb_combine(lower1, upper1, w1, mat.hmeta1.w, mat.hextra1.x);
        }

        if (blend_kind >= 3u) {
            let uv2 = eval_affine(mat.l2_u, mat.l2_v, in.uv, in.uv2, in.world_pos, base_n);
            let c2_raw = textureSampleBias(tex_layer2, samp_repeat, uv2, frame.wind_dir_extra.z);
            let h2_s = textureSampleBias(tex_height2, samp_repeat, uv2, frame.wind_dir_extra.z);
            let tm2 = hb_tint_mask(h2_s.g, mat.hmeta2);
            let col2 = hb_layer_albedo(c2_raw.rgb, tm2, 2u, mat.hextra2.z, in.tint.rgb);
            var paint2 = nb_rp3;
            if (mat.facing2.w > 0.0) {
                let f_dot = dot(base_n, normalize(mat.facing2.xyz));
                let f_mask = smoothstep(mat.facing2.w - mat.facing_border.y, mat.facing2.w + mat.facing_border.y, f_dot);
                paint2 = paint2 * f_mask;
            }
            let d3 = nb_dist + hb_height_softness(h2_s.r * mat.hband2.x, uv2, vec2<f32>(textureDimensions(tex_height2)), mat.color_tint.w) * nb_hw.z;
            let soft_nb3 = clamp(in.paint.a + mat.hband2.z, 1e-4, 1.0) + d3;
            if (new_blend) {
                nb_band = hb_blend_band(nb_band, paint2, h2_s.r, mat.hband2, mat.hmeta2.z, soft_nb3);
                w2 = nb_band.w;
                // `w10d1a_env_blend_l3_vrf.vfx:1231` _6912 = (h3 - g_flHeightMapZeroPoint3) * g_flHeightMapScale3;
                // :1491 _17143 = mix(_17129, _6912 * g_flWetnessUnderlyingHeightMapInfluence + 0.5, _20791); :1509 _17146 = _17143.
                nb_wet_h = mix(nb_wet_h, ((h2_s.r - mat.hband2.y) * mat.hband2.x) * mat.wet_blend.w + 0.5, w2);
                border3 = hb_new_border(mat.border_shape[1], mat.border_layer[1], paint2, nb_band.diff, mat.hband2.x, soft_nb3, w2, mix(0.5, h2_s.r, mat.hband2.w));
            } else {
                let upper = hb_relief(base_relief, h2_s.r, mat.hband2, d3, soft_nb3, paint2);
                let levels = vec3<f32>(base_relief.h, mid_h, upper.h);
                let contribution = max(levels - max(carry_h, upper.h) + soft_nb3, vec3<f32>(0.0));
                let mask = mix(0.5, h2_s.r, mat.hband2.w);
                w2 = saturate(contribution.z / (contribution.x + 1e-4 + contribution.y + contribution.z) * mask * 2.0);
                border3 = hb_relief_border(mat.border_shape[1], mat.border_layer[1], paint2, base_relief, upper, soft_nb3, mask);
            }
            tm2_eff = select(h2_s.g, tm2, w2 > HB_WEIGHT_CUTOFF);
            let bmask3 = mix(1.0, mix(mix(tm0, tm1_eff, w1), tm2_eff, w2), mat.border_layer[1].z);
            let lower2 = hb_tint_border(albedo, mat.border_color[1], border3.x, bmask3);
            let upper2 = hb_tint_border(col2, mat.border_color[1], border3.y, bmask3);
            border3 = border3 * mat.border_flags.y * bmask3;
            albedo = hb_combine(lower2, upper2, w2, mat.hmeta2.w, mat.hextra2.x);
        }

        // Shared blend_color_overlay: 968dc392 mapSceneShaders.ts ovAmt + darkness/brightness contrast.
        // mask_border.xyz = overlay mask_strength, .w = darkness; mask_border_tint.xyz = layer_strength, .w = brightness.
        if ((flags0 & 1073741824u) != 0u) {
            let ov_uv = eval_affine(mat.mask_u, mat.mask_v, in.uv, in.uv2, in.world_pos, base_n);
            let ov_col = textureSampleBias(tex_overlay, samp_repeat, ov_uv, frame.wind_dir_extra.z).rgb;
            let ov_share2 = w1 * (1.0 - w2);
            let ov_share1 = clamp(1.0 - ov_share2 - w2, 0.0, 1.0);
            let ov_amount = hb_overlay_amount(tm0, mat.mask_border.x, mat.mask_border_tint.x, ov_share1)
                + hb_overlay_amount(tm1_eff, mat.mask_border.y, mat.mask_border_tint.y, ov_share2)
                + hb_overlay_amount(tm2_eff, mat.mask_border.z, mat.mask_border_tint.z, w2);
            if (ov_amount > 0.0) {
                albedo = albedo * mix(vec3<f32>(1.0), hb_overlay_factor(ov_col, mat.mask_border.w, mat.mask_border_tint.w), ov_amount);
            }
        }

        // Vertex color tinting
        // vVertexPaint = colorTint * mix(1, vcolor.rgb, vcolor.a); gated per layer by vertex_color_mode
        // (0 = tint mask, 1 = full, 2 = off), weighted by layer shares (mapSceneShaders.ts vertexMask).
        let vpaint = mat.color_tint.rgb * mix(vec3<f32>(1.0), in.vcolor.rgb, in.vcolor.a);
        let share2 = w1 * (1.0 - w2);
        let share1 = clamp(1.0 - share2 - w2, 0.0, 1.0);
        let modes = vec3<f32>(mat.hextra0.y, mat.hextra1.y, mat.hextra2.y);
        let masked = tm0 * share1 + tm1_eff * share2 + tm2_eff * w2;
        let unmasked = step(0.5, modes.x) * share1 + step(0.5, modes.y) * share2 + step(0.5, modes.z) * w2;
        let enabled = step(modes.x, 1.5) * share1 + step(modes.y, 1.5) * share2;
        let vertex_mask = clamp(unmasked + masked, 0.0, 1.0) * enabled + step(modes.z, 1.5) * w2;
        albedo = albedo * mix(vec3<f32>(1.0), vpaint, clamp(vertex_mask, 0.0, 1.0));

        // 3-layer per-layer world-space normal/roughness blending (`968dc392:mapSurfaceResponse.ts`).
        // Decode each layer's normal in world space with its own UV TBN
        // before blending so multi-scale cobblestone/brick/dirt layers keep full micro-relief.
        if (has_normal0 || has_normal1 || has_normal2) {
            var mapped_n = base_n;
            var r_acc: f32 = 1.0;
            if (has_normal0) {
                let n0_uv = eval_affine(mat.n0_u, mat.n0_v, in.uv, in.uv2, in.world_pos, base_n);
                let nr0 = textureSampleBias(tex_normal0, samp_repeat, n0_uv, frame.wind_dir_extra.z);
                let n0_w = normalize(build_tbn(in.world_pos, base_n, n0_uv, layer_tangent(mat.n0_u, authored_tangent)) * decode_hemi_oct_normal(nr0.rg));
                let r0 = select(0.75, nr0.b, mat.n0_v.w > 0.5);
                mapped_n = mapped_n + share1 * (n0_w - base_n);
                r_acc = r_acc + share1 * (r0 - 1.0);
            }
            if (has_normal1 && share2 > 0.001) {
                let n1_uv = eval_affine(mat.n1_u, mat.n1_v, in.uv, in.uv2, in.world_pos, base_n);
                let nr1 = textureSampleBias(tex_normal1, samp_repeat, n1_uv, frame.wind_dir_extra.z);
                let n1_w = normalize(build_tbn(in.world_pos, base_n, n1_uv, layer_tangent(mat.n1_u, authored_tangent)) * decode_hemi_oct_normal(nr1.rg));
                let r1 = select(0.75, nr1.b, mat.n1_v.w > 0.5);
                mapped_n = mapped_n + share2 * (n1_w - base_n);
                r_acc = r_acc + share2 * (r1 - 1.0);
            }
            if (has_normal2 && w2 > 0.001) {
                let n2_uv = eval_affine(mat.n2_u, mat.n2_v, in.uv, in.uv2, in.world_pos, base_n);
                let nr2 = textureSampleBias(tex_normal2, samp_repeat, n2_uv, frame.wind_dir_extra.z);
                let n2_w = normalize(build_tbn(in.world_pos, base_n, n2_uv, layer_tangent(mat.n2_u, authored_tangent)) * decode_hemi_oct_normal(nr2.rg));
                let r2 = select(0.75, nr2.b, mat.n2_v.w > 0.5);
                mapped_n = mapped_n + w2 * (n2_w - base_n);
                r_acc = r_acc + w2 * (r2 - 1.0);
            }
            shade_n = select(base_n, normalize(mapped_n), dot(mapped_n, mapped_n) > 1e-8);
            roughness = clamp(r_acc, 0.04, 1.0);
            // Seam border roughness (968dc392 `mapWetness.ts::tslBorderRoughness`), applied to the
            // composited roughness: layer 1/2 border, then layer 3 border weighted by `w2`.
            roughness = mix(roughness, clamp(mat.border_shape[0].x, 0.04, 1.0), (1.0 - w2) * mix(border2.x, border2.y, w1));
            roughness = mix(roughness, clamp(mat.border_shape[1].x, 0.04, 1.0), mix(border3.x, border3.y, w2));
        }
    } else if (blend_kind == 4u) {
        // Mask Blend (with optional NativeBlendMask channel, softness mode, and border tint)
        let uv0 = eval_affine(mat.l0_u, mat.l0_v, in.uv, in.uv2, in.world_pos, base_n);
        let uv1 = eval_affine(mat.l1_u, mat.l1_v, in.uv, in.uv2, in.world_pos, base_n);
        let c0 = textureSampleBias(tex_base, samp_repeat, uv0, frame.wind_dir_extra.z) * vec4<f32>(mat.tint1.rgb, 1.0);
        let c1 = textureSampleBias(tex_layer1, samp_repeat, uv1, frame.wind_dir_extra.z) * vec4<f32>(mat.tint2.rgb, 1.0);
        var w = clamp(in.paint.r, 0.0, 1.0);
        if ((flags0 & 2147483648u) != 0u) {
            let m_uv = eval_affine(mat.mask_u, mat.mask_v, in.uv, in.uv2, in.world_pos, base_n);
            let m_tex = textureSampleBias(tex_height0, samp_repeat, m_uv, frame.wind_dir_extra.z);
            let m_val = select_channel(m_tex, mat.pbr_params.w);
            var soft = max(mat.tint2.w, 0.02);
            if (mat.tint1.w > 1.5) { soft = max(in.paint.a, 0.1); }
            else if (mat.tint1.w > 0.5) { soft = max(m_tex.r, 0.02); }
            w = smoothstep(m_val - soft, m_val + soft, w);
            if ((flags1 & 1048576u) != 0u) {
                let b_w = 1.0 - smoothstep(0.0, max(mat.mask_border.y, 0.02), abs(w - 0.5 + mat.mask_border.x));
                albedo = mix(c0.rgb, c1.rgb, w) * mix(vec3<f32>(1.0), mat.mask_border_tint.rgb, b_w * mat.mask_border.z);
            } else {
                albedo = mix(c0.rgb, c1.rgb, w);
            }
        } else {
            albedo = mix(c0.rgb, c1.rgb, w);
        }
        alpha = mix(c0.a, c1.a, w);
        w1 = w;
        if (has_normal0 || has_normal1) {
            var mapped_n = base_n;
            var r_acc: f32 = 1.0;
            if (has_normal0) {
                let n0_uv = eval_affine(mat.n0_u, mat.n0_v, in.uv, in.uv2, in.world_pos, base_n);
                let nr0 = textureSampleBias(tex_normal0, samp_repeat, n0_uv, frame.wind_dir_extra.z);
                let n0_w = normalize(build_tbn(in.world_pos, base_n, n0_uv, layer_tangent(mat.n0_u, authored_tangent)) * decode_hemi_oct_normal(nr0.rg));
                let r0 = select(0.75, nr0.b, mat.n0_v.w > 0.5);
                mapped_n = mapped_n + (1.0 - w) * (n0_w - base_n);
                r_acc = r_acc + (1.0 - w) * (r0 - 1.0);
            }
            if (has_normal1 && w > 0.001) {
                let n1_uv = eval_affine(mat.n1_u, mat.n1_v, in.uv, in.uv2, in.world_pos, base_n);
                let nr1 = textureSampleBias(tex_normal1, samp_repeat, n1_uv, frame.wind_dir_extra.z);
                let n1_w = normalize(build_tbn(in.world_pos, base_n, n1_uv, layer_tangent(mat.n1_u, authored_tangent)) * decode_hemi_oct_normal(nr1.rg));
                let r1 = select(0.75, nr1.b, mat.n1_v.w > 0.5);
                mapped_n = mapped_n + w * (n1_w - base_n);
                r_acc = r_acc + w * (r1 - 1.0);
            }
            shade_n = select(base_n, normalize(mapped_n), dot(mapped_n, mapped_n) > 1e-8);
            roughness = clamp(r_acc, 0.04, 1.0);
        }
    } else if (blend_kind == 5u) {
        // Decal Blend
        let c0 = textureSampleBias(tex_base, samp_repeat, in.uv, frame.wind_dir_extra.z);
        let cd = textureSampleBias(tex_layer1, samp_repeat, in.uv2, frame.wind_dir_extra.z);
        if ((flags0 & 32768u) != 0u) {
            albedo = c0.rgb * mix(vec3<f32>(1.0), cd.rgb, cd.a);
        } else {
            albedo = mix(c0.rgb, cd.rgb, cd.a);
        }
        alpha = c0.a;
        // `csgo_complex`/`csgo_vertexlitgeneric` `F_DECAL_TEXTURE` only carries `g_tDecal` colour, so the
        // base surface keeps its own `F_METALNESS_TEXTURE` metalness and `g_tNormal` normal/roughness.
        if (has_metalness_tex) {
            metalness = clamp(textureSampleBias(tex_metalness, samp_repeat, in.uv, frame.wind_dir_extra.z).a, 0.0, 1.0);
        }
        if (has_normal0) {
            let dn0_uv = eval_affine(mat.n0_u, mat.n0_v, in.uv, in.uv2, in.world_pos, base_n);
            let dnr0 = textureSampleBias(tex_normal0, samp_repeat, dn0_uv, frame.wind_dir_extra.z);
            let dtbn = build_tbn(in.world_pos, base_n, dn0_uv, layer_tangent(mat.n0_u, authored_tangent));
            shade_n = normalize(dtbn * decode_hemi_oct_normal(dnr0.rg));
            roughness = clamp(select(0.75, dnr0.b, mat.n0_v.w > 0.5), 0.04, 1.0);
        }
    } else if (has_two_texture) {
        // Two-Texture Blend (`csgo_unlitgeneric F_TWOTEXTURE`)
        let uv0 = eval_affine(mat.l0_u, mat.l0_v, in.uv, in.uv2, in.world_pos, base_n) + mat.scroll_anim.xy * frame.eye_pos.w;
        let uv1 = eval_affine(mat.l1_u, mat.l1_v, in.uv, in.uv2, in.world_pos, base_n);
        let c0 = textureSampleBias(tex_base, samp_repeat, uv0, frame.wind_dir_extra.z);
        let c1 = textureSampleBias(tex_layer1, samp_repeat, uv1, frame.wind_dir_extra.z);
        albedo = c0.rgb * c1.rgb;
        alpha = c0.a * c1.a;
    } else {
        // Standard single-layer surface
        let c0 = textureSampleBias(tex_base, samp_repeat, in.uv, frame.wind_dir_extra.z);
        albedo = c0.rgb;
        alpha = c0.a;
        if (has_metalness_tex) {
            metalness = clamp(textureSampleBias(tex_metalness, samp_repeat, in.uv, frame.wind_dir_extra.z).a, 0.0, 1.0);
        }
        if (has_normal0) {
            let n0_uv = eval_affine(mat.n0_u, mat.n0_v, in.uv, in.uv2, in.world_pos, base_n);
            let nr0 = textureSampleBias(tex_normal0, samp_repeat, n0_uv, frame.wind_dir_extra.z);
            var ts_n = decode_hemi_oct_normal(nr0.rg);
            if (is_foliage) {
                ts_n = normalize(vec3<f32>(ts_n.xy * mat.foliage_surface.x, ts_n.z));
            }
            let tbn = build_tbn(in.world_pos, base_n, n0_uv, layer_tangent(mat.n0_u, authored_tangent));
            shade_n = normalize(tbn * ts_n);
            roughness = clamp(select(0.75, nr0.b, mat.n0_v.w > 0.5), 0.04, 1.0);
        }
    }

    // 2. Baked material AO across layers 0/1/2 + CS2 environment_ao levels/combine/replace
    let has_env_ao = (flags1 & 16777216u) != 0u;
    var ao_l0: f32 = 1.0;
    var ao_l1: f32 = 1.0;
    var ao_l2: f32 = 1.0;
    if (has_ao0) {
        let ao_uv = eval_affine(mat.ao0_u, mat.ao0_v, in.uv, in.uv2, in.world_pos, base_n);
        ao_l0 = clamp(select_channel(textureSampleBias(tex_ao0, samp_repeat, ao_uv, frame.wind_dir_extra.z), mat.ao0_v.w), 0.0, 1.0);
    }
    if (has_ao1 && w1 > 0.001) {
        let ao1_uv = eval_affine(mat.ao1_u, mat.ao1_v, in.uv, in.uv2, in.world_pos, base_n);
        ao_l1 = clamp(select_channel(textureSampleBias(tex_ao1, samp_repeat, ao1_uv, frame.wind_dir_extra.z), mat.ao1_v.w), 0.0, 1.0);
    }
    if (has_ao2 && w2 > 0.001) {
        let ao2_uv = eval_affine(mat.ao2_u, mat.ao2_v, in.uv, in.uv2, in.world_pos, base_n);
        ao_l2 = clamp(select_channel(textureSampleBias(tex_ao2, samp_repeat, ao2_uv, frame.wind_dir_extra.z), mat.ao2_v.w), 0.0, 1.0);
    }
    if (has_env_ao) {
        ao = remap_environment_ao(ao_l0, mat.env_ao_levels[0]);
        if (blend_kind >= 2u) {
            let a1 = remap_environment_ao(ao_l1, mat.env_ao_levels[1]);
            ao = combine_environment_ao(ao, a1, w1, mat.env_ao_blend.x, mat.env_ao_blend.y);
        }
        if (blend_kind >= 3u) {
            let a2 = remap_environment_ao(ao_l2, mat.env_ao_levels[2]);
            ao = combine_environment_ao(ao, a2, w2, mat.env_ao_blend.z, mat.env_ao_blend.w);
        }
    } else {
        let ao_s1 = w1 * (1.0 - w2);
        let ao_s0 = clamp(1.0 - ao_s1 - w2, 0.0, 1.0);
        if (has_ao0) { ao = ao + ao_s0 * (ao_l0 - 1.0); }
        if (has_ao1 && ao_s1 > 0.001) { ao = ao + ao_s1 * (ao_l1 - 1.0); }
        if (has_ao2 && w2 > 0.001) { ao = ao + w2 * (ao_l2 - 1.0); }
        ao = clamp(ao, 0.0, 1.0);
    }

    // 3. Detail texture (6 CS2 modes, dedicated color & normal slots)
    if (has_detail) {
        let d_uv = eval_affine(mat.detail_u, mat.detail_v, in.uv, in.uv2, in.world_pos, base_n);
        var d_mask_tex: f32 = 1.0;
        if ((flags1 & 16384u) != 0u) {
            // 968dc392 mapSurfaceResponse.ts:1087: `maskUvSet == secondary ? uv2 : uv` (`detail_v.w`).
            let d_mask_uv = select(in.uv, in.uv2, mat.detail_v.w > 1.5);
            d_mask_tex = textureSampleBias(tex_aux, samp_repeat, d_mask_uv, frame.wind_dir_extra.z).r;
        }
        let d_mode = mat.flags.w;
        // mapSurfaceResponse.ts:1053-1104: a detail authored on height-blend layer `detail_params.w`
        // (`F_DETAIL_TEXTURE` on layers 2/3) is weighted by that layer's blend share.
        var d_layer_w: f32 = 1.0;
        if (blend_kind == 1u || blend_kind == 2u || blend_kind == 3u) {
            let d_share2 = w1 * (1.0 - w2);
            let d_share1 = clamp(1.0 - d_share2 - w2, 0.0, 1.0);
            d_layer_w = select(select(d_share1, d_share2, mat.detail_params.w > 0.5), w2, mat.detail_params.w > 1.5);
        }
        let d_amount = select(mat.detail_params.y * max(d_mask_tex, mat.detail_params.z), 1.0, d_mode == 4u) * d_layer_w;
        if ((flags1 & 4096u) != 0u) {
            let d_raw = textureSampleBias(tex_detail_color, samp_repeat, d_uv, frame.wind_dir_extra.z).rgb;
            if (d_mode == 5u) {
                // csgo_lightmappedgeneric S_DETAILTEXTURE=1 declares Linear, SrgbRead(false).
                // One sheet modulates the blended albedo, with 0.5 neutral and unbounded blend.
                albedo = albedo * mix(vec3<f32>(1.0), d_raw * mat.detail_tint.rgb * 2.0, mat.detail_params.y);
            } else {
                var d_target = albedo * d_raw * 1.9922;
                if (d_mode != 0u) {
                    let d_gamma22 = (flags1 & 2048u) != 0u;
                    d_target = detail_overlay(albedo, d_raw, d_gamma22);
                }
                albedo = mix(albedo, d_target, clamp(d_amount, 0.0, 1.0));
            }
        }
        if ((flags1 & 8192u) != 0u) {
            let dn_s = textureSampleBias(tex_detail_normal, samp_repeat, d_uv, frame.wind_dir_extra.z);
            let dn_ts = decode_hemi_oct_normal(dn_s.rg);
            if (d_mode == 4u) {
                let detail_dir = normalize(build_tbn(in.world_pos, base_n, d_uv, authored_tangent) * dn_ts);
                let detail_world = normalize(mix(base_n, detail_dir, clamp(mat.detail_params.x, 0.0, 1.0)));
                shade_n = normalize(shade_n + detail_world - base_n);
            } else {
                let tbn_d = build_tbn(in.world_pos, base_n, in.uv, authored_tangent);
                let base_ts = transpose(tbn_d) * shade_n;
                let bump = mix(vec3<f32>(0.0, 0.0, 1.0), dn_ts, clamp(d_amount * mat.detail_params.x, 0.0, 1.0));
                let combined_ts = base_ts + vec3<f32>(bump.xy * base_ts.z, 0.0);
                shade_n = normalize(tbn_d * combined_ts);
            }
        }
    }

    // 4. Tint mask & vertex tint (non-height-blend)
    if (blend_kind == 0u || blend_kind == 4u || blend_kind == 5u) {
        var mask_f: f32 = 1.0;
        if (has_tint_mask) {
            mask_f = textureSampleBias(tex_aux, samp_repeat, in.uv, frame.wind_dir_extra.z).r;
        }
        albedo = albedo * mix(vec3<f32>(1.0), in.tint.rgb, mask_f);
    }

    // 5. Cutout alpha test with mip-preserving `alpha_cutoffs` & optional Alpha-to-Coverage
    alpha = alpha * in.tint.a * mat.alpha_params.y * mat.alpha_params.z;
    if (is_cutout) {
        var cutoff = mat.alpha_params.x;
        if ((flags1 & 262144u) != 0u) {
            let tsize = vec2<f32>(textureDimensions(tex_base, 0));
            let dx_uv = dpdx(in.uv) * tsize;
            let dy_uv = dpdy(in.uv) * tsize;
            let footprint = max(min(dot(dx_uv, dx_uv), dot(dy_uv, dy_uv)), max(dot(dx_uv, dx_uv), dot(dy_uv, dy_uv)) / 64.0);
            let max_idx = clamp(mat.alpha_cutoffs1.w - 1.0, 0.0, 6.0);
            let lod = clamp(log2(max(footprint, 1.0)) * 0.5, 0.0, max_idx);
            let lo = i32(floor(lod));
            let hi = min(lo + 1, i32(max_idx));
            let c_arr = array<f32, 7>(
                mat.alpha_cutoffs0.x, mat.alpha_cutoffs0.y, mat.alpha_cutoffs0.z, mat.alpha_cutoffs0.w,
                mat.alpha_cutoffs1.x, mat.alpha_cutoffs1.y, mat.alpha_cutoffs1.z,
            );
            cutoff = mix(c_arr[lo], c_arr[hi], fract(lod));
        }
        if (frame.wind_dir_extra.y > 0.5) {
            let cov = clamp((alpha - cutoff) / max(fwidth(alpha), 1e-4) + 0.5, 0.0, 1.0);
            if (cov <= 0.001) { discard; }
            alpha = cov;
        } else if (alpha < cutoff) {
            discard;
        }
    }

    if (is_mod2x || is_multiply || unlit) {
        var out_col = albedo;
        let fog = eval_map_fog(in.world_pos, frame.eye_pos.xyz);
        if (is_mod2x) {
            out_col = mix(vec3<f32>(0.5), out_col, fog.a);
        } else if (is_multiply) {
            out_col = mix(vec3<f32>(1.0), out_col, fog.a);
        } else if ((flags1 & 524288u) != 0u) {
            out_col = out_col * fog.a;
        } else {
            out_col = out_col * fog.a + fog.rgb;
        }
        return vec4<f32>(max(out_col, vec3<f32>(0.0)), alpha);
    }

    // 6. Environment Wetness: official csgo_environment F_WETNESS, transcribed from
    // `w9c2b_env_wet_vrf.vfx` (PS static combo 0; S_SHADER_QUALITY=1 :777-999 is identical).
    // V1 = PS location 1 = VS `output_1 = (vColorBlendValues.xyz, max(min(.w, 1), 0.001))`
    // (`w9c2c_env_vs_vrf.vfx`), vColorBlendValues = VertexPaintBlendParams = TEXCOORD4 = `in.paint`.
    // Source Z-up math: N = :282 _24347, P = :283 _10061, Nshade = :581 _19225.
    var puddle_scatter: f32 = 0.0;
    var wet_amount: f32 = 0.0;
    // Wet specular normal: `vec3(1.0)` = none (`w9c2b_env_wet_vrf.vfx:965` `_17121`, `w10a_env_blend_vrf.vfx:1244` `_17133`).
    var wet_n2 = vec3<f32>(1.0);
    let ambient_n = shade_n;
    let wet_v1 = vec4<f32>(in.paint.xyz, max(min(in.paint.w, 1.0), 0.001));
    if (has_wetness && nb_wet && wet_v1.z != 0.0) { // `w10a_env_blend_vrf.vfx:1051-1069` (no strength-sum gate)
        // S_USE_NEW_BLENDING=1 csgo_environment_blend F_WETNESS, `w10a_env_blend_vrf.vfx:1069-1237` (sid 32,
        // 2-layer). PVC roles as in the env path (blend member indices sit 2 lower: _m11 coverage, _m12 drying,
        // _m9 ripples, _m10 direction, _m8 rain). Source Z-up math: N = :350 _24347, P = :351 _7715.
        let wn = world_to_source(base_n);
        let wp = world_to_source(in.world_pos);
        let wns = world_to_source(shade_n); // :1027/:1039 _16308
        let wtime = frame.eye_pos.w;
        let wbias = frame.wind_dir_extra.z;
        let wet_h = nb_wet_h; // :1030/:1042 _17128
        let wnoise = textureSampleBias(tex_wet_waves, samp_repeat, wp.xy * 0.006, wbias); // :1071
        let horiz = pow(max(0.0, wn.z), mat.wet_blend.z); // :1073 g_flHorizontalSurfaceTolerance
        let ww = min(min(wet_v1.z, saturate(lighting.wet_weather.x)), 1.0 - saturate(lighting.wet_weather.y - 0.5) * 2.0); // :1077
        let wneg = saturate(ww * -10.0); // :1083
        let w0 = max(ww, 0.0); // :1084
        let nb_lvl = ((w0 - wet_h) - 0.65) + mat.wet_blend.x; // :1085 g_fPuddleHeight
        let w0e = saturate(w0 - 0.75); // :1086
        let wb1 = w0 + 4.0 * (w0e * w0e); // :1087
        let wgate = saturate(wb1 * 20.0); // :1088
        let puddle = (saturate((nb_lvl / mat.wet_puddle.y) + 0.5) * horiz) * wgate; // :1089
        let wet = max(max(max(((saturate((((wb1 * 2.0) - (mix(0.5, wnoise.w, saturate(horiz * 20.0)) * 0.5)) - (wet_h * 0.5)) + 0.25) * mat.wet_puddle.w) * wgate) * (1.0 - saturate(lighting.wet_weather.y * 2.0)), 0.0), puddle), (saturate(((nb_lvl + mat.wet_rain.z) / mat.wet_blend.y) + 0.5) * mat.wet_rain.w) * wgate); // :1090
        var rain_z: f32 = 0.0;
        var ripple_rough: f32 = 0.0;
        var pn = vec4<f32>(0.0, 0.0, 1.0, 0.0); // :1226
        if (wet > 0.5) { // :1095
            let ripple = mat.wet_rain.y * lighting.wet_weather.w; // :1097
            var rn = vec4<f32>(0.0, 0.0, 1.0, 0.0); // :1157
            if (ripple > 0.0 && puddle > 0.0) { // :1099-1111
                let d0 = normalize(vec3<f32>(-1.0, 0.2, 0.0)); // :1113
                let rs = sin(lighting.wet_extra.x); // :1114 `_m10 * 2pi`; `wet_extra.x` is uploaded in radians.
                let rc = cos(lighting.wet_extra.x);
                let dir = vec3<f32>(d0.x * rc - d0.y * rs, d0.x * rs + d0.y * rc, d0.z); // :1117-1120
                let side = -cross(dir, wn); // :1121
                let across = dot(wp, side); // :1123
                let dry = 1.0 - wet_v1.z; // :1124
                let phase = vec2<f32>(dot(wp, dir)) + vec2<f32>(0.1, -0.1) * across + vec2<f32>(8.0, 5.0) * wp.z + vec2<f32>((dry * dry) * -80.0); // :1125
                let uv_c = vec2<f32>(phase.x, across) * vec2<f32>(0.02, 0.011); // :1126
                let tc = textureSampleBias(tex_wet_waves, samp_repeat, uv_c + vec2<f32>(0.2, 0.0) * wtime, wbias); // :1127
                let c2 = tc.xy * 2.0 - vec2<f32>(1.0); // :1128
                let blur_c = saturate(length(fwidth(uv_c)) * 10.0); // :1129
                let off_c = c2 * vec2<f32>(0.1, 0.05) * wet_v1.z * mix(1.0, 0.3, blur_c); // :1130
                let uv_f = vec2<f32>(phase.y, across) * vec2<f32>(0.036, 0.0162) + c2 * 0.05; // :1135
                let tf = textureSampleBias(tex_wet_waves, samp_repeat, uv_f + vec2<f32>(0.15, 0.0) * wtime, wbias); // :1136
                var f2 = (tf.xy * 2.0 - vec2<f32>(1.0)) * 0.052 * wet_v1.z; // :1137
                f2.y = f2.y * 0.5; // :1138
                let blur_f = saturate(length(fwidth(uv_f)) * 10.0); // :1139
                let off_f = f2 * mix(1.0, 0.3, blur_f); // :1140
                let rip_xy = vec2<f32>(dot(dir.xy, off_c), dot(side.xy, off_c)) + vec2<f32>(dot(dir.xy, off_f), dot(side.xy, off_f)); // :1132-1141
                let rip = vec4<f32>(rip_xy, 0.0, wet_v1.z * (tc.z + tf.z)); // :1142-1145
                ripple_rough = ripple * (0.04 * (blur_c + blur_f)); // :1150
                rn = vec4<f32>(0.0, 0.0, 1.0, 0.0) + (rip * horiz) * ripple; // :1151
            }
            let rain = (mat.wet_rain.x * lighting.wet_weather.z) * lighting.wet_weather.z; // :1159
            if (rain > 0.0) { // :1163-1206
                let ruv = wp.xy * 0.12; // :1165 (_6617.xy == P.xy in both ripple arms)
                let ph0 = vec3<f32>(wtime * 6.5) + vec3<f32>(0.0, 0.3167, 0.6334); // :1166
                let rca = vec3<f32>(0.9713, 0.7518, 0.3624); // :1179
                let rsa = vec3<f32>(0.2377, 0.6594, 0.932); // :1180
                let rsc = vec3<f32>(0.6, 0.6661, 0.7322); // :1182
                let rain2 = rain * rain; // :1193
                var acc = vec3<f32>(0.0); // :1168
                for (var i = 0; i < 3; i++) { // :1172-1199
                    let m = mat2x2<f32>(vec2<f32>(rca[i], -rsa[i]), vec2<f32>(rsa[i], rca[i])); // :1181
                    let ph = ph0[i]; // :1183
                    let cell = ((m * ruv) * rsc[i]) + vec2<f32>(ph * 0.02); // :1184
                    let q = m * ((fract(cell) * 2.0) - vec2<f32>(1.0)); // :1185
                    let r = length(q); // :1186
                    let ring = saturate(1.0 - r * mix(3.0, 1.0, puddle)); // :1187
                    let drop = saturate(1.0 - r * 6.0); // :1188
                    let cx = floor(fract(cell.x * 0.1) * 10.0); // :1189
                    let tap = ph + ((cx + floor(fract(cell.y * 0.1) * 10.0) * (0.2 + cx)) * 8.0); // :1190-1191
                    let ring_xy = (-((((q / vec2<f32>(r)) * cos(mix(1.0, ring * 40.0 + wtime * 65.0, puddle))) * ring) * ring) * mix(2.0, 0.25, saturate(fwidth(ring) * 20.0)))
                        * ((saturate((sin((ring * mix(1.0, 4.0, puddle) + tap) * rain) - (1.0 - (0.2 * rain2) * mix(0.25, 1.0, puddle))) * 2.0) * ring) / rain2)
                        * mix(16.0, 2.0, puddle); // :1194
                    let drop_z = ((saturate((sin((((drop + tap) + 4.0) + sin(wet_h * 60.0) * 0.25) * rain) - (1.0 - rain2 * 0.02)) * 2.0) * drop) / rain2) * 28.0; // :1194
                    acc = vec3<f32>(acc.xy + ring_xy, acc.z + drop_z);
                }
                let rsv = acc * horiz; // :1200
                rn = vec4<f32>(rn.xy + rsv.xy, rn.zw); // :1201-1204
                rain_z = rsv.z; // :1205
            }
            pn = vec4<f32>(normalize(rn.xyz), rn.w); // :1213-1220
        }
        let sed = vec3<f32>(puddle * (saturate(((nb_lvl * puddle) * mat.wet_sediment.w) * 12.0) * mix(1.0, 0.25, wneg))); // :1228
        let n2 = normalize(mix(wns, pn.xyz, vec3<f32>(puddle))); // :1229
        // :1230; `_13381 * g_flColorReplace2` = layer-2 weight (:1034, 0 at :1046) * hextra1.x.
        let dark = mix(mix(albedo, pow(albedo, vec3<f32>(1.3)) * 0.8, (saturate((pow(albedo, vec3<f32>(0.25)) * (wet * roughness)) * 8.0) * mix(mix(mat.wet_darkening.x, mat.wet_darkening.y, (w1 * (1.0 - w2)) * mat.hextra1.x), mat.wet_darkening.z, w2 * mat.hextra2.x)) * mix(1.0, mix(0.3, 1.0, saturate(wn.z)), wneg)) * mix(1.0, ao, puddle), mat.wet_sediment.rgb, sed);
        puddle_scatter = puddle * (0.2 + ((0.15 * pn.w) * pn.w) * pn.w); // :1231
        ao = mix(ao, 1.0, puddle); // :1232
        reflectance = mix(reflectance, 0.035, wet); // :1233
        wet_n2 = source_to_world_vec(n2); // :1234 _17133 = _7682
        roughness = saturate(mix(roughness, mat.wet_puddle.z, max(puddle, (1.0 - pow(roughness, 2.0)) * wet)) + (ripple_rough + length(fwidth(n2)) * 0.5)); // :1235
        shade_n = source_to_world_vec(normalize(mix(wns, pn.xyz, sed))); // :1236
        albedo = fma(mix(dark, dark * vec3<f32>(0.75, 0.62, 0.28), vec3<f32>(saturate((puddle * wneg) * 0.6))), vec3<f32>(1.0 + rain_z), vec3<f32>(rain_z * 0.1)); // :1237
    } else if (has_wetness && (mat.wet_puddle.x + mat.wet_puddle.w) > 0.0 && wet_v1.z > 0.0) { // :746-774
        var surf_h: f32 = 0.5;
        if ((flags1 & 131072u) != 0u) {
            // `NativeWetHeight::uv` affine transform + uv set (g_tHeight1, :470-478).
            let wet_uv = eval_affine(mat.wet_height_u, mat.wet_height_v, in.uv, in.uv2, in.world_pos, base_n);
            surf_h = textureSampleBias(tex_height0, samp_repeat, wet_uv, frame.wind_dir_extra.z).r;
            if (mat.wet_height_v.w > 0.5) { surf_h = max(0.0, surf_h); } // :479-484
        }
        let wn = world_to_source(base_n);
        let wp = world_to_source(in.world_pos);
        let wns = world_to_source(shade_n);
        let wtime = frame.eye_pos.w;
        let wbias = frame.wind_dir_extra.z;
        let wnoise = textureSampleBias(tex_wet_waves, samp_repeat, wp.xy * 0.006, wbias); // :776
        let horiz = pow(max(0.0, wn.z), 32.0); // :777-778
        let ww = min(min(wet_v1.z, saturate(lighting.wet_weather.x)), 1.0 - saturate(lighting.wet_weather.y - 0.5) * 2.0); // :782
        let wneg = saturate(ww * -10.0); // :788
        let w0 = max(ww, 0.0); // :789
        let w0e = saturate(w0 - 0.75); // :790
        let w1 = w0 + 4.0 * (w0e * w0e); // :791
        let edge_lvl = w1 - mat.wet_rain.z; // :792 g_fWetEdgeSpread
        let wgate = saturate(w1 * 20.0); // :793
        var puddle_n = vec4<f32>(0.0, 0.0, 1.0, 0.0); // :808
        var lvl = max(0.0, (w1 * horiz) - mat.wet_rain.z); // :809
        if ((flags1 & 65536u) != 0u) { // :797-805 g_bPuddlesOnVerticalSurfaces
            puddle_n = vec4<f32>(wn, 0.0);
            lvl = max(0.0, edge_lvl);
        }
        let soft = max(0.001, mat.wet_puddle.y); // :811
        let puddle = wet_smoothstep(lvl + soft, lvl - (wet_v1.w + soft * 2.0), surf_h) * wgate; // :812
        let wet_edge = max(wet_smoothstep(w0, edge_lvl - 0.2 * w1, surf_h) * mat.wet_rain.w * wgate, puddle) * mat.wet_puddle.x; // :813
        let sed_d = (w0 - 1.0) - surf_h; // :814
        let sed = saturate(sed_d + mat.wet_darkening.w) * mat.wet_sediment.w * puddle * mix(1.0, 0.25, wneg); // :815
        let wetness = saturate(saturate(((w1 * 2.0) - mix(0.5, wnoise.w, saturate(horiz * 20.0)) * 0.5) - surf_h * 0.5 + 0.25) * mat.wet_puddle.w * wgate + puddle); // :816
        var rain_z: f32 = 0.0;
        var ripple_rough: f32 = 0.0;
        var pn = puddle_n; // :943
        if (wetness > 0.5) { // :821
            let ripple = mat.wet_rain.y * lighting.wet_weather.w; // :823
            var rn = puddle_n; // :873
            if (ripple > 0.0) { // :828-868
                let d0 = normalize(vec3<f32>(-1.0, 0.2, 0.0)); // :830
                // :831 `_m12 * 2pi`; `wet_extra.x` is already uploaded in radians.
                let rs = sin(lighting.wet_extra.x);
                let rc = cos(lighting.wet_extra.x);
                let dir = vec3<f32>(d0.x * rc - d0.y * rs, d0.x * rs + d0.y * rc, d0.z); // :834-837
                let side = -cross(dir, wn); // :838
                let across = dot(wp, side); // :840
                let dry = 1.0 - wet_v1.z; // :841
                let phase = vec2<f32>(dot(wp, dir)) + vec2<f32>(0.1, -0.1) * across + vec2<f32>(8.0, 5.0) * wp.z + vec2<f32>((dry * dry) * -80.0); // :842
                let uv_c = vec2<f32>(phase.x, across) * vec2<f32>(0.02, 0.011); // :843
                let tc = textureSampleBias(tex_wet_waves, samp_repeat, uv_c + vec2<f32>(0.2, 0.0) * wtime, wbias); // :844
                let c2 = tc.xy * 2.0 - vec2<f32>(1.0); // :845
                let blur_c = saturate(length(fwidth(uv_c)) * 10.0); // :846
                let off_c = c2 * vec2<f32>(0.1, 0.05) * wet_v1.z * mix(1.0, 0.3, blur_c); // :847
                let uv_f = vec2<f32>(phase.y, across) * vec2<f32>(0.036, 0.0162) + c2 * 0.05; // :852
                let tf = textureSampleBias(tex_wet_waves, samp_repeat, uv_f + vec2<f32>(0.15, 0.0) * wtime, wbias); // :853
                var f2 = (tf.xy * 2.0 - vec2<f32>(1.0)) * 0.052 * wet_v1.z; // :854
                f2.y = f2.y * 0.5; // :855
                let blur_f = saturate(length(fwidth(uv_f)) * 10.0); // :856
                let off_f = f2 * mix(1.0, 0.3, blur_f); // :857
                let rip_xy = vec2<f32>(dot(dir.xy, off_c), dot(side.xy, off_c)) + vec2<f32>(dot(dir.xy, off_f), dot(side.xy, off_f)); // :849-858
                let rip = vec4<f32>(rip_xy, 0.0, wet_v1.z * (tc.z + tf.z)); // :859-862
                ripple_rough = ripple * (0.04 * (blur_c + blur_f)); // :866
                rn = puddle_n + (rip * horiz) * ripple; // :867
            }
            let rain = (mat.wet_rain.x * lighting.wet_weather.z) * lighting.wet_weather.z; // :876
            if (rain > 0.0) { // :880-923
                let ruv = wp.xy * 0.12; // :882 (_6616.xy == P.xy in both ripple branches)
                let ph0 = vec3<f32>(wtime * 6.5) + vec3<f32>(0.0, 0.3167, 0.6334); // :883
                let rca = vec3<f32>(0.9713, 0.7518, 0.3624); // :896
                let rsa = vec3<f32>(0.2377, 0.6594, 0.932); // :897
                let rsc = vec3<f32>(0.6, 0.6661, 0.7322); // :899
                let rain2 = rain * rain; // :910
                var acc = vec3<f32>(0.0); // :885
                for (var i = 0; i < 3; i++) { // :888-915
                    let m = mat2x2<f32>(vec2<f32>(rca[i], -rsa[i]), vec2<f32>(rsa[i], rca[i])); // :898
                    let ph = ph0[i]; // :900
                    let cell = ((m * ruv) * rsc[i]) + vec2<f32>(ph * 0.02); // :901
                    let q = m * ((fract(cell) * 2.0) - vec2<f32>(1.0)); // :902
                    let r = length(q); // :903
                    let ring = saturate(1.0 - r * mix(3.0, 1.0, puddle)); // :904
                    let drop = saturate(1.0 - r * 6.0); // :905
                    let cx = floor(fract(cell.x * 0.1) * 10.0); // :906
                    let tap = ph + ((cx + floor(fract(cell.y * 0.1) * 10.0) * (0.2 + cx)) * 8.0); // :907-908
                    let ring_xy = (-((((q / vec2<f32>(r)) * cos(mix(1.0, ring * 40.0 + wtime * 65.0, puddle))) * ring) * ring) * mix(2.0, 0.25, saturate(fwidth(ring) * 20.0)))
                        * ((saturate((sin((ring * mix(1.0, 4.0, puddle) + tap) * rain) - (1.0 - (0.2 * rain2) * mix(0.25, 1.0, puddle))) * 2.0) * ring) / rain2)
                        * mix(16.0, 2.0, puddle); // :911
                    let drop_z = ((saturate((sin((((drop + tap) + 4.0) + sin(surf_h * 60.0) * 0.25) * rain) - (1.0 - rain2 * 0.02)) * 2.0) * drop) / rain2) * 28.0; // :911
                    acc = vec3<f32>(acc.xy + ring_xy, acc.z + drop_z);
                }
                let rsv = acc * horiz; // :917
                rn = vec4<f32>(rn.xy + rsv.xy, rn.zw); // :918-921
                rain_z = rsv.z; // :922
            }
            pn = vec4<f32>(normalize(rn.xyz), rn.w); // :930-934
        }
        let p_str = puddle * mat.wet_puddle.x; // :945
        let sed_v = wet_edge * sed; // :946
        let n2 = normalize(mix(wns, pn.xyz, vec3<f32>(saturate(p_str * 4.0)))); // :947
        wet_n2 = source_to_world_vec(n2); // :954 _17121 = _13712
        let wet_amt = max(max(wetness * (1.0 - saturate(lighting.wet_weather.y * 2.0)), 0.0), wet_edge); // :948
        // :949; `mix(1, 0.25, _13960)` is the snow-layer term, 0 without g_bSnowLayer1 (:740).
        let dark = mix(albedo, pow(albedo, vec3<f32>(1.3)) * 0.8, (saturate((pow(albedo, vec3<f32>(0.25)) * (wet_amt * roughness)) * 8.0) * mat.wet_darkening.x) * mix(1.0, mix(0.3, 1.0, saturate(wn.z)), wneg));
        // :957 (uses the material AO before :951 replaces it)
        albedo = fma(mix((mix(dark, dark * 0.5, vec3<f32>(saturate(puddle * 1.5))) * mix(1.0, ao, wet_edge)) * mix(1.0, 1.0 - sed_d, sed), mat.wet_sediment.rgb, vec3<f32>(sed_v)), vec3<f32>(1.0 + rain_z), vec3<f32>(rain_z * 0.1));
        ao = mix(ao, 1.0, wet_edge); // :951
        puddle_scatter = p_str * (0.2 + ((0.15 * pn.w) * pn.w) * pn.w); // :952
        reflectance = mix(reflectance, 0.035, wet_amt); // :953
        roughness = saturate(mix(roughness, mat.wet_puddle.z, wet_amt) + (ripple_rough + length(fwidth(n2)) * 0.5)); // :955
        shade_n = source_to_world_vec(normalize(mix(wns, pn.xyz, vec3<f32>(sed_v)))); // :956
        wet_amount = wet_edge; // :950
    }

    // 7. Interior Parallax Windows (`csgo_simple_3layer_parallax`)
    var parallax_emissive = vec3<f32>(0.0);
    if (has_parallax) {
        let p = parallax_interior(in.world_pos, base_n, in.uv, view_dir, albedo, has_normal0, authored_tangent);
        albedo = p.color;
        parallax_emissive = p.emission;
    }

    let is_generic = (flags1 & (1u << 26u)) != 0u;
    let direct_specular = !is_generic || (flags1 & (1u << 27u)) != 0u;
    let indirect_specular = !is_generic || (flags1 & (1u << 28u)) != 0u;
    // 8. Specular AA. VRF `FinishHeightMaterial` calls `AdjustRoughnessByGeometricNormal`
    // unconditionally (surface_height_layers.slang:242; csgo_vertexlitgeneric.frag.slang:95), so
    // the geometric-normal curvature floor applies to every surface, not only foliage. Its body is
    // not on disk; this is the same form the foliage lane already used. The extra normal-map
    // variance clamp below is ours (not in VRF) and stays to keep normal-mapped highlights stable.
    let gx = dpdx(base_n);
    let gy = dpdy(base_n);
    let geom_r = pow(clamp(max(dot(gx, gx), dot(gy, gy)), 0.0, 1.0), 0.333);
    if (is_foliage) {
        let auth_r = clamp(((roughness - 0.5) * mat.foliage_surface.y + 0.5) * mat.foliage_surface.z, 0.0, 1.0);
        roughness = max(geom_r, auth_r);
    } else {
        roughness = max(roughness, geom_r);
    }
    if (!is_generic && !is_foliage && has_normal0) {
        let nx = dpdx(shade_n);
        let ny = dpdy(shade_n);
        let variance = min((dot(nx, nx) + dot(ny, ny)) * 0.12, 0.06);
        roughness = clamp(sqrt(min(1.0, roughness * roughness + variance)), 0.05, 1.0);
    }

    // 9. Baked Lightmap / Vertex Light / Hemisphere Indirect + Sun Visibility
    var indirect_light: vec3<f32>;
    var sun_vis: f32 = 1.0;

    if (use_lm) {
        let lm_irr = textureSample(lm_irradiance, samp_clamp, in.lm_uv.xy).rgb;
        var irr = lm_irr;
        if (frame.sun_color.w > 0.5) {
            let dir_tbn = build_tbn(in.world_pos, base_n, in.uv, authored_tangent);
            let tangent_n = normalize(transpose(dir_tbn) * shade_n);
            let lm_dir = textureSample(lm_directional, samp_clamp, in.lm_uv.xy).rgb;
            if (is_generic) {
                let curvature = length(fwidth(base_n)) / length(fwidth(in.world_pos));
                irr = generic_directional_irradiance(lm_irr, lm_dir, tangent_n, curvature);
            } else {
                irr = lm_irr * eval_directional_lightmap(lm_dir, tangent_n);
            }
        }
        let lm_max = max(lm_irr.r, max(lm_irr.g, lm_irr.b));
        if (!is_generic && has_vlight) {
            let v_max = max(in.vlight.r, max(in.vlight.g, in.vlight.b));
            if (v_max > 0.0) {
                let unbaked = 1.0 - smoothstep(1.0 / 1024.0, 1.0 / 256.0, lm_max / max(v_max, 1e-6));
                irr = mix(irr, in.vlight.rgb, unbaked);
            }
        }
        if (frame.sky_color.w > 0.5) {
            sun_vis = clamp(1.0 - dot(shadow_sample, frame.shadow_mask), 0.0, 1.0);
        }
        indirect_light = irr;
    } else if (has_vlight) {
        // The scene builder packs the probes' sun visibility in the fourth
        // vertex-light component, including for vertexlitgeneric props.
        sun_vis = in.vlight.a;
        indirect_light = in.vlight.rgb;
    } else {
        // VRF `ApplyEnvironmentDiffuse` (lighting.slang:693-713): with no lightmap, probe or vertex
        // stream, the indirect diffuse is the environment map at roughness 1 along the normal, and
        // `CalculateSunLighting` (lighting.slang:126-147) has no baked visibility to apply.
        indirect_light = sample_local_ibl_detailed(in.world_pos, shade_n, 1.0, IBL_STANDARD).color;
        sun_vis = select(1.0, 0.45, is_sky);
        // Non-lightmapped props without vertex light: sample the baked actor probes when the
        // map ships them; only maps without any probes keep the environment fallback.
        let map_has_probes = probe_params.face_size_and_count.w > 0.5
            || probe_params.grid_origin_has_grid.w > 0.5;
        if (!is_sky && map_has_probes) {
            let probe = evaluate_map_actor_probe(in.world_pos, shade_n);
            indirect_light = probe.rgb;
            sun_vis = probe.a;
        }
    }

    // Lightmapped maps put near static casters in separate cascades. Both baked
    // lightmaps and vertex lighting miss thin occluders between their samples.
    if (!is_sky && frame.sky_color.w > 0.5 && !is_dynamic_prop && (use_lm || has_vlight)) {
        sun_vis = resolve_baked_sun_shadow(sun_vis, in.world_pos, base_n);
    }

    // 968dc392 pixelProbes / foliageProbes: foliage always uses the per-pixel probe sample;
    // other two-sided / transmissive props keep the baked term on front faces only
    // (TSL `select(faceDirection > 0, baked, sampled)`).
    if ((flags1 & 8388608u) != 0u && probe_params.face_size_and_count.w > 0.5) {
        let sampled = evaluate_map_actor_probe(in.world_pos, shade_n);
        if (is_foliage) {
            indirect_light = sampled.rgb;
            sun_vis = sampled.a;
        } else {
            indirect_light = select(sampled.rgb, indirect_light, front_facing);
            sun_vis = select(sampled.a, sun_vis, front_facing);
        }
    }

    if (!is_sky && !is_water && sun_vis > select(0.001, 0.0, is_generic)) {
        let csm = sample_sun_shadow_csm(in.world_pos, base_n, in.clip_pos.xy);
        // _24154 = CSM * baked visibility (lightmapped dyn 4 and vertexlit dyn 2/4).
        sun_vis = select(min(sun_vis, csm), sun_vis * csm, is_generic);
    }

    // Foliage vertex AO & height boost
    if (is_foliage && (mat.foliage_vlight.x != 0.0 || mat.foliage_vlight.z != 0.0)) {
        let fp = clamp(in.vcolor.ga, vec2<f32>(0.001), vec2<f32>(1.0));
        let f_ao = mix(1.0, pow(fp.y, mat.foliage_vlight.y), mat.foliage_vlight.x);
        let f_hi = 1.0 + mat.foliage_vlight.z * pow(fp.x, mat.foliage_vlight.w);
        ao = ao * f_ao;
        indirect_light = indirect_light * f_hi;
    }

    // 10. Direct Sun GGX + Local IBL Split-Sum Specular + Baked Local Lights
    // Wet dual normal: `w9c2b_env_wet_vrf.vfx:1167` `_17892 = mix(_24595, _13694, all(_24595 == 1))`
    // (blend `w10a_env_blend_vrf.vfx:1299-1305`). Specular uses n2 (sun :1319/:1335, local :1605/:1621,
    // IBL :1643/:1650/:1702); diffuse / NdotL stay on the base normal `_13694` (:1320, :1606). Dry: spec_n == shade_n.
    let spec_n = select(wet_n2, shade_n, all(wet_n2 == vec3<f32>(1.0)));
    let ndotl = max(dot(shade_n, sun_dir), 0.0);
    let ndotv = max(dot(shade_n, view_dir), 0.001);
    let f0 = mix(vec3<f32>(reflectance), albedo, metalness);
    let diffuse_albedo = albedo * (1.0 - metalness);

    // Valve world sun lobe, identical in `w9c2b_env_wet_vrf.vfx:1333-1342`, `w10a_env_blend_vrf.vfx:1505-1514`
    // and `w9a_csgo_complex_vrf.vfx:1079-1088`: _17301 = max(_21818, PVL._m9.w); a2 = r^4;
    // d = NoH^2 * (a2 - 1) + 1 with NoH = dot(H, n2) unclamped; spec = F0 * a2 / (d^2 * LoH^2 * (4r + 2)) * NoL.
    // No Fresnel, no Smith term, no 1/pi, no peak clamp. `_m9.w` (sun min roughness) is CPU-fed and absent from
    // every decompile -> r = roughness (OPEN). `roughness` already carries `_21818` (:1173 geometric floor).
    let half_vec = normalize(sun_dir + view_dir); // :1334
    let ndoth = dot(half_vec, spec_n); // :1335 dot(H, n2)
    let ldoth = max(0.0, dot(sun_dir, half_vec)); // :1336
    let sun_r4 = (roughness * roughness) * (roughness * roughness); // :1338-1339
    let sun_d = ((ndoth * ndoth) * (sun_r4 - 1.0)) + 1.0; // :1340
    var sun_spec = f0 * (sun_r4 / (((sun_d * sun_d) * (ldoth * ldoth)) * ((roughness * 4.0) + 2.0))); // :1342 (x NoL below)
    if (is_generic && direct_specular) {
        // csgo_lightmappedgeneric quality-one PS dyn 4: _9841, _24198 and _24878.
        let sun_r = max(roughness, frame.wind_dir_extra.w);
        sun_spec = csgo_sun_fresnel(f0, ldoth) *
            csgo_sun_ggx(sun_r, ndoth, ndotl, max(0.0, dot(spec_n, view_dir)));
    }
    // Wet sheen diffuse `:1323-1327` (blend `:1495-1499`): s = saturate(_17119), _17119 = puddle * (0.2 + 0.15 * w^3)
    // (`:952`, blend `:1231` = `puddle_scatter`); replaces only the diffuse NoL `_13811`.
    var sun_diff = ndotl; // :1321
    if (puddle_scatter > 0.0) { // :1323
        let sun_n2l = dot(spec_n, sun_dir); // :1325
        let sun_s = saturate(puddle_scatter); // :1326
        sun_diff = mix(ndotl, (((0.5 + (ndotl * 0.5)) + pow(1.0 - saturate(sun_n2l), 4.0)) * saturate((sun_n2l + 0.2) * 4.0)) * saturate(mix(dot(mix(shade_n, spec_n, vec3<f32>(10.0)), sun_dir), 1.0, sun_s)), sun_s); // :1327
    }
    // :1317 the whole sun term is skipped unless dot(L, N) * shadow > 0 (sheen is non-zero at NoL = 0).
    let sun_gate = select(0.0, 1.0, (dot(sun_dir, shade_n) * sun_vis) > 0.0);
    // Wave 10D-1a2: Valve `D_BAKED_LIGHTING_FROM_LIGHTMAP=1` tail, identical in `w10d1a2_env_lm_vrf.vfx:1662-1722`
    // (csgo_environment dyn=4), `w10a_env_blend_vrf.vfx:1814-1874` (csgo_environment_blend dyn=4) and
    // `w10d1a2_complex_lm_vrf.vfx:907-932` (csgo_complex dyn=4).
    // Direct accumulators (:1363 `_24880` diffuse, `_9718` spec; the clustered-light loop adds into both, :1394/:1657-1658).
    // Direct diffuse is NOT occluded; direct specular, lightmap diffuse and the cubemap all take `_20418` below.
    let local_out = eval_baked_local_lights(
        in.world_pos,
        shade_n,
        spec_n,
        puddle_scatter,
        view_dir,
        roughness,
        f0,
        shadow_sample,
        has_transmissive,
        base_n,
        is_generic && direct_specular,
    );
    let sun_light = frame.sun_color.rgb * (sun_vis * sun_gate); // :1361 _16809 = PVL._m9 * shadow (gated by :1317)
    var direct_diffuse = sun_diff * sun_light + local_out.diffuse; // :1363 _24880 (+ local _16324)
    var direct_spec = sun_spec * ndotl * sun_light + local_out.specular; // :1362 _9718 (+ local _13148)
    if (!is_sky) {
        // Transient dynamic point lights ride the same clustered accumulators (diffuse un-occluded, spec x `_20418`).
        let dyn_pt = evaluate_dynamic_point_lights_pbr(in.world_pos, shade_n, view_dir, roughness, f0, 1.0, 0.0, 0.0, spec_n);
        direct_diffuse = direct_diffuse + dyn_pt.diffuse;
        direct_spec = direct_spec + dyn_pt.specular;
    }
    var screen_sao = 1.0;
    if (!is_sky && frame.render_params.z < 0.5) {
        screen_sao = sample_dynamic_ao(in.clip_pos, base_n);
    }
    if (mat.generic_ao_scale.x > 0.0) {
        // w10g2_vertexlit_vrf.vfx:5183-5191.
        ao = min(mix(1.0, 2.0 * ao, mat.generic_ao_scale.x), 1.0);
    }
    let lm_ao = screen_sao * ao; // :1675 _20418 = _21712 (screen AO) * _16307 (g_tAmbientOcclusion)
    // Analytic env BRDF (:1662-1672): _17172 = roughness, NoV = max(0, dot(-I, n2)).
    let env_c = (vec4<f32>(-1.0, -0.0275, -0.572, 0.022) * roughness) + vec4<f32>(1.0, 0.0425, 1.04, -0.04); // :1668
    let env_nov = max(0.0, dot(view_dir, spec_n)); // :1670 dot(_12240 = -I, _7507 = n2)
    let env_ab = (vec2<f32>(-1.04, 1.04) * ((min(env_c.x * env_c.x, exp2(-9.28 * env_nov)) * env_c.x) + env_c.y)) + env_c.zw; // :1670
    let env_brdf = mix(vec3<f32>(env_ab.y), vec3<f32>(env_ab.x + env_ab.y), f0); // :1672 _11427, :1722 mix(.xxx, .yyy, F0)
    let spec_ray = specular_dominant_dir(spec_n, view_dir, roughness); // :1722 normalize(mix(n2, reflect(I, n2), ..))
    // Cube LOD `PVL._m7.y * sqrt(r)` == `sqrt(roughness) * max_mip` inside `sample_local_ibl_detailed`.
    var env_spec = vec3<f32>(0.0);
    var indirect_diffuse = indirect_light;
    if (indirect_specular) {
        if (is_generic && lighting.ibl_flags.z > 0.5) {
            // Lightmapped PS sid 6150 dyn 4 :2377-2395, vertexlit PS sid 2051 dyn 2/4.
            let lut_uv = vec2<f32>(roughness, sqrt(1.0 - env_nov)) * 0.984375 + vec2<f32>(0.0078125);
            let endpoints = textureSampleLevel(brdf_lut, samp_clamp, lut_uv, 0.0).rg;
            let spec_single = mix(vec3<f32>(endpoints.x), vec3<f32>(endpoints.y), f0);
            let missing = 1.0 - endpoints.y;
            let average = f0 + (vec3<f32>(1.0) - f0) * 0.0476190485060214996337890625;
            let spec_multiple = (spec_single * average / (vec3<f32>(1.0) - average * missing)) * missing;
            let spec_weight = spec_single + spec_multiple;
            indirect_diffuse = indirect_light * (vec3<f32>(1.0) - spec_weight);
            let env = sample_local_ibl_detailed(in.world_pos, spec_ray, roughness, IBL_GENERIC);
            let captured = dot(vec4<f32>(world_to_source(spec_n), 1.0), env.normalization);
            if (env.coverage > 0.0 && captured > 0.0) {
                let ambient_luma = dot(indirect_light, vec3<f32>(0.2125, 0.7154, 0.0721));
                env_spec = env.color * min(ambient_luma / captured, csgo_env_normalization_cap(roughness)) * spec_weight;
            }
            let rough_sum = roughness + roughness;
            let rough_sum_sq = rough_sum * rough_sum;
            direct_spec *= vec3<f32>(1.0) + f0 * ((0.125 * (rough_sum_sq * rough_sum_sq)) * saturate(dot(spec_n, view_dir)));
        } else {
            let env_cube = sample_local_ibl_detailed(in.world_pos, spec_ray, roughness, select(IBL_STANDARD, IBL_WET, has_wetness && puddle_scatter > 0.0)).color;
            let lit_d = direct_diffuse + indirect_light; // :1674 _16991 = _16324 + lightmap
            let env_norm = (normalize(lit_d + vec3<f32>(0.001)) * clamp(length(lit_d), 0.0, 1.75))
                * (vec3<f32>(1.0) + (normalize(indirect_light + vec3<f32>(0.001)) * 0.5));
            env_spec = env_brdf * env_cube * env_norm;
        }
    }
    var color = (direct_diffuse + indirect_diffuse * lm_ao) * diffuse_albedo
        + select(vec3<f32>(0.0), direct_spec, direct_specular) * lm_ao
        + env_spec * lm_ao;

    // Back-lit foliage/material transmission (`csgo_foliage` / `csgo_complex`)
    if (has_transmissive) {
        let trans_col = select(
            textureSampleBias(tex_layer2, samp_repeat, in.uv, frame.wind_dir_extra.z).rgb * in.tint.rgb,
            albedo,
            (flags1 & 8u) != 0u,
        );
        let back_nol = max(dot(-base_n, sun_dir), 0.0);
        let t_vis = select(sun_vis, 1.0, (flags1 & 16u) != 0u);
        color = color + (frame.sun_color.rgb * (back_nol * t_vis) + local_out.transmitted) * trans_col;
    }

    // Self-Illumination (`csgo_complex` / `csgo_vertexlitgeneric`)
    if (has_self_illum) {
        let si_base_uv = select(in.uv, in.uv2, (flags1 & 32768u) != 0u);
        let si_uv = si_base_uv + mat.self_illum_params.zw * frame.eye_pos.w;
        let si_mask = textureSampleBias(tex_self_illum, samp_repeat, si_uv, frame.wind_dir_extra.z).rgb;
        let si_gain = mat.self_illum_params.y * exp2(mat.self_illum_tint.w);
        // csgo_complex S_SELF_ILLUM=1 PS (w9c2b_complex_si_vrf.vfx:305,926):
        // si = mask.rgb * g_vSelfIllumTintScaled; out += mix(si, si * albedo, g_flSelfIllumAlbedoFactor).
        let si = si_mask * mat.self_illum_tint.rgb * si_gain;
        color = color + mix(si, si * albedo, vec3<f32>(mat.self_illum_params.x));
    }

    color = color + parallax_emissive;

    // 12. Atmospheric Fog (Gradient + Cubemap)
    let fog = eval_map_fog(in.world_pos, frame.eye_pos.xyz);
    if ((flags1 & 524288u) != 0u) {
        color = color * fog.a;
    } else {
        color = color * fog.a + fog.rgb;
    }

    return vec4<f32>(max(color, vec3<f32>(0.0)), alpha);
}
