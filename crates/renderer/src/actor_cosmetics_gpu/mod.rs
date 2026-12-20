//! Full Source 2 character/weapon PBR GPU pipeline, custom agent/glove/skin/sticker/accessory
//! bounded LRU cache (ActorCosmeticsCache), MDAT attachment queries, and ibe_charm_swing
//! spring physics solver.

mod async_loader;
mod cache;
mod charm;
mod charm_solver;
mod geometry;
mod ibl;
mod model;
mod model_runtime;
mod pipelines;
mod player_visibility;
mod surface_features;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_shader_contract;
#[cfg(test)]
mod tests_surface_features;
#[cfg(test)]
mod tests_w10d1b;
#[cfg(test)]
mod tests_w10d1c;
mod textures;
mod variants;

use bytemuck::{Pod, Zeroable};
use glam::Mat4;

pub use self::async_loader::{AsyncCosmeticsLoader, MAX_COSMETIC_UPLOADS_PER_FRAME};
pub use self::cache::{ActorCosmeticsCache, AgentCacheKey, WeaponCacheKey};
pub use self::charm::{
    CHARM_INERTIA_ACCEL_CLAMP, CHARM_INERTIA_ACCEL_GAIN, CHARM_INERTIA_FORWARD_GAIN,
    CHARM_INERTIA_HISTORY_SECONDS, CHARM_INERTIA_LATERAL_GAIN, CHARM_INERTIA_MAX_DT_SECONDS,
    CHARM_INERTIA_MAX_PITCH_RATE_DEG_PER_SEC, CHARM_INERTIA_MAX_YAW_RATE_DEG_PER_SEC,
    CHARM_INERTIA_RECOIL_GAIN, CHARM_INERTIA_TELEPORT_SPEED_THRESHOLD, CharmFireSample,
    CharmImpulseSample, CharmInertiaTracker, CharmMotionSample, charm_spring_response,
    compute_charm_impulses,
};
pub use self::charm_solver::CharmSwingSolver;
pub use self::ibl::ActorIblResources;
pub use self::model::{EyeRigIndices, GpuCosmeticDraw, GpuCosmeticModel};
pub use self::pipelines::ActorPbrPipelines;
pub use self::player_visibility::{DEFAULT_PLAYER_VIS_STRENGTH, PlayerVisibilityPass};
// Material feature flag bits matching `shaders/actor_pbr.wgsl`.
pub const FLAG_HAS_NORMAL: u32 = 1 << 0;
pub const FLAG_NORMAL_ROUGHNESS_BLUE: u32 = 1 << 1;
pub const FLAG_HAS_AO: u32 = 1 << 2;
pub const FLAG_HAS_RM: u32 = 1 << 3;
pub const FLAG_PACKED_SURFACE: u32 = 1 << 4;
pub const FLAG_METAL_FROM_ALPHA: u32 = 1 << 5;
pub const FLAG_HAS_CLOTH_SHEEN: u32 = 1 << 6;
pub const FLAG_HAS_SKIN_SSS: u32 = 1 << 7;
pub const FLAG_HAS_ANISO: u32 = 1 << 8;
pub const FLAG_HAS_SPHERICAL_ANISO: u32 = 1 << 9;
pub const FLAG_HAS_EYEBALLS: u32 = 1 << 10;
pub const FLAG_HAS_DISTANCE_CONTRAST: u32 = 1 << 11;
pub const FLAG_IS_CUTOUT: u32 = 1 << 12;
pub const FLAG_IS_BLEND: u32 = 1 << 13;
pub const FLAG_IS_ADDITIVE: u32 = 1 << 14;
pub const FLAG_IS_UNLIT: u32 = 1 << 15;
pub const FLAG_IS_WEAPON: u32 = 1 << 16;
pub const FLAG_HAS_STICKERS: u32 = 1 << 17;
pub const FLAG_IS_STATTRAK: u32 = 1 << 18;
pub const FLAG_EYE_POINT_AT_TARGET: u32 = 1 << 19;
pub const FLAG_IS_HAIR: u32 = 1 << 20;
/// `F_SELF_ILLUM` (`csgo_weapon` / `csgo_vertexlitgeneric`): masked HDR emission.
pub const FLAG_HAS_SELF_ILLUM: u32 = 1 << 21;
/// `F_DETAIL_TEXTURE == 1` (Mod2X) albedo detail.
pub const FLAG_HAS_DETAIL: u32 = 1 << 22;
/// `csgo_character` `g_tMetalness.a` rim mask bound in `tex_ao` (`@binding(3)`).
pub const FLAG_HAS_RIM_MASK: u32 = 1 << 23;
/// Two-sided draws keep CCW winding even in the mirrored viewmodel.
pub const FLAG_TWO_SIDED: u32 = 1 << 24;

