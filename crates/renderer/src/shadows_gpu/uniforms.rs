use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};

use super::omni_shadows::OmniShadowUniforms;
use super::{
    LOCAL_ATLAS_TILES, LOCAL_SHADOW_ATLAS_SIZE, MAX_DYNAMIC_POINT_LIGHTS, MAX_LOCAL_SHADOW_SLOTS,
    MAX_SMOKE_SHADOW_CASTERS, MAX_SUN_CASCADES, SUN_CASCADE_0_SIZE, SUN_CASCADE_SIZES,
    types::SmokeVoxelShadowProjection,
};

/// Creates the shared lighting and occlusion `@group(3)` bind group layout for [`SHADOW_SAMPLE_WGSL`] consumed by
/// `map_full.wgsl` and `actor_pbr.wgsl`.
pub fn create_shadow_sample_bgl(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("shadow-sample-bgl"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Depth,
                    view_dimension: wgpu::TextureViewDimension::D2Array,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Depth,
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 3,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison),
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 4,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2Array,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 5,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 6,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Depth,
                    view_dimension: wgpu::TextureViewDimension::D2Array,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 7,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 8,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 10,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 11,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 9,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
        ],
    })
}

/// `scenesystem.dll` 0xfceb: `lb_csm_receiver_plane_depth_bias`, signed at 0x1b027a.
pub(super) const CSM_RECEIVER_BIAS: f32 = f32::from_bits(0x3780_029a);

/// Exact 16-byte-aligned uniform block matching `ShadowSystemUniforms` in `shadow_sample.wgsl`
/// (2784 bytes total, zero implicit padding).
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct ShadowSystemUniforms {
    /// World-to-shadow-texture matrices for Cascade 0 (near, 2048px) and Cascade 1 (far, 1024px).
    pub sun_cascade_matrices: [[[f32; 4]; 4]; MAX_SUN_CASCADES],
    /// Per-cascade `[texel_world_size, texel_world_size / depth_range, active_uv_scale, resolution_px]`.
    pub sun_cascade_params: [[f32; 4]; MAX_SUN_CASCADES],
    /// `xyz` = unit vector toward sun (Y-up), `w` = receiver bias magnitude in depth units.
    pub sun_dir_bias: [f32; 4],
    /// `xyz` = light-space right basis, `w` = sun mode (`0=Off`, `1=Fast`, `2=Full`).
    pub sun_right_mode: [f32; 4],
    /// `xyz` = light-space up basis, `w` = active local atlas slot count (`0..=4`).
    pub sun_up_local_count: [f32; 4],
    /// Forward camera view-depth dot vector (`dot(vec4(world_pos, 1.0), sun_view_depth)`).
    pub sun_view_depth: [f32; 4],
    /// `[cascade_crossfade_width, active_cascade_count, point_light_count, smoke_sphere_count]`.
    pub sun_crossfade_counts: [f32; 4],
    /// View-depth end of each sun cascade (unused trailing cascades repeat the last split).
    pub sun_cascade_splits: [f32; 4],
    /// Up to 4 local dynamic shadow world-to-texture matrices.
    pub local_matrices: [[[f32; 4]; 4]; MAX_LOCAL_SHADOW_SLOTS],
    /// 4 atlas tile rects `[u_min, v_min, u_size, v_size]` inside the local shadow atlas.
    pub local_tiles: [[f32; 4]; MAX_LOCAL_SHADOW_SLOTS],
    /// Baked local light index assigned to each quadrant (`-1` when unused).
    pub local_slots: [i32; MAX_LOCAL_SHADOW_SLOTS],
    /// `[1.0 / LOCAL_SHADOW_ATLAS_SIZE, LOCAL_SHADOW_ATLAS_SIZE, 0.0, 0.0]`.
    pub local_atlas_params: [f32; 4],
    /// 4 dynamic combat point lights: `xyz` = world pos, `w` = radius.
    pub point_pos_radius: [[f32; 4]; MAX_DYNAMIC_POINT_LIGHTS],
    /// 4 dynamic combat point lights: `rgb` = linear color, `w` = intensity.
    pub point_color_intensity: [[f32; 4]; MAX_DYNAMIC_POINT_LIGHTS],
    pub point_inverse_square: [u32; MAX_DYNAMIC_POINT_LIGHTS],
    /// Up to 16 volumetric smoke spheres (analytic fallback): `xyz` = world center, `w` = radius.
    pub smoke_pos_radius: [[f32; 4]; MAX_SMOKE_SHADOW_CASTERS],
    /// Packed opacities for up to 16 smoke spheres: `[op0..3]`, `[op4..7]`, `[op8..11]`, `[op12..15]`.
    pub smoke_opacities: [[f32; 4]; 4],
    /// Voxel-projected smoke shadow U basis in Source Z-up space (`w` = active voxel caster count).
    pub smoke_shadow_u: [f32; 4],
    /// Voxel-projected smoke shadow V basis in Source Z-up space.
    pub smoke_shadow_v: [f32; 4],
    /// Voxel-projected smoke shadow unit sun direction in Source Z-up space.
    pub smoke_shadow_sun: [f32; 4],
    /// Up to 16 voxel-projected smoke shadow tile rects `[u_min, v_min, inv_u_span, inv_v_span]`.
    pub smoke_shadow_rects: [[f32; 4]; MAX_SMOKE_SHADOW_CASTERS],
    /// Up to 16 voxel-projected smoke shadow depth intervals `[depth_start, inv_depth_span, weight, layer]`.
    pub smoke_shadow_depths: [[f32; 4]; MAX_SMOKE_SHADOW_CASTERS],
    /// Full-sphere 6-face planar omni casters (2 x 6 face matrices / tiles, positions, slots).
    pub omni: OmniShadowUniforms,
}

