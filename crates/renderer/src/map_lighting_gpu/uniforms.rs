use bytemuck::{Pod, Zeroable};

// 鈹€鈹€ GPU Uniform & Storage Buffer Structs (matching `map_full.wgsl` & `sky.wgsl`) 鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct FullFrameUniforms {
    pub view_proj: [[f32; 4]; 4],
    pub view: [[f32; 4]; 4],
    pub proj: [[f32; 4]; 4],
    pub eye_pos: [f32; 4],
    pub sun_dir: [f32; 4],
    pub sun_color: [f32; 4],
    pub sky_color: [f32; 4],
    pub ground_color: [f32; 4],
    pub clip_plane: [f32; 4],
    pub render_params: [f32; 4],
    pub shadow_mask: [f32; 4],
    pub backdrop_intensity: [f32; 4],
    pub opaque_info: [f32; 4],
    pub opaque_flags: [f32; 4],
    pub wind_dir_extra: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct MapMaterialUniforms {
    pub model: [[f32; 4]; 4],
    pub flags: [u32; 4],
    pub alpha_params: [f32; 4],
    pub pbr_params: [f32; 4],
    pub uv_xform: [f32; 4],
    pub scroll_anim: [f32; 4],
    pub anim_extra: [f32; 4],
    pub alpha_cutoffs0: [f32; 4],
    pub alpha_cutoffs1: [f32; 4],
    pub generic_ao_scale: [f32; 4],

    pub l0_u: [f32; 4],
    pub l0_v: [f32; 4],
    pub l1_u: [f32; 4],
    pub l1_v: [f32; 4],
    pub l2_u: [f32; 4],
    pub l2_v: [f32; 4],
    pub hband0: [f32; 4],
    pub hband1: [f32; 4],
    pub hband2: [f32; 4],
    pub n0_u: [f32; 4],
    pub n0_v: [f32; 4],
    pub n1_u: [f32; 4],
    pub n1_v: [f32; 4],
    pub n2_u: [f32; 4],
    pub n2_v: [f32; 4],
    pub ao0_u: [f32; 4],
    pub ao0_v: [f32; 4],
    pub ao1_u: [f32; 4],
    pub ao1_v: [f32; 4],
    pub ao2_u: [f32; 4],
    pub ao2_v: [f32; 4],

    pub color_tint: [f32; 4],
    pub tint1: [f32; 4],
    pub tint2: [f32; 4],

    pub hmeta0: [f32; 4],
    pub hmeta1: [f32; 4],
    pub hmeta2: [f32; 4],
    pub hextra0: [f32; 4],
    pub hextra1: [f32; 4],
    pub hextra2: [f32; 4],
    pub tinted_m0_r0: [f32; 4],
    pub tinted_m0_r1: [f32; 4],
    pub tinted_m0_r2: [f32; 4],
    pub tinted_m1_r0: [f32; 4],
    pub tinted_m1_r1: [f32; 4],
    pub tinted_m1_r2: [f32; 4],
    pub tinted_m2_r0: [f32; 4],
    pub tinted_m2_r1: [f32; 4],
    pub tinted_m2_r2: [f32; 4],
    pub facing1: [f32; 4],
    pub facing2: [f32; 4],
    pub facing_border: [f32; 4],
    pub mask_u: [f32; 4],
    pub mask_v: [f32; 4],
    pub mask_border: [f32; 4],
    pub mask_border_tint: [f32; 4],

    pub detail_u: [f32; 4],
    pub detail_v: [f32; 4],
    pub detail_params: [f32; 4],
    pub detail_tint: [f32; 4],

    pub self_illum_tint: [f32; 4],
    pub self_illum_params: [f32; 4],

    pub glass_params: [f32; 4],
    pub parallax_l0: [f32; 4],
    pub parallax_l0_em: [f32; 4],
    pub parallax_l1: [f32; 4],
    pub parallax_l1_em: [f32; 4],

    pub foliage_surface: [f32; 4],
    pub foliage_vlight: [f32; 4],
    pub foliage_wind0: [f32; 4],
    pub foliage_wind1: [f32; 4],
    pub foliage_wind2: [f32; 4],
    pub foliage_wind3: [f32; 4],

    pub wet_darkening: [f32; 4],
    pub wet_sediment: [f32; 4],
    pub wet_puddle: [f32; 4],
    pub wet_rain: [f32; 4],

    pub water_column: [f32; 4],
    pub water_fog: [f32; 4],
    pub water_decay: [f32; 4],
    pub water_waves0: [f32; 4],
    pub water_waves1: [f32; 4],
    pub water_glint: [f32; 4],
    pub water_rough: [f32; 4],
    pub water_flow0: [f32; 4],
    pub water_flow1: [f32; 4],
    pub water_flow2: [f32; 4],
    pub water_foam: [f32; 4],
    pub water_caustic: [f32; 4],
    pub water_ssr: [f32; 4],
    pub water_fade: [f32; 4],

    /// Height-blend per-layer 3x4 `correct` ColorMatrix rows (layer-major, identity when absent).
    pub correct_rows: [[f32; 4]; 9],
    /// Per-layer environment AO remap `[min, power, max, 0.0]` (`968dc392:mapSurfaceResponse.ts`).
    pub env_ao_levels: [[f32; 4]; 3],
    /// Upper-layer environment AO composition `[combine1, replace1, combine2, replace2]`.
    pub env_ao_blend: [f32; 4],
    /// Fancy-water debris `[scale, min, max, edge_sharpness]` (`g_tDebris`).
    pub water_debris: [f32; 4],
    /// Debris `[tint.rgb, reflectance]`.
    pub water_debris_tint: [f32; 4],
    /// `[oilyness, debris_wobble, debris_normal_strength, 0]`.
    pub water_debris_ext: [f32; 4],
    /// Shore foam `[scale, min, max, wobble]`.
    pub water_foam_ext: [f32; 4],
    /// `csgo_glass` `[model_tint_amount, opaque_cubemap_refraction, fog_enabled, 0]`.
    pub glass_options: [f32; 4],
    /// `csgo_water_fancy` SSR extras: x=`g_flSSRSampleJitter`, y=`g_flSSRBoostThreshold`, z=`g_flSSRBoost`.
    pub water_ssr_ext: [f32; 4],
    /// `F_WETNESS` height-map affine UV rows (`NativeWetHeight::uv`); `u.w` = uv set.
    pub wet_height_u: [f32; 4],
    pub wet_height_v: [f32; 4],
    /// `csgo_water_fancy` caustics `[g_flCausticDistortion, g_flCausticShadowCutOff, 0, 0]`.
    pub water_caustic_ext: [f32; 4],
    /// `g_vCausticsTint` (rgb, w unused).
    pub water_caustic_tint: [f32; 4],
    /// Height-blend border shape for layers 1/2 `[roughness, spread, softness, offset]` (VRF `surface_height_blend`).
    pub border_shape: [[f32; 4]; 2],
    /// Border layer `[layer_amount.x, layer_amount.y, tint_mask, enabled]`.
    pub border_layer: [[f32; 4]; 2],
    /// Border color `[tint.rgb, mode]`; mode `-1` = none, `0` multiply, `1` replace, `2` mod2x, `3` hue.
    pub border_color: [[f32; 4]; 2],
    /// `[roughness_enabled1, roughness_enabled2, 0, 0]`.
    pub border_flags: [f32; 4],
    /// `S_USE_NEW_BLENDING=1` wetness `[g_fPuddleHeight, g_fWetEdgeSoftness, g_flHorizontalSurfaceTolerance,
    /// g_flWetnessUnderlyingHeightMapInfluence]` (`w10a_env_blend_vrf.vfx:567,1012,1073,1085,1090`).
    pub wet_blend: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct GpuReflectionProbe {
    pub row0: [f32; 4],
    pub row1: [f32; 4],
    pub row2: [f32; 4],
    pub mins_slice: [f32; 4],
    pub maxs_fade0: [f32; 4],
    pub proj_mins_fade1: [f32; 4],
    pub proj_maxs_fade2: [f32; 4],
    pub normalization: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct GpuLocalLight {
    pub pos_range: [f32; 4],
    pub color_shadow: [f32; 4],
    pub dir_kind: [f32; 4],
    pub right_half_w: [f32; 4],
    pub up_half_h: [f32; 4],
    pub proj_seg: [f32; 4],
    pub soft_skirts: [f32; 4],
    pub cone_rough: [f32; 4],
    pub illum_p0: [f32; 4],
    pub illum_p1: [f32; 4],
    pub illum_p2: [f32; 4],
    pub falloff_gates: [f32; 4],
    pub weight_pad: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct LightingUniforms {
    pub ibl_origin_cell: [f32; 4],
    pub ibl_grid_meta: [f32; 4],
    pub ibl_flags: [f32; 4],
    pub grad_fog: [f32; 4],
    pub grad_fog_height: [f32; 4],
    pub grad_fog_color: [f32; 4],
    pub cube_fog: [f32; 4],
    pub cube_fog_height: [f32; 4],
    pub cube_fog_intensity: [f32; 4],
    pub fog_cube_r0: [f32; 4],
    pub fog_cube_r1: [f32; 4],
    pub fog_cube_r2: [f32; 4],
    pub wet_weather: [f32; 4],
    pub wet_extra: [f32; 4],
    /// Main-camera view-projection used to locate a fragment's light cluster cell.
    pub cluster_view_proj: [[f32; 4]; 4],
    /// x = cluster near `w`, y = log-depth slice scale, zw = 0.
    pub cluster_params: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct SkyEffectVertex {
    pub pos: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
    pub tint: [u8; 4],
}

impl SkyEffectVertex {
    pub const LAYOUT: wgpu::VertexBufferLayout<'static> = wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &[
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x3,
                offset: 0,
                shader_location: 0,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x3,
                offset: 12,
                shader_location: 1,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x2,
                offset: 24,
                shader_location: 2,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Unorm8x4,
                offset: 32,
                shader_location: 3,
            },
        ],
    };
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct SkyEffectUniforms {
    pub view_proj: [[f32; 4]; 4],
    pub inv_proj: [[f32; 4]; 4],
    pub eye_time: [f32; 4],
    pub color_tint: [f32; 4],
    pub scroll_opacity: [f32; 4],
    pub fresnel_params: [f32; 4],
    pub fade_params: [f32; 4],
    pub mask0_params: [f32; 4],
    pub mask1_params: [f32; 4],
    pub mask2_params: [f32; 4],
    pub feather_vp: [f32; 4],
    pub fog_grad: [f32; 4],
    pub fog_color: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct RopeVertex {
    pub pos: [f32; 3],
    pub span: [f32; 3],
    pub curve: [f32; 4],
    pub cable: [f32; 2],
    pub color: [f32; 4],
}

impl RopeVertex {
    pub const LAYOUT: wgpu::VertexBufferLayout<'static> = wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &[
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x3,
                offset: 0,
                shader_location: 0,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x3,
                offset: 12,
                shader_location: 1,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 24,
                shader_location: 2,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x2,
                offset: 40,
                shader_location: 3,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 48,
                shader_location: 4,
            },
        ],
    };
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct RopeUniforms {
    pub view: [[f32; 4]; 4],
    pub proj: [[f32; 4]; 4],
    pub eye: [f32; 4],
    pub sun_dir_vp_w: [f32; 4],
    pub sun_col_vp_h: [f32; 4],
    pub ambient_col: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct AmbientParticleUniforms {
    pub view: [[f32; 4]; 4],
    pub proj: [[f32; 4]; 4],
    pub wind_dir_spd: [f32; 4],
    pub time_pad: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct AmbientParticleInstance {
    pub source_mode: [f32; 4],
    pub speed_life: [f32; 4],
    pub gravity_bounds: [f32; 4],
    pub shape_seed: [f32; 4],
    pub appearance: [f32; 4],
    pub tint: [f32; 4],
    pub timing_mask: [f32; 4],
    pub control_point: [f32; 4],
    pub visibility: [f32; 4],
    pub emission_noise: [f32; 4],
}