pub(super) const MAX_STICKER_FINISHES: usize = 8;

/// Full skinned vertex layout including welded smooth normal, tangent + handedness, and UV2.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct ActorVertexFull {
    pub pos: [f32; 3],
    pub normal: [f32; 3],
    pub smooth_normal: [f32; 3],
    pub tangent: [f32; 4],
    pub uv: [f32; 2],
    pub uv2: [f32; 2],
    pub joints: [u8; 4],
    pub weights: [u8; 4],
    /// Curvature and stream presence. The presence lane is flat in the fragment shader.
    pub sss_curvature: [f32; 2],
}

impl ActorVertexFull {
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
                format: wgpu::VertexFormat::Float32x3,
                offset: 24,
                shader_location: 2,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 36,
                shader_location: 3,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x2,
                offset: 52,
                shader_location: 4,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x2,
                offset: 60,
                shader_location: 5,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Uint8x4,
                offset: 68,
                shader_location: 6,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Unorm8x4,
                offset: 72,
                shader_location: 7,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x2,
                offset: 76,
                shader_location: 8,
            },
        ],
    };
}

/// Frame-level uniforms for `shaders/actor_pbr.wgsl` (`@group(0) @binding(0)`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct ActorPbrFrameUniforms {
    pub view_proj: [[f32; 4]; 4],
    pub viewmodel_to_world: [[f32; 4]; 4],
    /// Eye XYZ with 0 for world, +1 for right-hand and −1 for left-hand viewmodels.
    pub eye_pos: [f32; 4],
    /// `[sun_x, sun_y, sun_z, min_roughness]`.
    pub sun_dir: [f32; 4],
    /// `[sun_r, sun_g, sun_b, first_person_legs_distortion]`.
    pub sun_color: [f32; 4],
    /// `[sky_r, sky_g, sky_b, has_sky_cube (0 or 1)]`.
    pub sky_color: [f32; 4],
    /// `[ground_r, ground_g, ground_b]` (12 bytes) + `mip_bias` (4 bytes) matching `actor_pbr.wgsl`.
    pub ground_color: [f32; 3],
    pub mip_bias: f32,
    /// `[intensity_r, intensity_g, intensity_b, backdrop_yaw_rad]`.
    pub backdrop_intensity: [f32; 4],
    /// XYZ: anchor. W: ironsight for viewmodels or first-person leg fade for world draws.
    pub viewmodel_anchor: [f32; 4],
    /// Cutaway clip plane `[nx, ny, nz, d]`.
    pub clip_plane: [f32; 4],
}

impl Default for ActorPbrFrameUniforms {
    fn default() -> Self {
        Self {
            view_proj: Mat4::IDENTITY.to_cols_array_2d(),
            viewmodel_to_world: Mat4::IDENTITY.to_cols_array_2d(),
            eye_pos: [0.0, 0.0, 0.0, 0.0],
            sun_dir: [0.4, 0.85, 0.33, 0.04],
            sun_color: [1.8, 1.7, 1.5, 0.0],
            sky_color: [0.45, 0.55, 0.72, 0.0],
            ground_color: [0.22, 0.20, 0.18],
            mip_bias: 0.0,
            backdrop_intensity: [1.0, 1.0, 1.0, 0.0],
            viewmodel_anchor: [0.0, 0.0, 0.0, 0.0],
            clip_plane: [0.0, -1.0, 0.0, 1e9],
        }
    }
}

/// Material uniforms matching `ActorPbrMaterialUniforms` in `shaders/actor_pbr.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct ActorPbrMaterialUniforms {
    /// `[flags, ao_channel, sticker_count, stattrak_count]`.
    pub flags: [u32; 4],
    /// `[alpha_cutoff, metalness, reflectance, metalness_transition_bias]`.
    pub surface_params: [f32; 4],
    /// `[metalness_min, metalness_max, ironsight_mode, ironsight_param]`.
    pub metal_and_opacity: [f32; 4],
    /// `[linear_r, linear_g, linear_b, base_alpha]`.
    pub linear_tint: [f32; 4],
    /// `[sheen_r, sheen_g, sheen_b, sheen_scale]`.
    pub cloth_sheen: [f32; 4],
    /// `[soft_r, soft_g, soft_b, curvature_scale]`.
    pub skin_params: [f32; 4],
    /// `[pole_x, pole_y, pole_z, angle]`.
    pub spherical_aniso: [f32; 4],
    /// `[avg_r, avg_g, avg_b, exposure]`.
    pub distance_contrast: [f32; 4],
    /// `[radius, iris_size, pupil_size, hue_shift]`.
    pub eye_shape: [f32; 4],
    /// `[saturation, walleye_l_deg, walleye_r_deg, 0.0]`.
    pub eye_extra: [f32; 4],
    pub eye_left_bind: [f32; 4],
    pub eye_right_bind: [f32; 4],
    pub eye_left_world: [[f32; 4]; 4],
    pub eye_right_world: [[f32; 4]; 4],
    pub eye_target_world: [f32; 4],
    pub sticker_proj_size: [f32; 4],
    /// `[pearlescent_scale, g_flHairGlossShift, g_flHairGlossRoughnessScale, g_flHairTransmission]`.
    pub material_extras: [f32; 4],
    pub sticker_levels: [[f32; 4]; MAX_STICKER_FINISHES],
    pub sticker_meta: [[f32; 4]; MAX_STICKER_FINISHES],
    pub sticker_extra: [[f32; 4]; MAX_STICKER_FINISHES],
    /// `[lin_tint_r, lin_tint_g, lin_tint_b, brightness_stops]` (`F_SELF_ILLUM`).
    pub self_illum_tint: [f32; 4],
    /// `[albedo_factor, scale, scroll_u, scroll_v]` (`F_SELF_ILLUM`).
    pub self_illum_params: [f32; 4],
    /// Detail UV affine row 0 `[a, b, c, 0]` (`F_DETAIL_TEXTURE`).
    pub detail_u: [f32; 4],
    /// Detail UV affine row 1 `[d, e, f, blend_factor]` (`F_DETAIL_TEXTURE`).
    pub detail_v: [f32; 4],
}