impl Default for ShadowSystemUniforms {
    fn default() -> Self {
        Self {
            sun_cascade_matrices: [Mat4::IDENTITY.to_cols_array_2d(); MAX_SUN_CASCADES],
            sun_cascade_params: SUN_CASCADE_SIZES.map(|size| {
                [
                    1.0,
                    1e-3,
                    size as f32 / SUN_CASCADE_0_SIZE as f32,
                    size as f32,
                ]
            }),
            sun_dir_bias: [0.0, 1.0, 0.0, CSM_RECEIVER_BIAS],
            sun_right_mode: [1.0, 0.0, 0.0, 0.0],
            sun_up_local_count: [0.0, 0.0, 1.0, 0.0],
            sun_view_depth: [0.0, 0.0, -1.0, 0.0],
            sun_crossfade_counts: [0.0; 4],
            sun_cascade_splits: [0.0; 4],
            local_matrices: [Mat4::IDENTITY.to_cols_array_2d(); MAX_LOCAL_SHADOW_SLOTS],
            local_tiles: LOCAL_ATLAS_TILES,
            local_slots: [-1; MAX_LOCAL_SHADOW_SLOTS],
            local_atlas_params: [
                1.0 / LOCAL_SHADOW_ATLAS_SIZE as f32,
                LOCAL_SHADOW_ATLAS_SIZE as f32,
                0.0,
                0.0,
            ],
            point_pos_radius: [[0.0; 4]; MAX_DYNAMIC_POINT_LIGHTS],
            point_color_intensity: [[0.0; 4]; MAX_DYNAMIC_POINT_LIGHTS],
            point_inverse_square: [0; MAX_DYNAMIC_POINT_LIGHTS],
            smoke_pos_radius: [[0.0; 4]; MAX_SMOKE_SHADOW_CASTERS],
            smoke_opacities: [[0.0; 4]; 4],
            smoke_shadow_u: [1.0, 0.0, 0.0, 0.0],
            smoke_shadow_v: [0.0, 1.0, 0.0, 0.0],
            smoke_shadow_sun: [0.0, 0.0, 1.0, 0.0],
            smoke_shadow_rects: [[0.0; 4]; MAX_SMOKE_SHADOW_CASTERS],
            smoke_shadow_depths: [[0.0; 4]; MAX_SMOKE_SHADOW_CASTERS],
            omni: OmniShadowUniforms::default(),
        }
    }
}

/// Depth-pass frame uniform block matching `ShadowPassUniforms` in `shadow.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct ShadowPassUniforms {
    pub light_view_proj: [[f32; 4]; 4],
    pub clip_plane: [f32; 4],
    pub light_dir_flags: [f32; 4],
}

#[derive(Debug, Clone, Copy)]
pub(super) struct SmokeShadowTileSlot {
    pub(super) id: u64,
    pub(super) revision: u64,
    pub(super) carved: bool,
    pub(super) projection: SmokeVoxelShadowProjection,
}

#[derive(Debug, Clone)]
pub(super) struct CascadeState {
    pub(super) size: u32,
    pub(super) static_valid: bool,
    pub(super) dynamic_cleared: bool,
    pub(super) needs_static_redraw: bool,
    pub(super) cached_receiver_min: Vec3,
    pub(super) cached_receiver_max: Vec3,
    pub(super) cached_sun_dir: Vec3,
    pub(super) cached_clip_plane: [f32; 4],
    pub(super) cached_map_generation: u64,
    pub(super) light_view_proj: Mat4,
    pub(super) shadow_matrix: Mat4,
    pub(super) texel_world: f32,
    pub(super) depth_range: f32,
}

impl CascadeState {
    pub(super) fn new(size: u32) -> Self {
        Self {
            size,
            static_valid: false,
            dynamic_cleared: false,
            needs_static_redraw: true,
            cached_receiver_min: Vec3::splat(f32::INFINITY),
            cached_receiver_max: Vec3::splat(f32::NEG_INFINITY),
            cached_sun_dir: Vec3::ZERO,
            cached_clip_plane: [0.0; 4],
            cached_map_generation: u64::MAX,
            light_view_proj: Mat4::IDENTITY,
            shadow_matrix: Mat4::IDENTITY,
            texel_world: 1.0,
            depth_range: 1000.0,
        }
    }

    pub(super) fn invalidate(&mut self) {
        self.static_valid = false;
        self.dynamic_cleared = false;
        self.needs_static_redraw = true;
    }
}

#[derive(Debug, Clone, Copy)]
pub(super) struct LocalShadowSlotState {
    pub(super) light_index: i32,
    pub(super) light_view_proj: Mat4,
    pub(super) shadow_matrix: Mat4,
    pub(super) light_dir: Vec3,
}

impl Default for LocalShadowSlotState {
    fn default() -> Self {
        Self {
            light_index: -1,
            light_view_proj: Mat4::IDENTITY,
            shadow_matrix: Mat4::IDENTITY,
            light_dir: Vec3::NEG_Y,
        }
    }
}