impl Default for ActorPbrMaterialUniforms {
    fn default() -> Self {
        Self {
            flags: [0; 4],
            surface_params: [0.5, 0.0, 0.04, 1.0],
            metal_and_opacity: [0.0, 1.0, 0.0, 1.0],
            linear_tint: [1.0, 1.0, 1.0, 1.0],
            cloth_sheen: [1.0, 1.0, 1.0, 0.667],
            skin_params: [0.0, 0.0, 0.0, 1.0],
            spherical_aniso: [0.0, 0.0, 1.0, 0.0],
            distance_contrast: [0.5, 0.5, 0.5, 1.0],
            eye_shape: [0.5, 0.5, 0.2, 0.0],
            eye_extra: [1.0, 0.0, 0.0, 0.0],
            eye_left_bind: [0.0; 4],
            eye_right_bind: [0.0; 4],
            eye_left_world: Mat4::IDENTITY.to_cols_array_2d(),
            eye_right_world: Mat4::IDENTITY.to_cols_array_2d(),
            eye_target_world: [0.0, 0.0, 0.0, 1.0],
            sticker_proj_size: [1.0, 1.0, 0.0, 0.0],
            material_extras: [0.0; 4],
            sticker_levels: [[0.0; 4]; MAX_STICKER_FINISHES],
            sticker_meta: [[0.0; 4]; MAX_STICKER_FINISHES],
            sticker_extra: [[0.0; 4]; MAX_STICKER_FINISHES],
            self_illum_tint: [0.0; 4],
            self_illum_params: [0.0; 4],
            detail_u: [0.0; 4],
            detail_v: [0.0; 4],
        }
    }
}

/// Precompiled render pipelines for a specific MSAA sample count for full Source 2 actor PBR.
#[derive(Debug)]
pub struct ActorPbrVariant {
    pub(super) depth_front: wgpu::RenderPipeline,
    pub(super) depth_double: wgpu::RenderPipeline,
    pub(super) depth_left_hand: wgpu::RenderPipeline,
    pub opaque_front: wgpu::RenderPipeline,
    pub opaque_double: wgpu::RenderPipeline,
    pub opaque_left_hand: wgpu::RenderPipeline,
    pub blend_front: wgpu::RenderPipeline,
    pub blend_double: wgpu::RenderPipeline,
    pub blend_left_hand: wgpu::RenderPipeline,
    pub additive_front: wgpu::RenderPipeline,
    pub additive_double: wgpu::RenderPipeline,
    pub additive_left_hand: wgpu::RenderPipeline,
}

/// Uniform parameters for actor split-sum BRDF LUT + local parallax IBL (`@group(2) @binding(12)`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct ActorIblUniforms {
    /// `[origin_x, origin_y, origin_z, cell_size]` in Source coordinates.
    pub ibl_origin_cell: [f32; 4],
    /// `[grid_dx, grid_dy, grid_dz, atlas_columns]`.
    pub ibl_grid_meta: [f32; 4],
    /// `[has_local_ibl (0/1), atlas_max_mip, has_brdf_lut (0/1), sky_max_lod]`.
    pub ibl_flags: [f32; 4],
}

impl Default for ActorIblUniforms {
    fn default() -> Self {
        Self {
            ibl_origin_cell: [0.0, 0.0, 0.0, 1.0],
            ibl_grid_meta: [1.0, 1.0, 1.0, 1.0],
            ibl_flags: [0.0, 0.0, 0.0, 5.0],
        }
    }
}
