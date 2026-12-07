//! Full native Source 2 map lighting, extended materials, 3D skybox effects, ambient ropes,
//! and VXVS PVS + frustum visibility culling for `wgpu` (Vulkan / DX12).
//!
//! Designed for zero-conflict Wave 3 integration into [`crate::engine::NativeSceneEngine`]:
//! - [`MapFullPipelines`]: precompiled `map_full.wgsl` + `sky.wgsl` (effects & ropes) pipelines.
//! - [`GpuMapLighting`]: uploads `NativeLocalIbl` (octahedral `Rgb9e5Ufloat` mip atlas, 3D
//!   `Rg32Uint` lookup grid, OBB + SH probe storage buffer), `Rg16Float` `environment_brdf` LUT,
//!   `baked_local_lights` (Barn/Omni/Rect/Spot + 2D array cookies + illumination clip boxes),
//!   gradient + cubemap fog (`NativeAtmosphere`), and `NativeWetWeather`.
//! - [`GpuMapMaterialExtended`]: uploads all Source 2 material features (3-layer height/mask
//!   blend, `ColorMatrix`, water, glass, parallax, detail, self-illum, wetness, foliage wind &
//!   transmission, two-texture, scroll/animation, mip `alpha_cutoffs`).
//! - [`GpuSkyEffects`] & [`GpuAmbientRopes`]: 3D skybox cloud/beam layers & catenary cables.
//! - [`MapVisibilityCuller`]: exact VXVS octree PVS bitset + frustum + clip-plane + distance-fade
//!   culling producing merged index draw ranges per batch.

use std::{collections::HashMap, ops::Range};

use bytemuck::{Pod, Zeroable};
use glam::{EulerRot, Mat4, Quat, Vec3, Vec4};
use serde::Deserialize;
use vibe_cs_source_assets::{
    NativeAlphaMode, NativeAmbient, NativeAtmosphere, NativeBackdrop, NativeBatch, NativeBlend,
    NativeBrdfLut, NativeDetailMode, NativeFoliageVolume, NativeFoliageWind, NativeLighting,
    NativeLocalIbl, NativeLocalLight, NativeLocalLightKind, NativeMapScene, NativeMaterial,
    NativeParticleEmitter, NativeParticleKind, NativeSky, NativeSkyEffectAddress,
    NativeSkyEffectBlend, NativeSkyEffects, NativeSoftness, NativeVisibility, NativeVisibilityRun,
    NativeWaterShader, NativeWetWeather, NativeWind,
};
use wgpu::util::DeviceExt;

use crate::{
    camera::{source_dir_to_world, source_to_world},
    gpu::GpuContext,
    map_gpu::{DrawBucket, upload_fallback_textures, upload_native_texture_2d},
    pipelines::{DEPTH_FORMAT, HDR_FORMAT, MapVertex},
};

pub const MAX_ACTIVE_LOCAL_LIGHTS: usize = 16;

// ── GPU Uniform & Storage Buffer Structs (matching `map_full.wgsl` & `sky.wgsl`) ──────────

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
            wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x3, offset: 0, shader_location: 0 },
            wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x3, offset: 12, shader_location: 1 },
            wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x2, offset: 24, shader_location: 2 },
            wgpu::VertexAttribute { format: wgpu::VertexFormat::Unorm8x4, offset: 32, shader_location: 3 },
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
    pub cable: [f32; 4],
    pub color: [f32; 4],
}

impl RopeVertex {
    pub const LAYOUT: wgpu::VertexBufferLayout<'static> = wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &[
            wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x3, offset: 0, shader_location: 0 },
            wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x3, offset: 12, shader_location: 1 },
            wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x4, offset: 24, shader_location: 2 },
            wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x4, offset: 40, shader_location: 3 },
            wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x4, offset: 56, shader_location: 4 },
        ],
    };
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct RopeUniforms {
    pub view_proj: [[f32; 4]; 4],
    pub view: [[f32; 4]; 4],
    pub proj: [[f32; 4]; 4],
    pub eye_time: [f32; 4],
    pub wind_dir_spd: [f32; 4],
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

// ── Precompiled Full Map / Sky Effects / Ambient Rope Pipelines ──────────────────────────

/// Precompiled `map_full.wgsl` + `sky.wgsl` pipelines for a specific MSAA sample count.
#[derive(Debug)]
pub struct MapFullSampledPipelines {
    pub opaque_front: wgpu::RenderPipeline,
    pub opaque_double: wgpu::RenderPipeline,
    pub cutout_front: wgpu::RenderPipeline,
    pub cutout_double: wgpu::RenderPipeline,
    pub cutout_a2c_front: wgpu::RenderPipeline,
    pub cutout_a2c_double: wgpu::RenderPipeline,
    pub blend: wgpu::RenderPipeline,
    pub additive: wgpu::RenderPipeline,
    pub multiply: wgpu::RenderPipeline,
    pub mod2x: wgpu::RenderPipeline,
    pub water: wgpu::RenderPipeline,
    pub glass: wgpu::RenderPipeline,
    pub sky_effect_translucent: wgpu::RenderPipeline,
    pub sky_effect_additive: wgpu::RenderPipeline,
    pub sky_effect_translucent_no_depth: wgpu::RenderPipeline,
    pub sky_effect_additive_no_depth: wgpu::RenderPipeline,
    pub ambient_ropes: wgpu::RenderPipeline,
    pub ambient_particles: wgpu::RenderPipeline,
}

/// Complete bind-group layouts and MSAA-keyed render pipelines for full Source 2 map rendering.
pub struct MapFullPipelines {
    pub frame_bgl: wgpu::BindGroupLayout,
    pub material_bgl: wgpu::BindGroupLayout,
    pub lighting_bgl: wgpu::BindGroupLayout,
    pub sky_effect_bgl: wgpu::BindGroupLayout,
    pub rope_bgl: wgpu::BindGroupLayout,
    pub ambient_particle_bgl: wgpu::BindGroupLayout,

    map_full_shader: wgpu::ShaderModule,
    sky_shader: wgpu::ShaderModule,
    map_full_pl: wgpu::PipelineLayout,
    sky_effect_pl: wgpu::PipelineLayout,
    rope_pl: wgpu::PipelineLayout,
    ambient_particle_pl: wgpu::PipelineLayout,

    variants: HashMap<u32, MapFullSampledPipelines>,
}

impl std::fmt::Debug for MapFullPipelines {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MapFullPipelines")
            .field("compiled_sample_counts", &self.variants.keys().collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

impl MapFullPipelines {
    pub fn new(gpu: &GpuContext, shadow_bgl: &wgpu::BindGroupLayout) -> Self {
        let device = &gpu.device;

        let map_full_src = format!(
            "{}\n{}",
            include_str!("shaders/map_full.wgsl"),
            crate::shadows_gpu::SHADOW_SAMPLE_WGSL
        );
        let map_full_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("map-full-uber-shader"),
            source: wgpu::ShaderSource::Wgsl(map_full_src.into()),
        });
        let sky_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("sky-effects-ropes-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/sky.wgsl").into()),
        });

        let ubo = |binding: u32, vis: wgpu::ShaderStages| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: vis,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let storage_ro = |binding: u32| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only: true },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let tex2d = |binding: u32, vis: wgpu::ShaderStages, filterable: bool| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: vis,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let tex_cube = |binding: u32| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::Cube,
                multisampled: false,
            },
            count: None,
        };
        let sampler_entry = |binding: u32, vis: wgpu::ShaderStages| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: vis,
            ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
            count: None,
        };

        // Group 0: Frame + Lightmaps + Sky + Opaque Scene Copy
        let frame_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("map-full-frame-bgl"),
            entries: &[
                ubo(0, wgpu::ShaderStages::VERTEX_FRAGMENT),
                tex2d(1, wgpu::ShaderStages::FRAGMENT, true),
                tex2d(2, wgpu::ShaderStages::FRAGMENT, true),
                tex2d(3, wgpu::ShaderStages::FRAGMENT, true),
                tex_cube(4),
                tex2d(5, wgpu::ShaderStages::FRAGMENT, true),
                tex2d(6, wgpu::ShaderStages::FRAGMENT, true),
                sampler_entry(7, wgpu::ShaderStages::VERTEX_FRAGMENT),
                sampler_entry(8, wgpu::ShaderStages::FRAGMENT),
            ],
        });

        // Group 1: Extended Material (Uniforms + 13 2D textures + 1 3D foliage noise volume)
        let material_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("map-full-mat-bgl"),
            entries: &[
                ubo(0, wgpu::ShaderStages::VERTEX_FRAGMENT),
                tex2d(1, wgpu::ShaderStages::FRAGMENT, true),
                tex2d(2, wgpu::ShaderStages::FRAGMENT, true),
                tex2d(3, wgpu::ShaderStages::FRAGMENT, true),
                tex2d(4, wgpu::ShaderStages::FRAGMENT, true),
                tex2d(5, wgpu::ShaderStages::FRAGMENT, true),
                tex2d(6, wgpu::ShaderStages::FRAGMENT, true),
                tex2d(7, wgpu::ShaderStages::FRAGMENT, true),
                tex2d(8, wgpu::ShaderStages::FRAGMENT, true),
                tex2d(9, wgpu::ShaderStages::FRAGMENT, true),
                tex2d(10, wgpu::ShaderStages::FRAGMENT, true),
                tex2d(11, wgpu::ShaderStages::FRAGMENT, true),
                tex2d(12, wgpu::ShaderStages::FRAGMENT, true),
                tex2d(13, wgpu::ShaderStages::FRAGMENT, true),
                wgpu::BindGroupLayoutEntry {
                    binding: 14,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D3,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });

        // Group 2: Local IBL + Baked Local Lights + Fog + Wet Weather
        let lighting_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("map-full-lighting-bgl"),
            entries: &[
                ubo(0, wgpu::ShaderStages::FRAGMENT),
                tex2d(1, wgpu::ShaderStages::FRAGMENT, true), // ibl_atlas (Rgb9e5Ufloat)
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Uint,
                        view_dimension: wgpu::TextureViewDimension::D3,
                        multisampled: false,
                    },
                    count: None,
                }, // ibl_grid (Rg32Uint 3D)
                storage_ro(3), // ibl_probe_indices
                storage_ro(4), // ibl_probes
                tex2d(5, wgpu::ShaderStages::FRAGMENT, true), // brdf_lut (Rg16Float)
                storage_ro(6), // local_lights
                wgpu::BindGroupLayoutEntry {
                    binding: 7,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2Array,
                        multisampled: false,
                    },
                    count: None,
                }, // light_cookies (2D array)
                tex_cube(8), // fog_cube
            ],
        });

        let map_full_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("map-full-pl"),
            bind_group_layouts: &[
                Some(&frame_bgl),
                Some(&material_bgl),
                Some(&lighting_bgl),
                Some(shadow_bgl),
            ],
            immediate_size: 0,
        });

        // Sky Effects BGL (at @group(1) in sky.wgsl; @group(0) is unused by vs_sky_effect/fs_sky_effect)
        let sky_effect_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("sky-effect-bgl"),
            entries: &[
                ubo(0, wgpu::ShaderStages::VERTEX_FRAGMENT),
                tex2d(1, wgpu::ShaderStages::FRAGMENT, true),
                tex2d(2, wgpu::ShaderStages::FRAGMENT, true),
                tex2d(3, wgpu::ShaderStages::FRAGMENT, true),
                tex2d(4, wgpu::ShaderStages::FRAGMENT, true),
                tex2d(5, wgpu::ShaderStages::FRAGMENT, true),
                tex2d(6, wgpu::ShaderStages::FRAGMENT, false),
                sampler_entry(7, wgpu::ShaderStages::FRAGMENT),
            ],
        });
        let sky_effect_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("sky-effect-pl"),
            bind_group_layouts: &[None, Some(&sky_effect_bgl)],
            immediate_size: 0,
        });

        // Ambient Ropes BGL (at @group(2) in sky.wgsl)
        let rope_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ambient-rope-bgl"),
            entries: &[ubo(0, wgpu::ShaderStages::VERTEX_FRAGMENT)],
        });
        let rope_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ambient-rope-pl"),
            bind_group_layouts: &[None, None, Some(&rope_bgl)],
            immediate_size: 0,
        });

        // Ambient Map Particle Emitters BGL (at @group(3) in sky.wgsl)
        let ambient_particle_bgl =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("ambient-particle-bgl"),
                entries: &[
                    ubo(0, wgpu::ShaderStages::VERTEX_FRAGMENT),
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::VERTEX,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Storage { read_only: true },
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 2,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            view_dimension: wgpu::TextureViewDimension::D2Array,
                            multisampled: false,
                        },
                        count: None,
                    },
                    sampler_entry(3, wgpu::ShaderStages::FRAGMENT),
                ],
            });
        let ambient_particle_pl =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("ambient-particle-pl"),
                bind_group_layouts: &[None, None, None, Some(&ambient_particle_bgl)],
                immediate_size: 0,
            });

        let mut pipelines = Self {
            frame_bgl,
            material_bgl,
            lighting_bgl,
            sky_effect_bgl,
            rope_bgl,
            ambient_particle_bgl,
            map_full_shader,
            sky_shader,
            map_full_pl,
            sky_effect_pl,
            rope_pl,
            ambient_particle_pl,
            variants: HashMap::new(),
        };
        pipelines.ensure_variant(gpu, gpu.sample_count);
        pipelines
    }

    pub fn ensure_variant(&mut self, gpu: &GpuContext, samples: u32) {
        let resolved = gpu.resolve_sample_count(samples);
        if self.variants.contains_key(&resolved) {
            return;
        }
        let variant = self.compile_variant(gpu, resolved);
        self.variants.insert(resolved, variant);
        gpu.persist_pipeline_cache();
    }

    pub fn variant(&self, samples: u32) -> &MapFullSampledPipelines {
        self.variants
            .get(&samples)
            .or_else(|| self.variants.values().next())
            .expect("at least one MapFullPipelines variant compiled")
    }

    fn compile_variant(&self, gpu: &GpuContext, samples: u32) -> MapFullSampledPipelines {
        let device = &gpu.device;
        let cache = gpu.pipeline_cache.as_ref();

        let make_map = |label: &str,
                        cull_mode: Option<wgpu::Face>,
                        depth_write: bool,
                        blend: Option<wgpu::BlendState>,
                        a2c: bool| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&self.map_full_pl),
                vertex: wgpu::VertexState {
                    module: &self.map_full_shader,
                    entry_point: Some("vs_main"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[Some(MapVertex::LAYOUT)],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &self.map_full_shader,
                    entry_point: Some("fs_main"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: HDR_FORMAT,
                        blend,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    front_face: wgpu::FrontFace::Ccw,
                    cull_mode,
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: Some(depth_write),
                    depth_compare: Some(wgpu::CompareFunction::LessEqual),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState {
                    count: samples,
                    mask: !0,
                    alpha_to_coverage_enabled: a2c && samples > 1,
                },
                multiview_mask: None,
                cache,
            })
        };

        let additive_blend = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::SrcAlpha,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent::OVER,
        };
        let multiply_blend = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::Dst,
                dst_factor: wgpu::BlendFactor::Zero,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent::OVER,
        };
        let mod2x_blend = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::Dst,
                dst_factor: wgpu::BlendFactor::Src,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent::OVER,
        };

        let make_sky_fx = |label: &str, blend: wgpu::BlendState, depth_test: bool| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&self.sky_effect_pl),
                vertex: wgpu::VertexState {
                    module: &self.sky_shader,
                    entry_point: Some("vs_sky_effect"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[Some(SkyEffectVertex::LAYOUT)],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &self.sky_shader,
                    entry_point: Some("fs_sky_effect"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: HDR_FORMAT,
                        blend: Some(blend),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    front_face: wgpu::FrontFace::Ccw,
                    cull_mode: None,
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: Some(false),
                    depth_compare: Some(if depth_test {
                        wgpu::CompareFunction::LessEqual
                    } else {
                        wgpu::CompareFunction::Always
                    }),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState {
                    count: samples,
                    mask: !0,
                    alpha_to_coverage_enabled: false,
                },
                multiview_mask: None,
                cache,
            })
        };

        let ambient_ropes = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ambient-ropes-pipe"),
            layout: Some(&self.rope_pl),
            vertex: wgpu::VertexState {
                module: &self.sky_shader,
                entry_point: Some("vs_rope"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[Some(RopeVertex::LAYOUT)],
            },
            fragment: Some(wgpu::FragmentState {
                module: &self.sky_shader,
                entry_point: Some("fs_rope"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: HDR_FORMAT,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState {
                count: samples,
                mask: !0,
                alpha_to_coverage_enabled: false,
            },
            multiview_mask: None,
            cache,
        });

        let ambient_particles = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ambient-particles-pipe"),
            layout: Some(&self.ambient_particle_pl),
            vertex: wgpu::VertexState {
                module: &self.sky_shader,
                entry_point: Some("vs_ambient_particle"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &self.sky_shader,
                entry_point: Some("fs_ambient_particle"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: HDR_FORMAT,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState {
                count: samples,
                mask: !0,
                alpha_to_coverage_enabled: false,
            },
            multiview_mask: None,
            cache,
        });

        MapFullSampledPipelines {
            opaque_front: make_map("map-full-opaque-front", Some(wgpu::Face::Back), true, None, false),
            opaque_double: make_map("map-full-opaque-double", None, true, None, false),
            cutout_front: make_map("map-full-cutout-front", Some(wgpu::Face::Back), true, None, false),
            cutout_double: make_map("map-full-cutout-double", None, true, None, false),
            cutout_a2c_front: make_map("map-full-cutout-a2c-front", Some(wgpu::Face::Back), true, None, true),
            cutout_a2c_double: make_map("map-full-cutout-a2c-double", None, true, None, true),
            blend: make_map("map-full-blend", None, false, Some(wgpu::BlendState::ALPHA_BLENDING), false),
            additive: make_map("map-full-additive", None, false, Some(additive_blend), false),
            multiply: make_map("map-full-multiply", None, false, Some(multiply_blend), false),
            mod2x: make_map("map-full-mod2x", None, false, Some(mod2x_blend), false),
            water: make_map("map-full-water", None, false, Some(wgpu::BlendState::ALPHA_BLENDING), false),
            glass: make_map("map-full-glass", None, false, Some(wgpu::BlendState::ALPHA_BLENDING), false),
            sky_effect_translucent: make_sky_fx("sky-fx-trans", wgpu::BlendState::ALPHA_BLENDING, true),
            sky_effect_additive: make_sky_fx("sky-fx-add", additive_blend, true),
            sky_effect_translucent_no_depth: make_sky_fx("sky-fx-trans-nodepth", wgpu::BlendState::ALPHA_BLENDING, false),
            sky_effect_additive_no_depth: make_sky_fx("sky-fx-add-nodepth", additive_blend, false),
            ambient_ropes,
            ambient_particles,
        }
    }
}

// ── GpuMapLighting (Local IBL + Baked Local Lights + Fog + Wet Weather) ──────────────────

struct CachedLocalLight {
    packed: GpuLocalLight,
    center_world: Vec3,
    radius: f32,
    position_world: Vec3,
    range: f32,
    distance_fade: Option<[f32; 2]>,
    priority: i32,
}

/// GPU resources for Source 2 local IBL reflections, baked local lights, gradient/cubemap fog,
/// and wet weather, bound at `@group(2)` in `map_full.wgsl`.
pub struct GpuMapLighting {
    pub uniforms: LightingUniforms,
    pub uniform_buf: wgpu::Buffer,
    pub sky_uniform_buf: wgpu::Buffer,
    pub local_lights_buf: wgpu::Buffer,
    pub lighting_bg: wgpu::BindGroup,
    pub sky_lighting_bg: wgpu::BindGroup,
    pub has_local_ibl: bool,
    pub has_brdf_lut: bool,
    pub probe_count: usize,
    pub total_local_lights: usize,
    pub active_local_light_count: usize,
    all_lights: Vec<CachedLocalLight>,
    active_scratch: [GpuLocalLight; MAX_ACTIVE_LOCAL_LIGHTS],
}

impl std::fmt::Debug for GpuMapLighting {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GpuMapLighting")
            .field("has_local_ibl", &self.has_local_ibl)
            .field("has_brdf_lut", &self.has_brdf_lut)
            .field("probe_count", &self.probe_count)
            .field("total_local_lights", &self.total_local_lights)
            .field("active_local_light_count", &self.active_local_light_count)
            .finish_non_exhaustive()
    }
}

impl GpuMapLighting {
    /// Uploads all lighting, local IBL, BRDF LUT, local lights + cookies, fog, and wet weather
    /// resources from [`NativeMapScene`] directly to the GPU.
    pub fn upload(gpu: &GpuContext, pipelines: &MapFullPipelines, scene: &NativeMapScene) -> Self {
        Self::upload_parts(
            gpu,
            pipelines,
            &scene.lighting,
            scene.backdrop.as_ref(),
            scene.sky.as_ref(),
        )
    }

    pub fn upload_parts(
        gpu: &GpuContext,
        pipelines: &MapFullPipelines,
        lighting: &NativeLighting,
        backdrop: Option<&NativeBackdrop>,
        sky: Option<&NativeSky>,
    ) -> Self {
        let device = &gpu.device;
        let queue = &gpu.queue;
        let fallbacks = upload_fallback_textures(device, queue);

        // 1. Local IBL (octahedral Rgb9e5Ufloat mip atlas + 3D Rg32Uint lookup grid + OBB probes)
        let (ibl_atlas_view, ibl_grid_view, probe_indices_buf, probes_buf, ibl_meta) =
            upload_local_ibl(device, queue, lighting.local_ibl.as_ref());

        // 2. Environment BRDF LUT (RG16F)
        let brdf_src = lighting
            .environment_brdf
            .as_ref()
            .or_else(|| lighting.local_ibl.as_ref().and_then(|ibl| ibl.environment_brdf.as_ref()));
        let (brdf_view, has_brdf_lut) = upload_brdf_lut(device, queue, brdf_src);

        // 3. Baked Local Lights + 2D Array Cookie Texture
        let (all_lights, cookies_view) = upload_local_lights_and_cookies(device, queue, &lighting.baked_local_lights);
        let mut active_scratch = [GpuLocalLight::zeroed(); MAX_ACTIVE_LOCAL_LIGHTS];
        let initial_count = all_lights.len().min(MAX_ACTIVE_LOCAL_LIGHTS);
        for (slot, (idx, src)) in active_scratch
            .iter_mut()
            .zip(all_lights.iter().enumerate().take(initial_count))
        {
            let mut packed = src.packed;
            packed.weight_pad[2] = idx as f32;
            *slot = packed;
        }
        let local_lights_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("map-local-lights-ssbo"),
            contents: bytemuck::cast_slice(&active_scratch),
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        });

        // 4. World & Sky Fog Cubemaps + Uniforms
        let world_fog_cube = lighting
            .fog
            .fog_backdrop
            .as_ref()
            .or(backdrop)
            .and_then(|bd| upload_bc6h_cube(device, queue, bd, gpu.has_bc_compression));
        let has_world_fog_cube = world_fog_cube.is_some();
        let world_fog_cube_view = world_fog_cube.unwrap_or_else(|| fallbacks.cube_view.clone());

        let uniforms = build_lighting_uniforms(
            &ibl_meta,
            has_brdf_lut,
            initial_count,
            &lighting.fog,
            lighting.fog.fog_backdrop.as_ref().or(backdrop),
            has_world_fog_cube,
            1.0,
            0.0,
            lighting.wet_weather.as_ref(),
        );
        let uniform_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("map-lighting-uniforms"),
            contents: bytemuck::bytes_of(&uniforms),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        let (sky_fog_cube_view, sky_uniforms) = if let Some(sky) = sky {
            let sky_bd = sky
                .fog_backdrop
                .as_ref()
                .or(sky.fog.fog_backdrop.as_ref())
                .or(backdrop);
            let sky_cube = sky_bd.and_then(|bd| upload_bc6h_cube(device, queue, bd, gpu.has_bc_compression));
            let has_sky_cube = sky_cube.is_some();
            let view = sky_cube.unwrap_or_else(|| world_fog_cube_view.clone());
            let scale = sky.camera.scale.max(1e-4);
            let sky_u = build_lighting_uniforms(
                &ibl_meta,
                has_brdf_lut,
                0,
                &sky.fog,
                sky_bd,
                has_sky_cube,
                scale,
                sky.reference[2],
                lighting.wet_weather.as_ref(),
            );
            (view, sky_u)
        } else {
            (world_fog_cube_view.clone(), uniforms)
        };
        let sky_uniform_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("sky-lighting-uniforms"),
            contents: bytemuck::bytes_of(&sky_uniforms),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        let make_bg = |label: &str, u_buf: &wgpu::Buffer, fog_view: &wgpu::TextureView| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(label),
                layout: &pipelines.lighting_bgl,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: u_buf.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&ibl_atlas_view) },
                    wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&ibl_grid_view) },
                    wgpu::BindGroupEntry { binding: 3, resource: probe_indices_buf.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 4, resource: probes_buf.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::TextureView(&brdf_view) },
                    wgpu::BindGroupEntry { binding: 6, resource: local_lights_buf.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 7, resource: wgpu::BindingResource::TextureView(&cookies_view) },
                    wgpu::BindGroupEntry { binding: 8, resource: wgpu::BindingResource::TextureView(fog_view) },
                ],
            })
        };

        let lighting_bg = make_bg("map-lighting-bg", &uniform_buf, &world_fog_cube_view);
        let sky_lighting_bg = make_bg("sky-lighting-bg", &sky_uniform_buf, &sky_fog_cube_view);

        let total_local_lights = all_lights.len();
        Self {
            uniforms,
            uniform_buf,
            sky_uniform_buf,
            local_lights_buf,
            lighting_bg,
            sky_lighting_bg,
            has_local_ibl: ibl_meta.has_ibl,
            has_brdf_lut,
            probe_count: ibl_meta.probe_count,
            total_local_lights,
            active_local_light_count: initial_count,
            all_lights,
            active_scratch,
        }
    }

    /// Selects and uploads the top [`MAX_ACTIVE_LOCAL_LIGHTS`] baked local lights ranked by
    /// authored priority, frustum visibility margin, distance fade, and camera proximity.
    pub fn update_local_lights(
        &mut self,
        queue: &wgpu::Queue,
        camera_world: Vec3,
        view_proj: Mat4,
    ) -> usize {
        const FRUSTUM_MARGIN: f32 = 64.0;
        const PRIORITY_DIST: f32 = 512.0;
        const BUDGET_FEATHER: f32 = 0.15;
        if self.all_lights.is_empty() {
            return 0;
        }
        let planes = extract_frustum_planes(view_proj);

        let mut ranked: Vec<(usize, i32, f32, f32)> = Vec::with_capacity(self.all_lights.len());
        for (idx, lt) in self.all_lights.iter().enumerate() {
            let mut clearance = f32::INFINITY;
            for p in &planes {
                let d = p.x * lt.center_world.x + p.y * lt.center_world.y + p.z * lt.center_world.z + p.w + lt.radius;
                clearance = clearance.min(d);
            }
            let mut vis = if clearance >= 0.0 {
                1.0
            } else {
                smooth_unit(1.0 + clearance / FRUSTUM_MARGIN)
            };
            if vis <= 0.0 {
                continue;
            }
            if let Some([start, end]) = lt.distance_fade {
                let dx = ((camera_world.x - lt.position_world.x).abs() - lt.range).max(0.0);
                let dy = ((camera_world.y - lt.position_world.y).abs() - lt.range).max(0.0);
                let dz = ((camera_world.z - lt.position_world.z).abs() - lt.range).max(0.0);
                let d2 = dx * dx + dy * dy + dz * dz;
                let s2 = start * start;
                let e2 = end * end;
                if d2 >= e2 {
                    continue;
                }
                if d2 > s2 {
                    vis *= (e2 - d2) / (e2 - s2).max(1e-5);
                }
            }
            let dist = lt.center_world.distance(camera_world);
            let score = vis / (1.0 + dist / PRIORITY_DIST);
            ranked.push((idx, lt.priority, score, vis));
        }

        ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| b.2.total_cmp(&a.2)));
        let count = ranked.len().min(MAX_ACTIVE_LOCAL_LIGHTS);
        let excluded = ranked.get(count).copied();

        for (slot, &(idx, prio, score, vis)) in ranked.iter().take(count).enumerate() {
            let mut packed = self.all_lights[idx].packed;
            let cutoff = excluded.filter(|e| e.1 == prio).map_or(0.0, |e| e.2);
            let weight = if cutoff <= 0.0 {
                vis
            } else {
                vis * smooth_unit((score / cutoff - 1.0) / BUDGET_FEATHER)
            };
            packed.weight_pad[0] = weight;
            packed.weight_pad[2] = idx as f32;
            self.active_scratch[slot] = packed;
        }

        if count > 0 {
            queue.write_buffer(
                &self.local_lights_buf,
                0,
                bytemuck::cast_slice(&self.active_scratch[..count]),
            );
        }
        if self.active_local_light_count != count {
            self.active_local_light_count = count;
            self.uniforms.ibl_flags[3] = count as f32;
            queue.write_buffer(&self.uniform_buf, 0, bytemuck::bytes_of(&self.uniforms));
        }
        count
    }
}

struct IblMeta {
    has_ibl: bool,
    origin: [f32; 3],
    cell_size: f32,
    dims: [u32; 3],
    columns: u32,
    max_mip: f32,
    probe_count: usize,
}

fn upload_local_ibl(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    ibl: Option<&NativeLocalIbl>,
) -> (
    wgpu::TextureView,
    wgpu::TextureView,
    wgpu::Buffer,
    wgpu::Buffer,
    IblMeta,
) {
    let dummy_probe = [GpuReflectionProbe::zeroed()];
    let dummy_idx = [0u32];

    let Some(ibl) = ibl.filter(|i| !i.mips.is_empty() && !i.probes.is_empty()) else {
        let atlas = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ibl-fallback-atlas"),
            size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgb9e5Ufloat,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let zero_u32 = 0u32;
        queue.write_texture(
            atlas.as_image_copy(),
            bytemuck::bytes_of(&zero_u32),
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(4), rows_per_image: Some(1) },
            wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
        );
        let grid = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ibl-fallback-grid"),
            size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D3,
            format: wgpu::TextureFormat::Rg32Uint,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let zero_cell = [0u32; 2];
        queue.write_texture(
            grid.as_image_copy(),
            bytemuck::cast_slice(&zero_cell),
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(8), rows_per_image: Some(1) },
            wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
        );
        let idx_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("ibl-fallback-indices"),
            contents: bytemuck::cast_slice(&dummy_idx),
            usage: wgpu::BufferUsages::STORAGE,
        });
        let probe_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("ibl-fallback-probes"),
            contents: bytemuck::cast_slice(&dummy_probe),
            usage: wgpu::BufferUsages::STORAGE,
        });
        return (
            atlas.create_view(&wgpu::TextureViewDescriptor::default()),
            grid.create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(wgpu::TextureViewDimension::D3),
                ..Default::default()
            }),
            idx_buf,
            probe_buf,
            IblMeta {
                has_ibl: false,
                origin: [0.0; 3],
                cell_size: 1.0,
                dims: [1, 1, 1],
                columns: 1,
                max_mip: 0.0,
                probe_count: 0,
            },
        );
    };

    // Upload octahedral Rgb9e5Ufloat mip atlas
    let top = &ibl.mips[0];
    let valid_mips: Vec<_> = ibl
        .mips
        .iter()
        .enumerate()
        .take_while(|(lvl, mip)| {
            mip.width == (top.width >> lvl).max(1)
                && mip.height == (top.height >> lvl).max(1)
                && mip.data.len() >= (mip.width * mip.height * 4) as usize
        })
        .collect();
    let mip_count = valid_mips.len().max(1) as u32;
    let atlas = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("map-ibl-octahedral-atlas"),
        size: wgpu::Extent3d {
            width: top.width.max(1),
            height: top.height.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: mip_count,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgb9e5Ufloat,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    for (lvl, mip) in &valid_mips {
        let bpr = mip.width * 4;
        let expected = (bpr * mip.height) as usize;
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &atlas,
                mip_level: *lvl as u32,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &mip.data[..expected],
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(bpr),
                rows_per_image: Some(mip.height),
            },
            wgpu::Extent3d {
                width: mip.width,
                height: mip.height,
                depth_or_array_layers: 1,
            },
        );
    }

    // Upload 3D Rg32Uint lookup grid texture
    let [dx, dy, dz] = ibl.lookup_grid.dimensions;
    let (gx, gy, gz) = (dx.max(1), dy.max(1), dz.max(1));
    let total_cells = (gx * gy * gz) as usize;
    let mut cell_data = vec![[0u32; 2]; total_cells];
    let copy_len = cell_data.len().min(ibl.lookup_grid.cells.len());
    cell_data[..copy_len].copy_from_slice(&ibl.lookup_grid.cells[..copy_len]);
    let grid = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("map-ibl-lookup-grid-3d"),
        size: wgpu::Extent3d {
            width: gx,
            height: gy,
            depth_or_array_layers: gz,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D3,
        format: wgpu::TextureFormat::Rg32Uint,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    queue.write_texture(
        grid.as_image_copy(),
        bytemuck::cast_slice(&cell_data),
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(gx * 8),
            rows_per_image: Some(gy),
        },
        wgpu::Extent3d {
            width: gx,
            height: gy,
            depth_or_array_layers: gz,
        },
    );

    // Upload flat probe index list (u16 -> u32 for WGSL storage alignment)
    let probe_indices: Vec<u32> = if ibl.lookup_grid.probe_indices.is_empty() {
        vec![0u32]
    } else {
        ibl.lookup_grid.probe_indices.iter().map(|&i| u32::from(i)).collect()
    };
    let probe_indices_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("map-ibl-probe-indices"),
        contents: bytemuck::cast_slice(&probe_indices),
        usage: wgpu::BufferUsages::STORAGE,
    });

    // Pack OBB probes + SH normalization into storage buffer
    let gpu_probes: Vec<GpuReflectionProbe> = ibl
        .probes
        .iter()
        .map(|pr| {
            let inv_fade = [
                if pr.edge_fade[0] > 1e-4 { 1.0 / pr.edge_fade[0] } else { 1e6 },
                if pr.edge_fade[1] > 1e-4 { 1.0 / pr.edge_fade[1] } else { 1e6 },
                if pr.edge_fade[2] > 1e-4 { 1.0 / pr.edge_fade[2] } else { 1e6 },
            ];
            let is_identity = (pr.rows[0][0] - 1.0).abs() < 1e-4
                && pr.rows[0][1].abs() < 1e-4
                && pr.rows[0][2].abs() < 1e-4
                && pr.rows[1][0].abs() < 1e-4
                && (pr.rows[1][1] - 1.0).abs() < 1e-4
                && pr.rows[1][2].abs() < 1e-4
                && pr.rows[2][0].abs() < 1e-4
                && pr.rows[2][1].abs() < 1e-4
                && (pr.rows[2][2] - 1.0).abs() < 1e-4;

            let (row0, row1, row2, mins, maxs, proj_mins, proj_maxs, slice_enc) = if is_identity {
                let mins = [
                    pr.origin[0] + pr.mins[0],
                    pr.origin[1] + pr.mins[1],
                    pr.origin[2] + pr.mins[2],
                ];
                let maxs = [
                    pr.origin[0] + pr.maxs[0],
                    pr.origin[1] + pr.maxs[1],
                    pr.origin[2] + pr.maxs[2],
                ];
                let pmins = [
                    pr.origin[0] + pr.projection_mins[0],
                    pr.origin[1] + pr.projection_mins[1],
                    pr.origin[2] + pr.projection_mins[2],
                ];
                let pmaxs = [
                    pr.origin[0] + pr.projection_maxs[0],
                    pr.origin[1] + pr.projection_maxs[1],
                    pr.origin[2] + pr.projection_maxs[2],
                ];
                (
                    [pr.origin[0], pr.origin[1], pr.origin[2], 0.0],
                    [inv_fade[0], inv_fade[1], inv_fade[2], 0.0],
                    [0.0; 4],
                    mins,
                    maxs,
                    pmins,
                    pmaxs,
                    -(f32::from(pr.slice) + 1.0),
                )
            } else {
                // OBB inverse: local = rows * (world - origin) = rows * world - rows * origin
                let r0 = pr.rows[0];
                let r1 = pr.rows[1];
                let r2 = pr.rows[2];
                let t0 = -(r0[0] * pr.origin[0] + r0[1] * pr.origin[1] + r0[2] * pr.origin[2]);
                let t1 = -(r1[0] * pr.origin[0] + r1[1] * pr.origin[1] + r1[2] * pr.origin[2]);
                let t2 = -(r2[0] * pr.origin[0] + r2[1] * pr.origin[1] + r2[2] * pr.origin[2]);
                (
                    [r0[0], r0[1], r0[2], t0],
                    [r1[0], r1[1], r1[2], t1],
                    [r2[0], r2[1], r2[2], t2],
                    pr.mins,
                    pr.maxs,
                    pr.projection_mins,
                    pr.projection_maxs,
                    f32::from(pr.slice),
                )
            };

            GpuReflectionProbe {
                row0,
                row1,
                row2,
                mins_slice: [mins[0], mins[1], mins[2], slice_enc],
                maxs_fade0: [maxs[0], maxs[1], maxs[2], inv_fade[0]],
                proj_mins_fade1: [proj_mins[0], proj_mins[1], proj_mins[2], inv_fade[1]],
                proj_maxs_fade2: [proj_maxs[0], proj_maxs[1], proj_maxs[2], inv_fade[2]],
                normalization: pr.normalization.unwrap_or([0.0; 4]),
            }
        })
        .collect();

    let probes_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("map-ibl-probes-ssbo"),
        contents: bytemuck::cast_slice(&gpu_probes),
        usage: wgpu::BufferUsages::STORAGE,
    });

    (
        atlas.create_view(&wgpu::TextureViewDescriptor::default()),
        grid.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D3),
            ..Default::default()
        }),
        probe_indices_buf,
        probes_buf,
        IblMeta {
            has_ibl: true,
            origin: ibl.lookup_grid.origin,
            cell_size: ibl.lookup_grid.cell_size,
            dims: [gx, gy, gz],
            columns: ibl.columns.max(1),
            max_mip: (mip_count.saturating_sub(1)) as f32,
            probe_count: gpu_probes.len(),
        },
    )
}

fn upload_brdf_lut(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    lut: Option<&NativeBrdfLut>,
) -> (wgpu::TextureView, bool) {
    if let Some(lut) = lut {
        let expected = (lut.edge * lut.edge * 4) as usize;
        if lut.edge >= 2 && lut.data.len() >= expected {
            let tex = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("map-brdf-lut-rg16f"),
                size: wgpu::Extent3d {
                    width: lut.edge,
                    height: lut.edge,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rg16Float,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
            queue.write_texture(
                tex.as_image_copy(),
                &lut.data[..expected],
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(lut.edge * 4),
                    rows_per_image: Some(lut.edge),
                },
                wgpu::Extent3d {
                    width: lut.edge,
                    height: lut.edge,
                    depth_or_array_layers: 1,
                },
            );
            return (tex.create_view(&wgpu::TextureViewDescriptor::default()), true);
        }
    }

    // 1x1 RG16F fallback
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("map-brdf-fallback"),
        size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rg16Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let zero_rg16 = [0u8; 4];
    queue.write_texture(
        tex.as_image_copy(),
        &zero_rg16,
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(4), rows_per_image: Some(1) },
        wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
    );
    (tex.create_view(&wgpu::TextureViewDescriptor::default()), false)
}

fn upload_local_lights_and_cookies(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    lights: &[NativeLocalLight],
) -> (Vec<CachedLocalLight>, wgpu::TextureView) {
    const COOKIE_EDGE: u32 = 32;
    let mut cookie_layers: Vec<Vec<u8>> = Vec::new();
    let mut cached = Vec::with_capacity(lights.len());

    for lt in lights {
        let cookie_layer = if matches!(lt.kind, NativeLocalLightKind::Barn | NativeLocalLightKind::Rect)
            && let Some(cookie) = &lt.cookie_texture
            && cookie.width > 0
            && cookie.height > 0
            && cookie.rgba8.len() >= (cookie.width * cookie.height * 4) as usize
        {
            cookie_layers.push(resample_rgba8_to_square(&cookie.rgba8, cookie.width, cookie.height, COOKIE_EDGE));
            cookie_layers.len() as i32
        } else {
            0
        };

        let shape = lt.shape_size;
        let barn = lt.kind == NativeLocalLightKind::Barn;
        let near = if barn && shape.inverse_near > 0.0 {
            1.0 / shape.inverse_near
        } else {
            0.0
        };
        let range = lt.range.max(1e-3);
        let shear_x = shape.shear[0] / range;
        let shear_y = shape.shear[1] / range;
        let near_dist = near * (1.0 + shear_x * shear_x + shear_y * shear_y).sqrt();
        let color_scale = if lt.kind == NativeLocalLightKind::Spot || (barn && near == 0.0) {
            1.0
        } else {
            (100.0 + near_dist).powi(2)
        };

        let (angle_bias, angle_scale) = if !barn && shape.outer_angle < 180.0 {
            let outer = shape.outer_angle.to_radians().cos();
            let inner = shape
                .inner_angle
                .min((shape.outer_angle - 0.001).max(0.0))
                .to_radians()
                .cos();
            let min_delta = if lt.kind == NativeLocalLightKind::Spot {
                0.01
            } else {
                1e-7
            };
            let scale = 1.0 / (inner - outer).max(min_delta);
            (-outer * scale, scale)
        } else {
            (1.0, 0.0)
        };

        let depth_scale = range * shape.inverse_near;
        let near_skirt = if barn && shape.skirt_near > 0.0 {
            (1.0 + shape.skirt_near * depth_scale) / ((1.0 + depth_scale) * shape.skirt_near)
        } else {
            0.0
        };
        let far_skirt = if shape.skirt > 0.0 {
            (1.0 + if barn { (1.0 - shape.skirt) * depth_scale } else { 0.0 }) / shape.skirt
        } else {
            0.0
        };
        let gates = i32::from(lt.render_diffuse)
            | (i32::from(lt.render_specular) << 1)
            | (cookie_layer << 2);

        let pos_w = source_to_world(lt.position);
        let dir_w = source_dir_to_world(lt.direction);
        let right_w = source_dir_to_world(lt.right);
        let up_w = source_dir_to_world(lt.up);

        let kind_f = match lt.kind {
            NativeLocalLightKind::Barn => 0.0,
            NativeLocalLightKind::Omni => 1.0,
            NativeLocalLightKind::Rect => 2.0,
            NativeLocalLightKind::Spot => 3.0,
        };

        let (illum_p0, illum_p1, illum_p2, has_illum, center_world, radius) =
            if let Some(planes) = lt.illumination {
                let mut center = [0.0f32; 3];
                let mut r2 = 0.0f32;
                for [x, y, z, w] in planes {
                    let ext2 = 1.0 / (x * x + y * y + z * z).max(1e-10);
                    center[0] -= x * w * ext2;
                    center[1] -= y * w * ext2;
                    center[2] -= z * w * ext2;
                    r2 += ext2;
                }
                let p0 = [planes[0][0], planes[0][2], -planes[0][1], planes[0][3]];
                let p1 = [planes[1][0], planes[1][2], -planes[1][1], planes[1][3]];
                let p2 = [planes[2][0], planes[2][2], -planes[2][1], planes[2][3]];
                (p0, p1, p2, 1.0, source_to_world(center), r2.sqrt())
            } else {
                let scale = 1.0 + range * shape.inverse_near;
                let r = if barn {
                    let rx = shape.width * 0.5 * scale + shape.shear[0].abs();
                    let ry = shape.height * 0.5 * scale + shape.shear[1].abs();
                    (range * range + rx * rx + ry * ry).sqrt()
                } else {
                    range
                };
                ([0.0; 4], [0.0; 4], [0.0; 4], 0.0, pos_w, r)
            };

        let packed = GpuLocalLight {
            pos_range: [pos_w.x, pos_w.y, pos_w.z, range],
            color_shadow: [
                lt.color[0] * color_scale,
                lt.color[1] * color_scale,
                lt.color[2] * color_scale,
                lt.baked_shadow_index.map_or(-1.0, f32::from),
            ],
            dir_kind: [dir_w.x, dir_w.y, dir_w.z, kind_f],
            right_half_w: [right_w.x, right_w.y, right_w.z, shape.width * 0.5],
            up_half_h: [up_w.x, up_w.y, up_w.z, shape.height * 0.5],
            proj_seg: [near, shear_x, shear_y, shape.angle_segment_half_length],
            soft_skirts: [1.0 - shape.soft_x, 1.0 - shape.soft_y, far_skirt, near_skirt],
            cone_rough: [angle_bias, angle_scale, shape.roundness, lt.min_roughness],
            illum_p0,
            illum_p1,
            illum_p2,
            falloff_gates: [lt.falloff[0], lt.falloff[1], lt.falloff[2], gates as f32],
            weight_pad: [1.0, has_illum, 0.0, 0.0],
        };

        cached.push(CachedLocalLight {
            packed,
            center_world,
            radius,
            position_world: pos_w,
            range,
            distance_fade: lt.distance_fade,
            priority: lt.priority.unwrap_or(0),
        });
    }

    let layer_count = cookie_layers.len().max(1) as u32;
    let cookie_tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("map-local-light-cookies"),
        size: wgpu::Extent3d {
            width: COOKIE_EDGE,
            height: COOKIE_EDGE,
            depth_or_array_layers: layer_count,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: Some(wgpu::TextureViewDimension::D2Array),
    });

    if cookie_layers.is_empty() {
        let white = vec![255u8; (COOKIE_EDGE * COOKIE_EDGE * 4) as usize];
        queue.write_texture(
            cookie_tex.as_image_copy(),
            &white,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(COOKIE_EDGE * 4),
                rows_per_image: Some(COOKIE_EDGE),
            },
            wgpu::Extent3d {
                width: COOKIE_EDGE,
                height: COOKIE_EDGE,
                depth_or_array_layers: 1,
            },
        );
    } else {
        for (layer, bytes) in cookie_layers.iter().enumerate() {
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &cookie_tex,
                    mip_level: 0,
                    origin: wgpu::Origin3d { x: 0, y: 0, z: layer as u32 },
                    aspect: wgpu::TextureAspect::All,
                },
                bytes,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(COOKIE_EDGE * 4),
                    rows_per_image: Some(COOKIE_EDGE),
                },
                wgpu::Extent3d {
                    width: COOKIE_EDGE,
                    height: COOKIE_EDGE,
                    depth_or_array_layers: 1,
                },
            );
        }
    }

    let cookies_view = cookie_tex.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::D2Array),
        ..Default::default()
    });
    (cached, cookies_view)
}

fn resample_rgba8_to_square(src: &[u8], w: u32, h: u32, dst_edge: u32) -> Vec<u8> {
    if w == dst_edge && h == dst_edge {
        return src[..(dst_edge * dst_edge * 4) as usize].to_vec();
    }
    let mut out = vec![255u8; (dst_edge * dst_edge * 4) as usize];
    for y in 0..dst_edge {
        let sy = ((y as f32 + 0.5) * h as f32 / dst_edge as f32).floor().clamp(0.0, (h - 1) as f32) as u32;
        for x in 0..dst_edge {
            let sx = ((x as f32 + 0.5) * w as f32 / dst_edge as f32).floor().clamp(0.0, (w - 1) as f32) as u32;
            let si = ((sy * w + sx) * 4) as usize;
            let di = ((y * dst_edge + x) * 4) as usize;
            out[di..di + 4].copy_from_slice(&src[si..si + 4]);
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn build_lighting_uniforms(
    ibl: &IblMeta,
    has_brdf_lut: bool,
    local_light_count: usize,
    fog: &NativeAtmosphere,
    fog_backdrop: Option<&NativeBackdrop>,
    has_fog_cube: bool,
    world_scale: f32,
    world_origin_y: f32,
    wet_weather: Option<&NativeWetWeather>,
) -> LightingUniforms {
    let pack_height = |h: Option<[f32; 3]>| -> [f32; 3] {
        let Some([h_start, h_end, h_exp]) = h else {
            return [0.0, 0.0, 0.0];
        };
        let span = h_end - h_start;
        if span.abs() < 1e-5 || h_exp <= 0.0 {
            return [0.0, 0.0, 0.0];
        }
        [-h_start / span, 1.0 / span, h_exp]
    };

    let (grad_fog, grad_h, grad_col) = match fog.gradient.filter(|g| g.enabled && g.max_opacity > 0.0) {
        Some(g) => {
            let span = (g.end - g.start).max(1e-3);
            let h = pack_height(g.height);
            (
                [-g.start / span, 1.0 / span, g.max_opacity, g.exponent.max(1e-4)],
                [h[0], h[1], h[2], world_scale],
                [g.color[0], g.color[1], g.color[2], world_origin_y],
            )
        }
        None => ([0.0; 4], [0.0, 0.0, 0.0, world_scale], [0.0, 0.0, 0.0, world_origin_y]),
    };

    let (cube_fog, cube_h) = match fog.cubemap.filter(|c| c.enabled && c.max_opacity > 0.0) {
        Some(c) => {
            let span = (c.end - c.start).max(1e-3);
            let h = pack_height(c.height);
            (
                [-c.start / span, 1.0 / span, c.exponent.max(1e-4), c.max_opacity],
                [h[0], h[1], h[2], c.lod],
            )
        }
        None => ([0.0; 4], [0.0; 4]),
    };

    let (fog_intensity, fog_max_lod, fog_r0, fog_r1, fog_r2) = if let Some(bd) = fog_backdrop {
        let turns = bd.shader.map_or(0.0, |s| s[0]);
        let angle = bd.yaw.to_radians() - turns * std::f32::consts::TAU;
        let (s, c) = angle.sin_cos();
        (
            bd.intensity,
            (bd.levels.len().saturating_sub(1)) as f32,
            [c, 0.0, -s, 0.0],
            [-s, 0.0, -c, 0.0],
            [0.0, 1.0, 0.0, 0.0],
        )
    } else {
        (
            [1.0; 3],
            0.0,
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 0.0, -1.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
        )
    };

    let (wet_vec, wet_dir) = match wet_weather {
        Some(w) => ([w.coverage, w.drying, w.rain, w.ripples], w.direction.to_radians()),
        None => ([0.0; 4], 0.0),
    };

    LightingUniforms {
        ibl_origin_cell: [ibl.origin[0], ibl.origin[1], ibl.origin[2], ibl.cell_size],
        ibl_grid_meta: [ibl.dims[0] as f32, ibl.dims[1] as f32, ibl.dims[2] as f32, ibl.columns as f32],
        ibl_flags: [
            if ibl.has_ibl { 1.0 } else { 0.0 },
            ibl.max_mip,
            if has_brdf_lut { 1.0 } else { 0.0 },
            local_light_count as f32,
        ],
        grad_fog,
        grad_fog_height: grad_h,
        grad_fog_color: grad_col,
        cube_fog,
        cube_fog_height: cube_h,
        cube_fog_intensity: [fog_intensity[0], fog_intensity[1], fog_intensity[2], fog_max_lod],
        fog_cube_r0: fog_r0,
        fog_cube_r1: fog_r1,
        fog_cube_r2: fog_r2,
        wet_weather: wet_vec,
        wet_extra: [wet_dir, if has_fog_cube { 1.0 } else { 0.0 }, 0.0, 0.0],
    }
}

fn upload_bc6h_cube(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    bd: &NativeBackdrop,
    has_bc: bool,
) -> Option<wgpu::TextureView> {
    if !has_bc || bd.levels.is_empty() || bd.size < 4 || !bd.size.is_multiple_of(4) {
        return None;
    }
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("fog-backdrop-cube"),
        size: wgpu::Extent3d {
            width: bd.size,
            height: bd.size,
            depth_or_array_layers: 6,
        },
        mip_level_count: bd.levels.len() as u32,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Bc6hRgbUfloat,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: Some(wgpu::TextureViewDimension::Cube),
    });
    for (level, data) in bd.levels.iter().enumerate() {
        let edge = (bd.size >> level).max(1);
        let blocks = edge.div_ceil(4);
        let bpr = blocks * 16;
        let face_bytes = (bpr * blocks) as usize;
        if data.len() < face_bytes * 6 {
            break;
        }
        let copy_edge = blocks * 4;
        for face in 0..6u32 {
            let start = face as usize * face_bytes;
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &tex,
                    mip_level: level as u32,
                    origin: wgpu::Origin3d { x: 0, y: 0, z: face },
                    aspect: wgpu::TextureAspect::All,
                },
                &data[start..start + face_bytes],
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(bpr),
                    rows_per_image: Some(blocks),
                },
                wgpu::Extent3d {
                    width: copy_edge,
                    height: copy_edge,
                    depth_or_array_layers: 1,
                },
            );
        }
    }
    Some(tex.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::Cube),
        ..Default::default()
    }))
}

// ── Extended Source 2 Material Uploader (`GpuMapMaterialExtended`) ───────────────────────

/// Draw routing category for [`GpuMapMaterialExtended`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExtendedDrawBucket {
    Standard(DrawBucket),
    CutoutA2CFront,
    CutoutA2CDouble,
    Water,
    Glass,
}

/// Complete GPU material uniforms + `@group(1)` bind group supporting all Wave 1 Source 2 features.
pub struct GpuMapMaterialExtended {
    pub bucket: ExtendedDrawBucket,
    pub uniform_buf: wgpu::Buffer,
    pub bind_group: wgpu::BindGroup,
    pub uniforms: MapMaterialUniforms,
}

impl std::fmt::Debug for GpuMapMaterialExtended {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GpuMapMaterialExtended")
            .field("bucket", &self.bucket)
            .field("flags", &self.uniforms.flags)
            .finish_non_exhaustive()
    }
}

impl GpuMapMaterialExtended {
    /// Builds and uploads a complete Source 2 material into `@group(1)` for `map_full.wgsl`.
    #[allow(clippy::too_many_arguments)]
    pub fn upload(
        gpu: &GpuContext,
        pipelines: &MapFullPipelines,
        scene: &NativeMapScene,
        batch: &NativeBatch,
        mat: &NativeMaterial,
        model: Mat4,
        is_sky: bool,
        is_dynamic_prop: bool,
        tex_cache: &mut HashMap<(usize, bool), wgpu::TextureView>,
        vol_cache: &mut HashMap<usize, wgpu::TextureView>,
    ) -> Self {
        let device = &gpu.device;
        let queue = &gpu.queue;
        let fallbacks = upload_fallback_textures(device, queue);
        let fallback_vol = create_fallback_volume_3d(device, queue);

        let mut get_tex = |idx: usize, srgb: bool| -> Option<wgpu::TextureView> {
            if let Some(v) = tex_cache.get(&(idx, srgb)) {
                return Some(v.clone());
            }
            let desc = scene.textures.get(idx)?;
            let v = upload_native_texture_2d(device, queue, desc, srgb, gpu.has_bc_compression)?;
            tex_cache.insert((idx, srgb), v.clone());
            Some(v)
        };

        let mut get_vol = |idx: usize| -> Option<wgpu::TextureView> {
            if let Some(v) = vol_cache.get(&idx) {
                return Some(v.clone());
            }
            let vol = scene.foliage_volumes.get(idx)?;
            let v = upload_foliage_volume_3d(device, queue, vol)?;
            vol_cache.insert(idx, v.clone());
            Some(v)
        };

        let is_mod2x = mat.alpha == NativeAlphaMode::Mod2x;
        let is_multiply = mat.alpha == NativeAlphaMode::Multiply;

        let mut tex_base = mat
            .texture
            .and_then(|i| get_tex(i, !(is_mod2x || is_multiply)))
            .unwrap_or_else(|| fallbacks.white_view.clone());
        let mut tex_layer1 = fallbacks.white_view.clone();
        let mut tex_layer2 = fallbacks.white_view.clone();
        let mut tex_height0 = fallbacks.white_view.clone();
        let mut tex_height1 = fallbacks.white_view.clone();
        let mut tex_height2 = fallbacks.white_view.clone();
        let mut tex_normal0 = fallbacks.flat_normal_view.clone();
        let mut tex_normal1 = fallbacks.flat_normal_view.clone();
        let mut tex_normal2 = fallbacks.flat_normal_view.clone();
        let mut tex_ao0 = fallbacks.white_view.clone();
        let mut tex_ao1 = fallbacks.white_view.clone();
        let mut tex_ao2 = fallbacks.white_view.clone();
        let mut tex_aux = fallbacks.white_view.clone();
        let mut tex_foliage_vol = fallback_vol;

        let mut flags0: u32 = 0;
        let mut flags1: u32 = 0;
        let mut blend_kind: u32 = 0;
        let mut detail_mode: u32 = 0;

        if mat.unlit { flags0 |= 1; }
        if batch.has_lightmap && !is_sky { flags0 |= 2; }
        if batch.has_vertex_light { flags0 |= 32; }
        if mat.is_water || mat.water.is_some() { flags0 |= 64; }
        if mat.glass.is_some() { flags0 |= 256; }
        if mat.alpha == NativeAlphaMode::Cutout { flags0 |= 512; }
        if is_mod2x { flags0 |= 1024; }
        if is_multiply { flags0 |= 2048; }
        if is_sky { flags0 |= 4096; }
        if is_dynamic_prop { flags0 |= 8192; }
        if mat.dont_flip_backface_normals { flags0 |= 536_870_912; }
        if mat.alpha == NativeAlphaMode::Additive { flags1 |= 524_288; }

        let mut u = MapMaterialUniforms::zeroed();
        u.model = model.to_cols_array_2d();
        u.alpha_params = [
            mat.alpha_cutoff,
            if matches!(mat.alpha, NativeAlphaMode::Blend | NativeAlphaMode::Additive) {
                mat.opacity
            } else {
                1.0
            },
            1.0, // fade_opacity
            if batch.overlay { 1.0 } else { 0.0 },
        ];
        u.pbr_params = [mat.metalness, mat.reflectance, mat.model_tint_amount, 0.0];
        u.uv_xform = [
            if mat.uv_scale[0] == 0.0 { 1.0 } else { mat.uv_scale[0] },
            if mat.uv_scale[1] == 0.0 { 1.0 } else { mat.uv_scale[1] },
            mat.uv_offset[0],
            mat.uv_offset[1],
        ];
        u.scroll_anim = [mat.scroll[0], mat.scroll[1], 1.0, 1.0];
        u.color_tint = [mat.tint[0], mat.tint[1], mat.tint[2], 0.0];
        u.tint1 = [1.0; 4];
        u.tint2 = [1.0; 4];

        // Identity 3x4 color matrices by default
        let id_r0 = [1.0, 0.0, 0.0, 0.0];
        let id_r1 = [0.0, 1.0, 0.0, 0.0];
        let id_r2 = [0.0, 0.0, 1.0, 0.0];
        u.tinted_m0_r0 = id_r0; u.tinted_m0_r1 = id_r1; u.tinted_m0_r2 = id_r2;
        u.tinted_m1_r0 = id_r0; u.tinted_m1_r1 = id_r1; u.tinted_m1_r2 = id_r2;
        u.tinted_m2_r0 = id_r0; u.tinted_m2_r1 = id_r1; u.tinted_m2_r2 = id_r2;
        u.hmeta0 = [1.0, 0.0, 0.0, 0.0];
        u.hmeta1 = [1.0, 0.0, 0.0, 0.0];
        u.hmeta2 = [1.0, 0.0, 0.0, 0.0];
        u.l0_u = [1.0, 0.0, 0.0, 1.0]; u.l0_v = [0.0, 1.0, 0.0, 0.0];
        u.l1_u = [1.0, 0.0, 0.0, 1.0]; u.l1_v = [0.0, 1.0, 0.0, 0.0];
        u.l2_u = [1.0, 0.0, 0.0, 1.0]; u.l2_v = [0.0, 1.0, 0.0, 0.0];
        u.n0_u = [1.0, 0.0, 0.0, 1.0]; u.n0_v = [0.0, 1.0, 0.0, 0.0];
        u.n1_u = [1.0, 0.0, 0.0, 1.0]; u.n1_v = [0.0, 1.0, 0.0, 0.0];
        u.n2_u = [1.0, 0.0, 0.0, 1.0]; u.n2_v = [0.0, 1.0, 0.0, 0.0];

        // Animation
        if let Some(anim) = mat.animation {
            flags0 |= 268_435_456;
            u.scroll_anim[2] = anim.grid[0].max(1) as f32;
            u.scroll_anim[3] = anim.grid[1].max(1) as f32;
            u.anim_extra = [
                anim.frames.max(1) as f32,
                anim.frame_seconds.max(1e-4),
                anim.offset_seconds,
                mat.alpha_edge_strength.unwrap_or(-1.0),
            ];
        } else {
            u.anim_extra[3] = mat.alpha_edge_strength.unwrap_or(-1.0);
        }

        // Per-mip alpha cutoffs
        let cutoffs = if !mat.alpha_cutoffs.is_empty() {
            &mat.alpha_cutoffs
        } else if let Some(fol) = &mat.foliage {
            &fol.alpha_cutoffs
        } else {
            &[] as &[f32]
        };
        if cutoffs.len() > 1 {
            flags1 |= 262_144;
            let count = cutoffs.len().min(7);
            let mut packed = [mat.alpha_cutoff; 7];
            for (i, &c) in cutoffs.iter().take(count).enumerate() {
                packed[i] = c;
            }
            u.alpha_cutoffs0 = [packed[0], packed[1], packed[2], packed[3]];
            u.alpha_cutoffs1 = [packed[4], packed[5], packed[6], count as f32];
        }

        // Tint mask
        if let Some(tm) = mat.tint_mask
            && let Some(v) = get_tex(tm, false)
        {
            tex_aux = v;
            flags0 |= 524_288;
        }

        // Metalness texture
        if let Some(mt) = mat.metalness_texture
            && let Some(v) = get_tex(mt, false)
        {
            tex_ao0 = v;
            flags0 |= 1_048_576;
        }

        // Blend modes (Height / Mask / Decal)
        if let Some(blend) = &mat.blend {
            match blend {
                NativeBlend::Height { new_blending, color_tint, model_tint_amount, layers } => {
                    if *new_blending { flags0 |= 16384; }
                    u.uv_xform = [1.0, 1.0, 0.0, 0.0];
                    u.color_tint[0] = color_tint[0];
                    u.color_tint[1] = color_tint[1];
                    u.color_tint[2] = color_tint[2];
                    u.pbr_params[2] = *model_tint_amount;
                    blend_kind = layers.len().clamp(1, 3) as u32;

                    if let Some(l0) = layers.first() {
                        u.l0_u = [l0.uv[0], l0.uv[1], l0.uv[2], f32::from(l0.uv_set)];
                        u.l0_v = [l0.uv[3], l0.uv[4], l0.uv[5], 0.0];
                        u.hband0 = [l0.height_scale, l0.height_zero, l0.softness, l0.mask_with_height];
                        u.hmeta0 = [l0.tint_mask[0], l0.tint_mask[1], l0.underlying, l0.color_overlay];
                        u.hextra0 = [l0.color_replace, f32::from(l0.vertex_color_mode), f32::from(l0.model_tint), 0.0];
                        let cm0 = color_matrix_rows(&l0.tinted);
                        u.tinted_m0_r0 = cm0[0]; u.tinted_m0_r1 = cm0[1]; u.tinted_m0_r2 = cm0[2];
                        if let Some(ds) = l0.distance_softness { u.color_tint[3] = ds; }
                        if let Some(v) = get_tex(l0.height, false) { tex_height0 = v; }
                    }
                    if let Some(l1) = layers.get(1) {
                        u.l1_u = [l1.uv[0], l1.uv[1], l1.uv[2], f32::from(l1.uv_set)];
                        u.l1_v = [l1.uv[3], l1.uv[4], l1.uv[5], 0.0];
                        u.hband1 = [l1.height_scale, l1.height_zero, l1.softness, l1.mask_with_height];
                        u.hmeta1 = [l1.tint_mask[0], l1.tint_mask[1], l1.underlying, l1.color_overlay];
                        let br = l1.border_roughness.and_then(|b| b.roughness);
                        if br.is_some() { flags1 |= 2_097_152; }
                        u.hextra1 = [l1.color_replace, f32::from(l1.vertex_color_mode), f32::from(l1.model_tint), br.unwrap_or(0.5)];
                        let cm1 = color_matrix_rows(&l1.tinted);
                        u.tinted_m1_r0 = cm1[0]; u.tinted_m1_r1 = cm1[1]; u.tinted_m1_r2 = cm1[2];
                        if let Some(f) = l1.facing {
                            let d = source_dir_to_world(f.direction);
                            u.facing1 = [d.x, d.y, d.z, f.spread];
                            u.facing_border[0] = f.softness;
                        }
                        if let Some(v) = get_tex(l1.texture, true) { tex_layer1 = v; }
                        if let Some(v) = get_tex(l1.height, false) { tex_height1 = v; }
                    }
                    if let Some(l2) = layers.get(2) {
                        u.l2_u = [l2.uv[0], l2.uv[1], l2.uv[2], f32::from(l2.uv_set)];
                        u.l2_v = [l2.uv[3], l2.uv[4], l2.uv[5], 0.0];
                        u.hband2 = [l2.height_scale, l2.height_zero, l2.softness, l2.mask_with_height];
                        u.hmeta2 = [l2.tint_mask[0], l2.tint_mask[1], l2.underlying, l2.color_overlay];
                        u.hextra2 = [l2.color_replace, f32::from(l2.vertex_color_mode), f32::from(l2.model_tint), 0.0];
                        let cm2 = color_matrix_rows(&l2.tinted);
                        u.tinted_m2_r0 = cm2[0]; u.tinted_m2_r1 = cm2[1]; u.tinted_m2_r2 = cm2[2];
                        if let Some(f) = l2.facing {
                            let d = source_dir_to_world(f.direction);
                            u.facing2 = [d.x, d.y, d.z, f.spread];
                            u.facing_border[1] = f.softness;
                        }
                        if let Some(v) = get_tex(l2.texture, true) { tex_layer2 = v; }
                        if let Some(v) = get_tex(l2.height, false) { tex_height2 = v; }
                    }
                    if let Some(ov) = mat.blend_color_overlay
                        && let Some(v) = get_tex(ov.texture, true)
                    {
                        flags0 |= 1_073_741_824;
                        tex_ao1 = v;
                        u.mask_u = [ov.uv[0], ov.uv[1], ov.uv[2], f32::from(ov.uv_set)];
                        u.mask_v = [ov.uv[3], ov.uv[4], ov.uv[5], 0.0];
                        u.mask_border[3] = ov.darkness;
                        u.mask_border_tint = [
                            ov.layer_strength[0],
                            ov.layer_strength[1],
                            ov.layer_strength[2],
                            ov.brightness,
                        ];
                    }
                }
                NativeBlend::Mask { layer2, layer1_uv, layer2_uv, tint1, tint2, mask_texture, mask_channel } => {
                    blend_kind = 4;
                    u.uv_xform = [1.0, 1.0, 0.0, 0.0];
                    u.l0_u = [layer1_uv[0], layer1_uv[1], layer1_uv[2], 1.0];
                    u.l0_v = [layer1_uv[3], layer1_uv[4], layer1_uv[5], 0.0];
                    u.l1_u = [layer2_uv[0], layer2_uv[1], layer2_uv[2], 1.0];
                    u.l1_v = [layer2_uv[3], layer2_uv[4], layer2_uv[5], 0.0];
                    u.tint1 = [tint1[0], tint1[1], tint1[2], 0.0];
                    u.tint2 = [tint2[0], tint2[1], tint2[2], 0.1];
                    if let Some(v) = get_tex(*layer2, true) { tex_layer1 = v; }
                    if let Some(bm) = mat.blend_mask {
                        flags0 |= 2_147_483_648;
                        u.pbr_params[3] = f32::from(bm.channel);
                        u.mask_u = [bm.uv[0], bm.uv[1], bm.uv[2], 1.0];
                        u.mask_v = [bm.uv[3], bm.uv[4], bm.uv[5], 0.0];
                        match bm.softness {
                            NativeSoftness::Constant { value } => { u.tint1[3] = 0.0; u.tint2[3] = value; }
                            NativeSoftness::MaskRed => { u.tint1[3] = 1.0; }
                            NativeSoftness::PaintAlpha => { u.tint1[3] = 2.0; }
                        }
                        if let Some(b) = bm.border {
                            flags1 |= 1_048_576;
                            u.mask_border = [b.offset, b.softness, b.strength, 0.0];
                            u.mask_border_tint = [b.tint[0], b.tint[1], b.tint[2], 0.0];
                        }
                        if let Some(v) = get_tex(bm.texture, false) { tex_height0 = v; }
                    } else if let Some(mt) = mask_texture {
                        flags0 |= 2_147_483_648;
                        u.pbr_params[3] = f32::from(*mask_channel);
                        u.mask_u = [1.0, 0.0, 0.0, 1.0];
                        u.mask_v = [0.0, 1.0, 0.0, 0.0];
                        if let Some(v) = get_tex(*mt, false) { tex_height0 = v; }
                    }
                }
                NativeBlend::Decal { texture, multiply } => {
                    blend_kind = 5;
                    if *multiply { flags0 |= 32768; }
                    if let Some(v) = get_tex(*texture, true) { tex_layer1 = v; }
                }
            }
        }

        // Two-texture blend
        if let Some(tt) = mat.two_texture {
            flags0 |= 134_217_728;
            u.l0_u = [tt.primary_uv[0], tt.primary_uv[1], tt.primary_uv[2], 1.0];
            u.l0_v = [tt.primary_uv[3], tt.primary_uv[4], tt.primary_uv[5], 0.0];
            u.l1_u = [tt.secondary_uv[0], tt.secondary_uv[1], tt.secondary_uv[2], 1.0];
            u.l1_v = [tt.secondary_uv[3], tt.secondary_uv[4], tt.secondary_uv[5], 0.0];
            if let Some(rate) = tt.offset_rate {
                u.scroll_anim[0] = rate[0];
                u.scroll_anim[1] = rate[1];
            }
            if let Some(v) = get_tex(tt.texture, true) { tex_layer1 = v; }
        }

        // Normals & AO across layers 0/1/2 (from surface_layers or legacy normal0/1/2 & ao0/1/2)
        if let Some((ni, uv, set)) = mat.normal0
            && let Some(v) = get_tex(ni, false)
        {
            tex_normal0 = v;
            u.n0_u = [uv[0], uv[1], uv[2], f32::from(set)];
            u.n0_v = [uv[3], uv[4], uv[5], 0.0];
            flags0 |= 4;
        }
        if let Some(ni) = mat.normal1
            && let Some(v) = get_tex(ni, false)
        {
            tex_normal1 = v;
            if let Some((uv, set)) = mat.normal1_uv {
                u.n1_u = [uv[0], uv[1], uv[2], f32::from(set)];
                u.n1_v = [uv[3], uv[4], uv[5], 0.0];
            }
            flags0 |= 8;
        }
        if let Some((ni, uv, set)) = mat.normal2
            && let Some(v) = get_tex(ni, false)
        {
            tex_normal2 = v;
            u.n2_u = [uv[0], uv[1], uv[2], f32::from(set)];
            u.n2_v = [uv[3], uv[4], uv[5], 0.0];
            flags0 |= 16;
        }

        if let Some((ai, uv, set, ch)) = mat.ao0
            && let Some(v) = get_tex(ai, false)
        {
            tex_ao0 = v;
            u.ao0_u = [uv[0], uv[1], uv[2], f32::from(set)];
            u.ao0_v = [uv[3], uv[4], uv[5], f32::from(ch)];
            flags0 |= 65_536;
        }
        if let Some((ai, uv, set, ch)) = mat.ao1
            && let Some(v) = get_tex(ai, false)
        {
            tex_ao1 = v;
            u.ao1_u = [uv[0], uv[1], uv[2], f32::from(set)];
            u.ao1_v = [uv[3], uv[4], uv[5], f32::from(ch)];
            flags0 |= 131_072;
        }
        if let Some((ai, uv, set, ch)) = mat.ao2
            && let Some(v) = get_tex(ai, false)
        {
            tex_ao2 = v;
            u.ao2_u = [uv[0], uv[1], uv[2], f32::from(set)];
            u.ao2_v = [uv[3], uv[4], uv[5], f32::from(ch)];
            flags0 |= 262_144;
        }

        // Detail texture (first active detail layer)
        if let Some(det) = mat.details.first() {
            flags0 |= 4_194_304;
            detail_mode = match det.mode {
                NativeDetailMode::Mod2x => 0,
                NativeDetailMode::Overlay => 1,
                NativeDetailMode::Normal => 2,
                NativeDetailMode::OverlayNormal => 3,
                NativeDetailMode::Environment => 4,
                NativeDetailMode::Lightmapped => 5,
            };
            if det.gamma22 { flags1 |= 2048; }
            if let Some(ci) = det.color && let Some(v) = get_tex(ci, !det.gamma22) {
                tex_ao2 = v;
                flags1 |= 4096;
            }
            if let Some(ni) = det.normal && let Some(v) = get_tex(ni, false) {
                tex_normal0 = v;
                flags1 |= 8192;
            }
            if let Some(mi) = det.mask && let Some(v) = get_tex(mi, false) {
                tex_aux = v;
                flags1 |= 16384;
            }
            u.detail_u = [det.uv[0], det.uv[1], det.uv[2], f32::from(det.uv_set)];
            u.detail_v = [det.uv[3], det.uv[4], det.uv[5], 0.0];
            u.detail_params = [det.strength, det.blend_factor, det.blend_to_full, f32::from(det.layer)];
            u.detail_tint = [det.tint[0], det.tint[1], det.tint[2], 0.0];
        }

        // Self-illumination
        if let Some(si) = mat.self_illum {
            flags0 |= 8_388_608;
            if si.use_secondary_uv { flags1 |= 32768; }
            if let Some(mi) = si.mask_texture && let Some(v) = get_tex(mi, true) {
                tex_ao1 = v;
            }
            u.self_illum_tint = [si.tint[0], si.tint[1], si.tint[2], si.brightness];
            u.self_illum_params = [si.albedo_factor, si.scale, si.scroll_speed[0], si.scroll_speed[1]];
        }

        // Glass
        if let Some(gl) = mat.glass {
            if let Some(ti) = gl.tint && let Some(v) = get_tex(ti, true) {
                tex_layer1 = v;
            }
            u.glass_params = [gl.opacity_range[0], gl.opacity_range[1], gl.roughness, 1.0];
        }

        // Interior Parallax Windows
        if let Some(px) = mat.parallax {
            flags0 |= 2_097_152;
            // 968dc392 tslMapParallax samples the mask from its own texture; `tex_base` stays the
            // outside (frame/wall) albedo. Binding the mask there shaded windows with the raw
            // mask channels as albedo (neon red for R-only masks). `tex_height2` is free here.
            if let Some(v) = get_tex(px.mask, false) { tex_height2 = v; }
            if let Some(v) = get_tex(px.layers[0].color, true) { tex_layer1 = v; }
            if let Some(v) = get_tex(px.layers[1].color, true) { tex_layer2 = v; }
            u.glass_params[3] = px.emissive_fresnel;
            u.parallax_l0 = [px.layers[0].offset, px.layers[0].refraction, px.layers[0].blur[0], px.layers[0].blur[1]];
            u.parallax_l0_em = [px.layers[0].emissive[0], px.layers[0].emissive[1], px.layers[0].emissive[2], 0.0];
            u.parallax_l1 = [px.layers[1].offset, px.layers[1].refraction, px.layers[1].blur[0], px.layers[1].blur[1]];
            u.parallax_l1_em = [px.layers[1].emissive[0], px.layers[1].emissive[1], px.layers[1].emissive[2], 0.0];
        }

        // Foliage & Transmissive
        if let Some(fol) = &mat.foliage {
            flags0 |= 33_554_432;
            if let Some(surf) = fol.surface {
                u.foliage_surface = [surf.normal_roughness[0], surf.normal_roughness[1], surf.normal_roughness[2], 0.0];
                if let Some(vl) = surf.vertex_lighting {
                    u.foliage_vlight = vl;
                }
            } else {
                u.foliage_surface = [1.0, 1.0, 1.0, 0.0];
            }
            if let Some(vi) = fol.noise_volume && let Some(v) = get_vol(vi) {
                tex_foliage_vol = v;
            }
            if let Some(wind) = fol.wind {
                match wind {
                    NativeFoliageWind::Sway { sway, flutter } => {
                        flags1 |= 1;
                        u.foliage_wind0 = sway;
                        u.foliage_wind1 = flutter;
                    }
                    NativeFoliageWind::Noise { layers, use_env_wind } => {
                        flags1 |= 2;
                        if use_env_wind { flags1 |= 4; }
                        u.foliage_wind0 = [layers[0].scale[0], layers[0].scale[1], layers[0].scale[2], layers[0].strength];
                        u.foliage_wind1 = [layers[0].speed[0], layers[0].speed[1], layers[0].speed[2], layers[0].falloff];
                        u.foliage_wind2 = [layers[1].scale[0], layers[1].scale[1], layers[1].scale[2], layers[1].strength];
                        u.foliage_wind3 = [layers[1].speed[0], layers[1].speed[1], layers[1].speed[2], layers[1].falloff];
                    }
                }
            }
        }
        let trans = mat.transmissive.or_else(|| mat.foliage.as_ref().and_then(|f| f.transmissive));
        if let Some(tr) = trans {
            flags0 |= 67_108_864;
            if tr.use_albedo { flags1 |= 8; }
            if tr.disable_shadows { flags1 |= 16; }
            if let Some(ti) = tr.texture && let Some(v) = get_tex(ti, true) {
                tex_layer2 = v;
            }
        }

        // Wetness / Puddles
        if let Some(wet) = mat.wetness {
            flags0 |= 16_777_216;
            if wet.vertical_puddles { flags1 |= 65_536; }
            if let Some(wh) = wet.height && let Some(v) = get_tex(wh.texture, false) {
                tex_height0 = v;
                flags1 |= 131_072;
            }
            if let Some(v) = get_tex(wet.waves, false) { tex_aux = v; }
            u.wet_darkening = [wet.darkening[0], wet.darkening[1], wet.darkening[2], wet.puddle_height];
            u.wet_sediment = [wet.sediment_tint[0], wet.sediment_tint[1], wet.sediment_tint[2], wet.sediment_opacity];
            u.wet_puddle = [wet.puddle_strength, wet.puddle_softness, wet.puddle_roughness, wet.sheen_strength];
            u.wet_rain = [wet.rain_strength, wet.ripple_strength, wet.horizontal_tolerance, wet.edge_strength];
        }

        // Water (`csgo_water_fancy` / `csgo_water` flow)
        if let Some(wat) = &mat.water {
            if let Some(v) = get_tex(wat.waves, false) { tex_height0 = v; }
            if let Some(di) = wat.debris && let Some(v) = get_tex(di, true) {
                tex_base = v;
                flags1 |= 32;
            }
            u.water_column = [wat.depth, wat.max_depth, wat.fog_strength, wat.decay_strength];
            u.water_fog = [wat.fog_color[0], wat.fog_color[1], wat.fog_color[2], wat.fog_shadow_strength];
            u.water_decay = [wat.decay_color[0], wat.decay_color[1], wat.decay_color[2], wat.darkening];
            u.water_waves0 = [wat.wave_scale[0], wat.wave_scale[1], wat.direction.to_radians(), wat.speed];
            u.water_waves1 = [f32::from(wat.iterations), wat.sharpness, wat.normal_strength, wat.phase_offset];
            u.water_glint = [wat.reflectance, wat.fresnel_exponent, wat.specular_power, wat.refraction_limit.unwrap_or(1.0)];
            u.water_rough = [wat.roughness[0], wat.roughness[1], 1.0, 1.0];

            match wat.shader {
                NativeWaterShader::Fancy(f) => {
                    u.water_rough[2] = f.cube_intensity;
                    u.water_rough[3] = f.environment_brightness;
                    if f.triplanar_caustics { flags1 |= 1024; }
                    if let Some(ssr) = f.ssr {
                        flags1 |= 256;
                        u.water_ssr = [f32::from(ssr.steps), ssr.step_size, ssr.thickness, ssr.brightness];
                    }
                }
                NativeWaterShader::Flow(fl) => {
                    flags0 |= 128;
                    if let Some(v) = get_tex(fl.flow_map, false) { tex_layer1 = v; }
                    if let Some(v) = get_tex(fl.noise_map, false) { tex_layer2 = v; }
                    u.water_flow0 = [fl.world_position_scale, fl.world_uv_scale, fl.normal_uv_scale, fl.noise_uv_scale];
                    u.water_flow1 = [fl.time_scale, fl.phase_interval, fl.scroll_distance, fl.lerp_exponent];
                    u.water_flow2 = [fl.noise_strength, fl.bump_strength, fl.refraction_amount, fl.reflection_power];
                    // Pack flow-water depth range, refraction tint, and directional reflection into
                    // the fancy-only water slots so `shade_water` matches `968dc392:mapWaterShader.ts` 1:1.
                    u.water_decay = [fl.refraction_tint[0], fl.refraction_tint[1], fl.refraction_tint[2], fl.clip_adjustment];
                    u.water_waves0 = [fl.depth_start, fl.depth_end, fl.clip_adjustment, 0.0];
                    let refl_dir_w = source_dir_to_world(fl.reflection_direction);
                    u.water_waves1 = [refl_dir_w.x, refl_dir_w.y, refl_dir_w.z, 0.0];
                    u.water_ssr = [fl.reflection_color[0], fl.reflection_color[1], fl.reflection_color[2], fl.reflection_power];
                }
            }
            if let Some(fc) = wat.foam_caustics {
                if let Some(fi) = fc.foam_texture && let Some(v) = get_tex(fi, false) {
                    tex_height1 = v;
                    flags1 |= 64;
                    u.water_foam = [fc.foam_color[0], fc.foam_color[1], fc.foam_color[2], fc.foam_depth];
                }
                if let Some(dni) = fc.debris_normal_texture && let Some(v) = get_tex(dni, false) {
                    tex_height2 = v;
                    flags1 |= 4_194_304;
                }
                if fc.caustics_enabled && fc.caustics_strength > 0.0 {
                    flags1 |= 128;
                    u.water_caustic = [fc.caustic_uv_scale, fc.caustics_strength, fc.caustic_sharpness, fc.caustic_depth_falloff];
                }
            }
            if let Some(sf) = wat.skybox_fade {
                flags1 |= 512;
                let inv_x = 1.0 / (sf.max[0] - sf.min[0]).max(1e-3);
                let inv_y = 1.0 / (sf.max[1] - sf.min[1]).max(1e-3);
                u.water_fade = [sf.min[0], sf.min[1], inv_x, inv_y];
                u.water_rough[3] = sf.range.max(1e-4);
            }
        }

        u.flags = [flags0, flags1, blend_kind, detail_mode];

        let uniform_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("map-mat-ext-ubo"),
            contents: bytemuck::bytes_of(&u),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("map-mat-ext-bg"),
            layout: &pipelines.material_bgl,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: uniform_buf.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&tex_base) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&tex_layer1) },
                wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(&tex_layer2) },
                wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::TextureView(&tex_height0) },
                wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::TextureView(&tex_height1) },
                wgpu::BindGroupEntry { binding: 6, resource: wgpu::BindingResource::TextureView(&tex_height2) },
                wgpu::BindGroupEntry { binding: 7, resource: wgpu::BindingResource::TextureView(&tex_normal0) },
                wgpu::BindGroupEntry { binding: 8, resource: wgpu::BindingResource::TextureView(&tex_normal1) },
                wgpu::BindGroupEntry { binding: 9, resource: wgpu::BindingResource::TextureView(&tex_normal2) },
                wgpu::BindGroupEntry { binding: 10, resource: wgpu::BindingResource::TextureView(&tex_ao0) },
                wgpu::BindGroupEntry { binding: 11, resource: wgpu::BindingResource::TextureView(&tex_ao1) },
                wgpu::BindGroupEntry { binding: 12, resource: wgpu::BindingResource::TextureView(&tex_ao2) },
                wgpu::BindGroupEntry { binding: 13, resource: wgpu::BindingResource::TextureView(&tex_aux) },
                wgpu::BindGroupEntry { binding: 14, resource: wgpu::BindingResource::TextureView(&tex_foliage_vol) },
            ],
        });

        let bucket = if mat.water.is_some() || mat.is_water {
            ExtendedDrawBucket::Water
        } else if mat.glass.is_some() {
            ExtendedDrawBucket::Glass
        } else {
            match mat.alpha {
                NativeAlphaMode::Opaque => ExtendedDrawBucket::Standard(if mat.two_sided {
                    DrawBucket::OpaqueDouble
                } else {
                    DrawBucket::OpaqueFront
                }),
                NativeAlphaMode::Cutout => {
                    if mat.foliage.is_some() || !mat.alpha_cutoffs.is_empty() {
                        if mat.two_sided {
                            ExtendedDrawBucket::CutoutA2CDouble
                        } else {
                            ExtendedDrawBucket::CutoutA2CFront
                        }
                    } else if mat.two_sided {
                        ExtendedDrawBucket::Standard(DrawBucket::CutoutDouble)
                    } else {
                        ExtendedDrawBucket::Standard(DrawBucket::CutoutFront)
                    }
                }
                NativeAlphaMode::Blend => ExtendedDrawBucket::Standard(DrawBucket::Blend),
                NativeAlphaMode::Additive => ExtendedDrawBucket::Standard(DrawBucket::Additive),
                NativeAlphaMode::Multiply => ExtendedDrawBucket::Standard(DrawBucket::Multiply),
                NativeAlphaMode::Mod2x => ExtendedDrawBucket::Standard(DrawBucket::Mod2x),
            }
        };

        Self {
            bucket,
            uniform_buf,
            bind_group,
            uniforms: u,
        }
    }

    /// Updates dynamic distance-fade opacity (from [`MapVisibilityCuller`]).
    pub fn update_fade_opacity(&mut self, queue: &wgpu::Queue, fade_opacity: f32) {
        if (self.uniforms.alpha_params[2] - fade_opacity).abs() > 1e-4 {
            self.uniforms.alpha_params[2] = fade_opacity;
            queue.write_buffer(&self.uniform_buf, 0, bytemuck::bytes_of(&self.uniforms));
        }
    }
}

fn upload_foliage_volume_3d(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    vol: &NativeFoliageVolume,
) -> Option<wgpu::TextureView> {
    let [w, h, d] = vol.dimensions;
    let expected = (w * h * d * 4) as usize;
    if w == 0 || h == 0 || d == 0 || vol.data.len() < expected {
        return None;
    }
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("foliage-wind-volume-3d"),
        size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: d },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D3,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: Some(wgpu::TextureViewDimension::D3),
    });
    queue.write_texture(
        tex.as_image_copy(),
        &vol.data[..expected],
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(w * 4),
            rows_per_image: Some(h),
        },
        wgpu::Extent3d { width: w, height: h, depth_or_array_layers: d },
    );
    Some(tex.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::D3),
        ..Default::default()
    }))
}

fn create_fallback_volume_3d(device: &wgpu::Device, queue: &wgpu::Queue) -> wgpu::TextureView {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("foliage-fallback-vol-3d"),
        size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D3,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: Some(wgpu::TextureViewDimension::D3),
    });
    queue.write_texture(
        tex.as_image_copy(),
        &[128u8, 128, 128, 255],
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(4), rows_per_image: Some(1) },
        wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
    );
    tex.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::D3),
        ..Default::default()
    })
}

// ── 3D Skybox Cloud & Beam Effect Layers (`GpuSkyEffects`) ───────────────────────────────

#[derive(Debug)]
pub struct GpuSkyEffectLayer {
    pub render_order: i32,
    pub additive: bool,
    pub depth_test: bool,
    pub vertex_buf: wgpu::Buffer,
    pub index_buf: wgpu::Buffer,
    pub index_count: u32,
    pub uniform_buf: wgpu::Buffer,
    pub bind_group: wgpu::BindGroup,
    pub base_uniforms: SkyEffectUniforms,
}

/// GPU 3D skybox cloud/beam effect layers rendered in the sky pass.
#[derive(Debug, Default)]
pub struct GpuSkyEffects {
    pub layers: Vec<GpuSkyEffectLayer>,
}

impl GpuSkyEffects {
    pub fn upload(
        gpu: &GpuContext,
        pipelines: &MapFullPipelines,
        scene: &NativeMapScene,
        effects: &NativeSkyEffects,
        sky_fog: Option<&NativeAtmosphere>,
        sky_scale: f32,
    ) -> Self {
        let device = &gpu.device;
        let queue = &gpu.queue;
        let fallbacks = upload_fallback_textures(device, queue);
        let fallback_depth = create_fallback_r32f_depth(device, queue);
        let mut tex_cache: HashMap<(usize, bool), wgpu::TextureView> = HashMap::new();

        let mut get_tex = |idx: usize, srgb: bool| -> Option<wgpu::TextureView> {
            if let Some(v) = tex_cache.get(&(idx, srgb)) {
                return Some(v.clone());
            }
            let desc = scene.textures.get(idx)?;
            let v = upload_native_texture_2d(device, queue, desc, srgb, gpu.has_bc_compression)?;
            tex_cache.insert((idx, srgb), v.clone());
            Some(v)
        };

        let (fog_grad, fog_col) = sky_fog
            .and_then(|f| f.gradient.filter(|g| g.enabled && g.max_opacity > 0.0))
            .map_or(([0.0; 4], [0.0, 0.0, 0.0, sky_scale]), |g| {
                let span = (g.end - g.start).max(1e-3);
                (
                    [-g.start / span, 1.0 / span, g.max_opacity, g.exponent.max(1e-4)],
                    [g.color[0], g.color[1], g.color[2], sky_scale],
                )
            });

        let mut layers = Vec::with_capacity(effects.layers.len());
        for layer in &effects.layers {
            if layer.positions.is_empty() || layer.indices.is_empty() {
                continue;
            }
            let verts: Vec<SkyEffectVertex> = (0..layer.positions.len())
                .map(|i| {
                    let wp = source_to_world(layer.positions[i]);
                    let n = layer
                        .normals
                        .get(i)
                        .copied()
                        .map_or([0.0, 1.0, 0.0], |v| [v[0], v[2], -v[1]]);
                    let uv = layer.uvs.get(i).copied().unwrap_or([0.0, 0.0]);
                    let tint = layer.tints.get(i).copied().unwrap_or([255, 255, 255, 255]);
                    SkyEffectVertex { pos: wp.to_array(), normal: n, uv, tint }
                })
                .collect();

            let p = &layer.params;
            let color_v = p
                .color_texture
                .and_then(|i| get_tex(i, true))
                .unwrap_or_else(|| fallbacks.white_view.clone());
            let m0 = p.masks[0].texture.and_then(|i| get_tex(i, false));
            let m1 = p.masks[1].texture.and_then(|i| get_tex(i, false));
            let m2 = p.masks[2].texture.and_then(|i| get_tex(i, false));
            let tm = p.tint_mask.and_then(|i| get_tex(i, false));

            let additive = p.blend == NativeSkyEffectBlend::Additive;
            let mut flags: u32 = 0;
            if additive { flags |= 1; }
            if p.fog_enabled { flags |= 2; }
            if p.flip_backface_normals { flags |= 4; }
            if m0.is_some() { flags |= 8; }
            if m1.is_some() { flags |= 16; }
            if m2.is_some() { flags |= 32; }
            if tm.is_some() { flags |= 64; }
            if p.fade_distance.abs() > 1e-4 { flags |= 128; }
            if p.depth_feather.is_some() { flags |= 256; }

            let to_addr = |a: NativeSkyEffectAddress| match a {
                NativeSkyEffectAddress::Repeat => wgpu::AddressMode::Repeat,
                NativeSkyEffectAddress::Mirror => wgpu::AddressMode::MirrorRepeat,
                NativeSkyEffectAddress::Clamp => wgpu::AddressMode::ClampToEdge,
            };
            let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("sky-fx-sampler"),
                address_mode_u: to_addr(p.address[0]),
                address_mode_v: to_addr(p.address[1]),
                address_mode_w: wgpu::AddressMode::ClampToEdge,
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                mipmap_filter: wgpu::MipmapFilterMode::Linear,
                ..Default::default()
            });

            let base_uniforms = SkyEffectUniforms {
                view_proj: Mat4::IDENTITY.to_cols_array_2d(),
                inv_proj: Mat4::IDENTITY.to_cols_array_2d(),
                eye_time: [0.0; 4],
                color_tint: [p.color_tint[0], p.color_tint[1], p.color_tint[2], p.color_boost],
                scroll_opacity: [p.color_scroll[0], p.color_scroll[1], p.opacity_scale, flags as f32],
                fresnel_params: [p.fresnel.min, p.fresnel.max, p.fresnel.falloff, p.fresnel_exponent],
                fade_params: [p.fade.min, p.fade.max, p.fade.falloff, p.fade_distance],
                mask0_params: [p.masks[0].scale[0], p.masks[0].scale[1], p.masks[0].pan_speed[0], p.masks[0].pan_speed[1]],
                mask1_params: [p.masks[1].scale[0], p.masks[1].scale[1], p.masks[1].pan_speed[0], p.masks[1].pan_speed[1]],
                mask2_params: [p.masks[2].scale[0], p.masks[2].scale[1], p.masks[2].pan_speed[0], p.masks[2].pan_speed[1]],
                feather_vp: [
                    p.depth_feather.map_or(0.0, |f| f.distance),
                    p.depth_feather.map_or(1.0, |f| f.falloff),
                    1.0,
                    1.0,
                ],
                fog_grad,
                fog_color: fog_col,
            };

            let uniform_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("sky-fx-ubo"),
                contents: bytemuck::bytes_of(&base_uniforms),
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            });
            let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("sky-fx-bg"),
                layout: &pipelines.sky_effect_bgl,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: uniform_buf.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&color_v) },
                    wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(m0.as_ref().unwrap_or(&fallbacks.white_view)) },
                    wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(m1.as_ref().unwrap_or(&fallbacks.white_view)) },
                    wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::TextureView(m2.as_ref().unwrap_or(&fallbacks.white_view)) },
                    wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::TextureView(tm.as_ref().unwrap_or(&fallbacks.white_view)) },
                    wgpu::BindGroupEntry { binding: 6, resource: wgpu::BindingResource::TextureView(&fallback_depth) },
                    wgpu::BindGroupEntry { binding: 7, resource: wgpu::BindingResource::Sampler(&sampler) },
                ],
            });
            let vertex_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("sky-fx-vb"),
                contents: bytemuck::cast_slice(&verts),
                usage: wgpu::BufferUsages::VERTEX,
            });
            let index_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("sky-fx-ib"),
                contents: bytemuck::cast_slice(&layer.indices),
                usage: wgpu::BufferUsages::INDEX,
            });

            layers.push(GpuSkyEffectLayer {
                render_order: layer.render_order,
                additive,
                depth_test: p.depth_test,
                vertex_buf,
                index_buf,
                index_count: layer.indices.len() as u32,
                uniform_buf,
                bind_group,
                base_uniforms,
            });
        }

        layers.sort_by_key(|l| l.render_order);
        Self { layers }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update_camera(
        &mut self,
        queue: &wgpu::Queue,
        view_proj: Mat4,
        inv_proj: Mat4,
        sky_eye: Vec3,
        time_sec: f32,
        vp_w: f32,
        vp_h: f32,
    ) {
        let vp_arr = view_proj.to_cols_array_2d();
        let inv_arr = inv_proj.to_cols_array_2d();
        for layer in &mut self.layers {
            layer.base_uniforms.view_proj = vp_arr;
            layer.base_uniforms.inv_proj = inv_arr;
            layer.base_uniforms.eye_time = [sky_eye.x, sky_eye.y, sky_eye.z, time_sec];
            layer.base_uniforms.feather_vp[2] = vp_w.max(1.0);
            layer.base_uniforms.feather_vp[3] = vp_h.max(1.0);
            queue.write_buffer(&layer.uniform_buf, 0, bytemuck::bytes_of(&layer.base_uniforms));
        }
    }
}

fn create_fallback_r32f_depth(device: &wgpu::Device, queue: &wgpu::Queue) -> wgpu::TextureView {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("sky-fx-fallback-depth"),
        size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::R32Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let one = 1.0f32;
    queue.write_texture(
        tex.as_image_copy(),
        bytemuck::bytes_of(&one),
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(4), rows_per_image: Some(1) },
        wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
    );
    tex.create_view(&wgpu::TextureViewDescriptor::default())
}

// ── Ambient Ropes / Cables & Wind (`GpuAmbientRopes`) ────────────────────────────────────

/// Evaluates CS2 `env_wind` base speed + alternating gusts at replay time `seconds`.
#[must_use]
pub fn sample_map_wind(wind: Option<&NativeWind>, seconds: f32) -> f32 {
    let Some(w) = wind else { return 0.0 };
    let [short, long] = w.gust_interval;
    let dur = w.gust_duration;
    let period = (short + long + 2.0 * dur).max(0.01);
    let phase = seconds - (seconds / period).floor() * period;
    let gust_t = if phase < short + dur {
        phase - short
    } else {
        phase - short - dur - long
    };
    let lerp = |a: f32, b: f32, t: f32| a + (b - a) * t;
    let base = lerp(w.min_speed, w.max_speed, 0.5 + 0.5 * (seconds * 0.49).sin());
    if dur <= 0.0 || gust_t <= 0.0 || gust_t >= dur {
        return base;
    }
    let peak = lerp(
        w.gust_speed[0],
        w.gust_speed[1],
        0.5 + 0.5 * ((seconds / period).floor() * 2.39996).sin(),
    );
    let env = (std::f32::consts::PI * gust_t / dur).sin().powi(2);
    lerp(base, peak, env)
}

/// Fits an analytic catenary `(q, offset, scale)` to a rope span in Y-up world coordinates.
#[must_use]
pub fn rope_catenary(horizontal: f32, rise: f32, slack: f32) -> (f32, f32, f32) {
    if horizontal < 0.01 || slack <= 0.0 {
        return (0.0, 0.0, 0.0);
    }
    let chord = horizontal.hypot(rise);
    let arc = chord + horizontal * slack.min(3.0) * 0.014;
    let ratio = ((arc - rise) * (arc + rise)).max(0.0).sqrt() / horizontal;
    let mut lo = 0.0f32;
    let mut hi = 8.0f32;
    for _ in 0..24 {
        let q = f32::midpoint(lo, hi);
        if q.abs() < 1e-6 || q.sinh() / q < ratio {
            lo = q;
        } else {
            hi = q;
        }
    }
    let q = f32::midpoint(lo, hi);
    let offset = (rise / arc.max(1e-5)).clamp(-0.999_99, 0.999_99).atanh();
    let scale = if q > 1e-6 { horizontal / (2.0 * q) } else { 0.0 };
    (q, offset, scale)
}

/// GPU catenary rope/cable ribbon mesh and wind uniforms built from [`NativeAmbient`].
pub struct GpuAmbientRopes {
    pub vertex_buf: wgpu::Buffer,
    pub index_buf: wgpu::Buffer,
    pub index_count: u32,
    pub uniform_buf: wgpu::Buffer,
    pub bind_group: wgpu::BindGroup,
    pub wind: Option<NativeWind>,
    pub wind_dir_world: Vec3,
    pub segment_count: usize,
}

impl std::fmt::Debug for GpuAmbientRopes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GpuAmbientRopes")
            .field("segment_count", &self.segment_count)
            .field("index_count", &self.index_count)
            .finish_non_exhaustive()
    }
}

impl GpuAmbientRopes {
    pub fn upload(
        gpu: &GpuContext,
        pipelines: &MapFullPipelines,
        ambient: &NativeAmbient,
    ) -> Option<Self> {
        if ambient.ropes.is_empty() {
            return None;
        }
        let mut verts = Vec::new();
        let mut indices = Vec::new();

        for (seg_idx, seg) in ambient.ropes.iter().enumerate() {
            let start = source_to_world(seg.start);
            let end = source_to_world(seg.end);
            let span = end - start;
            let len = span.length();
            if len < 0.001 {
                continue;
            }
            let horiz = span.x.hypot(span.z);
            let (cat_q, offset, scale) = rope_catenary(horiz, span.y, seg.slack);
            let subs = usize::from(seg.subdivisions).clamp(1, 64);
            let sway_amp = (len * 0.018).min(8.0);
            let phase_seed = (seg_idx as f32) * 2.399_963_f32;

            let base_vert = verts.len() as u32;
            for step in 0..=subs {
                let frac = step as f32 / subs as f32;
                let pos = start.lerp(end, frac);
                let r_side = (seg.width * 0.5)
                    * (seg.radius_scales[0][0] * (1.0 - frac) + seg.radius_scales[1][0] * frac);
                let r_up = (seg.width * 0.5)
                    * (seg.radius_scales[0][1] * (1.0 - frac) + seg.radius_scales[1][1] * frac);
                let col_r = (seg.node_colors[0][0] * (1.0 - frac) + seg.node_colors[1][0] * frac) * seg.color[0];
                let col_g = (seg.node_colors[0][1] * (1.0 - frac) + seg.node_colors[1][1] * frac) * seg.color[1];
                let col_b = (seg.node_colors[0][2] * (1.0 - frac) + seg.node_colors[1][2] * frac) * seg.color[2];

                for side in [-1.0f32, 1.0f32] {
                    verts.push(RopeVertex {
                        pos: pos.to_array(),
                        span: span.to_array(),
                        curve: [frac, cat_q, offset, scale],
                        cable: [r_side.max(0.1), r_up.max(0.1), sway_amp, phase_seed],
                        color: [col_r, col_g, col_b, side],
                    });
                }
            }
            for step in 0..subs as u32 {
                let i0 = base_vert + step * 2;
                let i1 = i0 + 1;
                let i2 = i0 + 2;
                let i3 = i0 + 3;
                indices.extend_from_slice(&[i0, i2, i1, i1, i2, i3]);
            }
        }

        if indices.is_empty() {
            return None;
        }

        let device = &gpu.device;
        let vertex_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("ambient-ropes-vb"),
            contents: bytemuck::cast_slice(&verts),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let index_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("ambient-ropes-ib"),
            contents: bytemuck::cast_slice(&indices),
            usage: wgpu::BufferUsages::INDEX,
        });
        let uniform_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("ambient-ropes-ubo"),
            contents: bytemuck::bytes_of(&RopeUniforms::zeroed()),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ambient-ropes-bg"),
            layout: &pipelines.rope_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buf.as_entire_binding(),
            }],
        });

        let wind_dir_world = ambient
            .wind
            .map_or(Vec3::X, |w| source_dir_to_world(w.direction));

        Some(Self {
            vertex_buf,
            index_buf,
            index_count: indices.len() as u32,
            uniform_buf,
            bind_group,
            wind: ambient.wind,
            wind_dir_world,
            segment_count: ambient.ropes.len(),
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update(
        &self,
        queue: &wgpu::Queue,
        view_proj: Mat4,
        view: Mat4,
        proj: Mat4,
        eye: Vec3,
        time_sec: f32,
        vp_w: f32,
        vp_h: f32,
        sun_dir: Vec3,
        sun_color: Vec3,
        ambient_color: Vec3,
    ) {
        let speed = sample_map_wind(self.wind.as_ref(), time_sec);
        let u = RopeUniforms {
            view_proj: view_proj.to_cols_array_2d(),
            view: view.to_cols_array_2d(),
            proj: proj.to_cols_array_2d(),
            eye_time: [eye.x, eye.y, eye.z, time_sec],
            wind_dir_spd: [self.wind_dir_world.x, self.wind_dir_world.y, self.wind_dir_world.z, speed],
            sun_dir_vp_w: [sun_dir.x, sun_dir.y, sun_dir.z, vp_w.max(1.0)],
            sun_col_vp_h: [sun_color.x, sun_color.y, sun_color.z, vp_h.max(1.0)],
            ambient_col: [ambient_color.x, ambient_color.y, ambient_color.z, 0.0],
        };
        queue.write_buffer(&self.uniform_buf, 0, bytemuck::bytes_of(&u));
    }
}

// ── Ambient Map Particle Emitters (`GpuAmbientParticles`, 1:1 with 968dc392:mapAmbientEffects.ts) ──

const VPCF_MARKER: &str = "#vpcf1=";
const AMBIENT_MASK_EDGE: u32 = 16;
const AMBIENT_MASK_HEX_LEN: usize = 256;
const AMBIENT_MAX_MASK_LAYERS: usize = 255;
const AMBIENT_MASK_NIBBLE_TO_BYTE: u8 = 17;
const AMBIENT_MAX_CONTROL_POINTS: usize = 64;
const AMBIENT_RAIN_VOLUME_INITIAL: f32 = 64.0;
const AMBIENT_RAIN_VOLUME_LIFE: [f32; 2] = [0.25, 0.5];
const AMBIENT_DRAG_MULTIPLIER: f32 = 8.0;
const AMBIENT_MIN_LIFE: f32 = 0.06;
const AMBIENT_MIN_RADIUS: f32 = 0.035;
const AMBIENT_RAIN_DENSITY_GAIN_CAP: f32 = 3.0;
const AMBIENT_SAND_DENSITY_GAIN_CAP: f32 = 1.7;
const AMBIENT_RAIN_ALPHA_THRESHOLD: f32 = 0.02;
const AMBIENT_MIN_ACTIVE_FRACTION: f32 = 0.005;
const AMBIENT_NOISE_SEED_STRIDE: f32 = 4096.0;
const AMBIENT_ENVELOPE_BASE_PADDING: f32 = 20.0;
const AMBIENT_ENVELOPE_RADIUS_SCALE: f32 = 1.65;
const AMBIENT_ENVELOPE_WIND_SCALE: f32 = 0.4;
const AMBIENT_SEED_JITTER: f32 = 0.85;

/// Ambient particle style IDs matching `particleModes` in `968dc392:mapAmbientEffects.ts`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AmbientParticleStyle {
    Rain = 0,
    Ripple = 1,
    Foam = 2,
    Spray = 3,
    Steam = 4,
    Smoke = 5,
    Dust = 6,
    Sand = 7,
    Leaf = 8,
    Spark = 9,
    Insect = 10,
}

impl AmbientParticleStyle {
    #[inline]
    const fn mode_f32(self) -> f32 {
        (self as u32) as f32
    }

    #[inline]
    const fn profile(self) -> AmbientParticleProfile {
        match self {
            Self::Rain => AmbientParticleProfile {
                limit: 64,
                count: 7,
                extent: [10.0, 4.0, 3.0],
                velocity: [0.0, 0.0, -130.0],
                gravity: [0.0, 0.0, -220.0],
                radius: [0.17, 0.34],
                life: [0.35, 0.6],
                color: [0.72, 0.84, 0.96],
                opacity: 0.25,
                distance: 570.0,
                growth: [1.0, 1.0],
                trail: Some([0.055, 38.0]),
            },
            Self::Ripple => AmbientParticleProfile {
                limit: 12,
                count: 5,
                extent: [12.0, 10.0, 0.0],
                velocity: [0.0, 0.0, 0.0],
                gravity: [0.0, 0.0, 0.0],
                radius: [2.0, 4.0],
                life: [0.4, 0.7],
                color: [0.76, 0.85, 0.92],
                opacity: 0.24,
                distance: 460.0,
                growth: [0.15, 2.6],
                trail: None,
            },
            Self::Foam => AmbientParticleProfile {
                limit: 20,
                count: 14,
                extent: [15.0, 11.0, 0.0],
                velocity: [13.0, 5.0, 0.0],
                gravity: [0.0, 0.0, 0.0],
                radius: [7.0, 11.0],
                life: [0.6, 1.0],
                color: [0.82, 0.89, 0.94],
                opacity: 0.32,
                distance: 850.0,
                growth: [0.65, 1.7],
                trail: None,
            },
            Self::Spray => AmbientParticleProfile {
                limit: 24,
                count: 20,
                extent: [11.0, 12.0, 6.0],
                velocity: [22.0, 7.0, 26.0],
                gravity: [0.0, 0.0, -88.0],
                radius: [1.4, 3.5],
                life: [0.45, 0.85],
                color: [0.81, 0.90, 0.93],
                opacity: 0.49,
                distance: 850.0,
                growth: [1.0, 0.7],
                trail: None,
            },
            Self::Steam => AmbientParticleProfile {
                limit: 16,
                count: 8,
                extent: [5.0, 5.0, 4.0],
                velocity: [0.0, 0.0, 15.0],
                gravity: [0.0, 0.0, 7.0],
                radius: [7.0, 14.0],
                life: [1.7, 2.8],
                color: [0.72, 0.75, 0.77],
                opacity: 0.19,
                distance: 950.0,
                growth: [0.55, 1.8],
                trail: None,
            },
            Self::Smoke => AmbientParticleProfile {
                limit: 14,
                count: 8,
                extent: [7.0, 7.0, 6.0],
                velocity: [4.0, 2.0, 19.0],
                gravity: [0.0, 0.0, 4.0],
                radius: [9.0, 17.0],
                life: [2.8, 4.2],
                color: [0.52, 0.49, 0.46],
                opacity: 0.22,
                distance: 1150.0,
                growth: [0.55, 2.2],
                trail: None,
            },
            Self::Dust => AmbientParticleProfile {
                limit: 32,
                count: 14,
                extent: [42.0, 42.0, 15.0],
                velocity: [4.0, 3.0, -0.5],
                gravity: [0.0, 0.0, 0.0],
                radius: [0.35, 0.75],
                life: [2.8, 5.4],
                color: [0.86, 0.78, 0.61],
                opacity: 0.36,
                distance: 600.0,
                growth: [0.8, 1.0],
                trail: None,
            },
            Self::Sand => AmbientParticleProfile {
                limit: 5,
                count: 5,
                extent: [64.0, 64.0, 16.0],
                velocity: [8.0, 2.0, 0.4],
                gravity: [0.0, 0.0, 0.0],
                radius: [12.0, 30.0],
                life: [3.8, 5.4],
                color: [0.66, 0.54, 0.36],
                opacity: 0.15,
                distance: 1000.0,
                growth: [0.8, 1.6],
                trail: None,
            },
            Self::Leaf => AmbientParticleProfile {
                limit: 16,
                count: 7,
                extent: [19.0, 19.0, 12.0],
                velocity: [7.0, 3.0, -7.0],
                gravity: [0.0, 0.0, -3.0],
                radius: [1.0, 2.3],
                life: [2.0, 3.8],
                color: [0.86, 0.74, 0.49],
                opacity: 0.6,
                distance: 730.0,
                growth: [1.0, 1.0],
                trail: None,
            },
            Self::Spark => AmbientParticleProfile {
                limit: 16,
                count: 7,
                extent: [3.0, 3.0, 3.0],
                velocity: [18.0, 12.0, 36.0],
                gravity: [0.0, 0.0, -80.0],
                radius: [0.28, 1.15],
                life: [0.24, 0.66],
                color: [1.0, 0.64, 0.28],
                opacity: 0.74,
                distance: 810.0,
                growth: [1.0, 0.65],
                trail: Some([0.022, 14.0]),
            },
            Self::Insect => AmbientParticleProfile {
                limit: 8,
                count: 5,
                extent: [18.0, 18.0, 14.0],
                velocity: [2.0, 3.0, 0.0],
                gravity: [0.0, 0.0, 0.0],
                radius: [0.45, 0.95],
                life: [2.4, 4.5],
                color: [0.75, 0.69, 0.46],
                opacity: 0.68,
                distance: 490.0,
                growth: [1.0, 1.0],
                trail: None,
            },
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct AmbientParticleProfile {
    limit: usize,
    count: usize,
    extent: [f32; 3],
    velocity: [f32; 3],
    gravity: [f32; 3],
    radius: [f32; 2],
    life: [f32; 2],
    color: [f32; 3],
    opacity: f32,
    distance: f32,
    growth: [f32; 2],
    trail: Option<[f32; 2]>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "shape", rename_all = "lowercase")]
enum VpcfSpawn {
    Box { bounds: [[f32; 3]; 2] },
    Sphere { radius: [f32; 2], bias: [f32; 3], hemisphere: [f32; 3] },
    Ring { radius: [f32; 2] },
    Snapshot,
}

#[derive(Debug, Clone, Deserialize)]
struct VpcfSnapshotPoint {
    position: [f32; 3],
    color: [f32; 3],
    radius: f32,
}

#[derive(Debug, Clone, Deserialize)]
struct VpcfControlPoint {
    value: [f32; 3],
    #[serde(default)]
    angles: Option<[f32; 3]>,
    #[serde(default)]
    parent: Option<usize>,
}

#[derive(Debug, Clone, Deserialize)]
struct VpcfControlScalar {
    point: usize,
    component: usize,
    #[serde(default)]
    remap: Option<[[f32; 2]; 2]>,
}

#[derive(Debug, Clone, Deserialize)]
struct VpcfNoise {
    output: [f32; 2],
    scale: f32,
    offset: f32,
}

#[derive(Debug, Clone, Deserialize)]
struct VpcfVisibility {
    distance: [f32; 2],
    alpha: [f32; 2],
    radius: [f32; 2],
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct VpcfLayer {
    style: AmbientParticleStyle,
    #[serde(default)]
    texture: Option<String>,
    #[serde(default)]
    spawn: Option<VpcfSpawn>,
    #[serde(default)]
    offset: Option<[[f32; 3]; 2]>,
    #[serde(default)]
    local_offset: bool,
    #[serde(default)]
    radius: Option<[f32; 2]>,
    #[serde(default)]
    radius_scale: Option<[f32; 2]>,
    #[serde(default)]
    color: Option<[[f32; 4]; 2]>,
    #[serde(default)]
    alpha: Option<[f32; 2]>,
    #[serde(default)]
    life: Option<[f32; 2]>,
    #[serde(default)]
    rate: Option<f32>,
    #[serde(default)]
    noise: Option<VpcfNoise>,
    #[serde(default)]
    initial: Option<f32>,
    #[serde(default)]
    max_particles: Option<f32>,
    #[serde(default)]
    velocity: Option<[[f32; 3]; 2]>,
    #[serde(default)]
    gravity: Option<[f32; 3]>,
    #[serde(default)]
    drag: Option<f32>,
    #[serde(default)]
    draw_distance: Option<f32>,
    #[serde(default)]
    visibility: Option<VpcfVisibility>,
    #[serde(default)]
    trail: Option<[f32; 2]>,
    #[serde(default)]
    spawn_control_point: Option<usize>,
    #[serde(default)]
    visibility_control_point: Option<usize>,
    #[serde(default)]
    radius_control: Option<VpcfControlScalar>,
    #[serde(default)]
    alpha_control: Option<VpcfControlScalar>,
    #[serde(default)]
    color_control: Option<usize>,
    #[serde(default)]
    color_scale: Option<[f32; 3]>,
    #[serde(default)]
    additive: bool,
    #[serde(default)]
    secondary: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct VpcfPlayback {
    layers: Vec<VpcfLayer>,
    #[serde(default)]
    snapshot: Option<Vec<VpcfSnapshotPoint>>,
    #[serde(default)]
    masks: Option<HashMap<String, String>>,
    #[serde(default)]
    control_points: Option<HashMap<usize, VpcfControlPoint>>,
}

fn ambient_seed_of(text: &str) -> f64 {
    let mut hash: u32 = 2_166_136_261;
    for unit in text.encode_utf16() {
        hash = (hash ^ u32::from(unit)).wrapping_mul(16_777_619);
    }
    f64::from(hash) / 4_294_967_296.0
}

struct Mulberry32 {
    state: u32,
}

impl Mulberry32 {
    fn from_seed(seed: f64) -> Self {
        let state = (seed * 4_294_967_296.0).floor() as u32;
        Self { state }
    }

    fn next_f32(&mut self) -> f32 {
        self.state = self.state.wrapping_add(0x6d2b_79f5);
        let mut value = self.state;
        value = (value ^ (value >> 15)).wrapping_mul(value | 1);
        value ^= value.wrapping_add((value ^ (value >> 7)).wrapping_mul(value | 0x3d));
        (f64::from(value ^ (value >> 14)) / 4_294_967_296.0) as f32
    }
}

fn ambient_srgb_channel_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn ambient_srgb_to_linear(c: [f32; 3]) -> [f32; 3] {
    [
        ambient_srgb_channel_to_linear(c[0].max(0.0)),
        ambient_srgb_channel_to_linear(c[1].max(0.0)),
        ambient_srgb_channel_to_linear(c[2].max(0.0)),
    ]
}

fn contains_rain_token(name: &str) -> bool {
    let bytes = name.as_bytes();
    let needle = b"rain";
    if bytes.len() < needle.len() {
        return false;
    }
    for i in 0..=bytes.len() - needle.len() {
        if &bytes[i..i + needle.len()] == needle {
            let left_ok = i == 0 || bytes[i - 1] == b'_';
            let right = i + needle.len();
            let right_ok = right < bytes.len() && (bytes[right] == b'_' || bytes[right] == b'.');
            if left_ok && right_ok {
                return true;
            }
        }
    }
    false
}

fn contains_ordered_pair(haystack: &str, first: &str, second: &str) -> bool {
    haystack
        .find(first)
        .is_some_and(|idx| haystack[idx + first.len()..].contains(second))
}

fn fallback_particle_layers(emitter: &NativeParticleEmitter) -> Vec<VpcfLayer> {
    let basename = emitter
        .effect_name
        .rsplit('/')
        .next()
        .unwrap_or(&emitter.effect_name)
        .to_ascii_lowercase();
    let mut style = match emitter.kind {
        NativeParticleKind::Rain => AmbientParticleStyle::Rain,
        NativeParticleKind::Waterfall => AmbientParticleStyle::Spray,
        NativeParticleKind::Steam => AmbientParticleStyle::Steam,
        NativeParticleKind::DustMotes | NativeParticleKind::Other => AmbientParticleStyle::Dust,
        NativeParticleKind::DustFog => AmbientParticleStyle::Sand,
        NativeParticleKind::PaperDevil => AmbientParticleStyle::Leaf,
    };

    if contains_ordered_pair(&basename, "rain", "ground") || basename.contains("ripple") {
        style = AmbientParticleStyle::Ripple;
    } else if basename.contains("water_drip") || contains_rain_token(&basename) {
        style = AmbientParticleStyle::Rain;
    } else if contains_ordered_pair(&basename, "water", "spray") {
        style = AmbientParticleStyle::Spray;
    } else if basename.contains("steam") || basename.contains("mist") {
        style = AmbientParticleStyle::Steam;
    } else if basename.contains("paper")
        || basename.contains("leaf")
        || basename.contains("leaves")
        || basename.contains("petal")
        || basename.contains("confetti")
        || basename.contains("cofetti")
        || basename.contains("tv_monitor_impact")
    {
        style = AmbientParticleStyle::Leaf;
    } else if basename.contains("ember") || basename.contains("spark") {
        style = AmbientParticleStyle::Spark;
    } else if basename.contains("moth")
        || basename.contains("insect")
        || basename.contains("firefl")
        || basename.contains("flies")
    {
        style = AmbientParticleStyle::Insect;
    } else if basename.contains("fog") || basename.contains("sand") || basename.contains("haze") {
        style = AmbientParticleStyle::Sand;
    } else if basename.contains("smoke")
        || emitter.texture.as_deref().is_some_and(|t| t.contains("/smoke"))
    {
        style = AmbientParticleStyle::Smoke;
    }

    let make_layer = |layer_style: AmbientParticleStyle,
                      spawn: Option<VpcfSpawn>,
                      velocity: Option<[[f32; 3]; 2]>,
                      initial: Option<f32>,
                      life: Option<[f32; 2]>| VpcfLayer {
        style: layer_style,
        texture: None,
        spawn,
        offset: None,
        local_offset: false,
        radius: None,
        radius_scale: None,
        color: None,
        alpha: None,
        life,
        rate: None,
        noise: None,
        initial,
        max_particles: None,
        velocity,
        gravity: None,
        drag: None,
        draw_distance: None,
        visibility: None,
        trail: None,
        spawn_control_point: None,
        visibility_control_point: None,
        radius_control: None,
        alpha_control: None,
        color_control: None,
        color_scale: None,
        additive: false,
        secondary: false,
    };

    let spawn = emitter.bounds.map(|bounds| VpcfSpawn::Box { bounds });
    let velocity = emitter.velocity.map(|v| [v, v]);

    if basename == "rain_volume.vpcf" || basename == "rain_volume.vpcf_c" {
        return vec![make_layer(
            style,
            spawn,
            velocity,
            Some(AMBIENT_RAIN_VOLUME_INITIAL),
            Some(AMBIENT_RAIN_VOLUME_LIFE),
        )];
    }

    let main_layer = make_layer(style, spawn, velocity, None, None);
    if emitter.kind == NativeParticleKind::Waterfall {
        vec![
            make_layer(AmbientParticleStyle::Foam, None, None, None, None),
            main_layer,
        ]
    } else {
        vec![main_layer]
    }
}

fn valid_control_scalar(c: &VpcfControlScalar) -> bool {
    c.point < AMBIENT_MAX_CONTROL_POINTS
        && c.component < 3
        && c.remap.is_none_or(|r| {
            r[0][0].is_finite() && r[0][1].is_finite() && r[1][0].is_finite() && r[1][1].is_finite()
        })
}

fn valid_vpcf_layer(layer: &VpcfLayer) -> bool {
    let opt_f = |v: Option<f32>| v.is_none_or(f32::is_finite);
    let opt_r2 = |v: Option<[f32; 2]>| v.is_none_or(|a| a[0].is_finite() && a[1].is_finite());
    let opt_v3 = |v: Option<[f32; 3]>| v.is_none_or(|a| a.iter().all(|x| x.is_finite()));
    let opt_v3p = |v: Option<[[f32; 3]; 2]>| {
        v.is_none_or(|p| p[0].iter().all(|x| x.is_finite()) && p[1].iter().all(|x| x.is_finite()))
    };
    if !(opt_f(layer.rate)
        && opt_f(layer.initial)
        && opt_f(layer.max_particles)
        && opt_f(layer.drag)
        && opt_f(layer.draw_distance))
    {
        return false;
    }
    if !(opt_r2(layer.radius)
        && opt_r2(layer.radius_scale)
        && opt_r2(layer.life)
        && opt_r2(layer.alpha)
        && opt_r2(layer.trail))
    {
        return false;
    }
    if !(opt_v3p(layer.velocity) && opt_v3p(layer.offset) && opt_v3(layer.gravity)) {
        return false;
    }
    if let Some(c) = layer.color
        && !(c[0].iter().all(|x| x.is_finite()) && c[1].iter().all(|x| x.is_finite()))
    {
        return false;
    }
    if let Some(v) = &layer.visibility
        && !(v.distance[0].is_finite()
            && v.distance[1].is_finite()
            && v.alpha[0].is_finite()
            && v.alpha[1].is_finite()
            && v.radius[0].is_finite()
            && v.radius[1].is_finite())
    {
        return false;
    }
    if let Some(n) = &layer.noise
        && !(n.output[0].is_finite()
            && n.output[1].is_finite()
            && n.scale.is_finite()
            && n.offset.is_finite())
    {
        return false;
    }
    if layer.spawn_control_point.is_some_and(|p| p >= AMBIENT_MAX_CONTROL_POINTS)
        || layer.visibility_control_point.is_some_and(|p| p >= AMBIENT_MAX_CONTROL_POINTS)
        || layer.color_control.is_some_and(|p| p >= AMBIENT_MAX_CONTROL_POINTS)
        || layer.radius_control.as_ref().is_some_and(|c| !valid_control_scalar(c))
        || layer.alpha_control.as_ref().is_some_and(|c| !valid_control_scalar(c))
        || !opt_v3(layer.color_scale)
    {
        return false;
    }
    if let Some(spawn) = &layer.spawn {
        match spawn {
            VpcfSpawn::Box { bounds } => {
                if !(bounds[0].iter().all(|x| x.is_finite())
                    && bounds[1].iter().all(|x| x.is_finite()))
                {
                    return false;
                }
            }
            VpcfSpawn::Ring { radius } => {
                if !(radius[0].is_finite() && radius[1].is_finite()) {
                    return false;
                }
            }
            VpcfSpawn::Sphere { radius, bias, hemisphere } => {
                if !(radius[0].is_finite()
                    && radius[1].is_finite()
                    && bias.iter().all(|x| x.is_finite())
                    && hemisphere.iter().all(|x| x.is_finite()))
                {
                    return false;
                }
            }
            VpcfSpawn::Snapshot => {}
        }
    }
    true
}

fn parse_particle_playback(emitter: &NativeParticleEmitter) -> VpcfPlayback {
    if let Some(tex) = emitter.texture.as_deref()
        && let Some(idx) = tex.find(VPCF_MARKER)
        && let Ok(parsed) = serde_json::from_str::<VpcfPlayback>(&tex[idx + VPCF_MARKER.len()..])
        && !parsed.layers.is_empty()
        && parsed.layers.iter().all(valid_vpcf_layer)
        && parsed.control_points.as_ref().is_none_or(|cps| {
            cps.iter().all(|(&k, cp)| {
                k < AMBIENT_MAX_CONTROL_POINTS
                    && cp.value.iter().all(|x| x.is_finite())
                    && cp.angles.is_none_or(|a| a.iter().all(|x| x.is_finite()))
                    && cp.parent.is_none_or(|p| p < AMBIENT_MAX_CONTROL_POINTS)
            })
        })
        && parsed.snapshot.as_ref().is_none_or(|snap| {
            snap.iter().all(|pt| {
                pt.position.iter().all(|x| x.is_finite())
                    && pt.color.iter().all(|x| x.is_finite())
                    && pt.radius.is_finite()
            })
        })
    {
        return parsed;
    }
    VpcfPlayback {
        layers: fallback_particle_layers(emitter),
        snapshot: None,
        masks: None,
        control_points: None,
    }
}

fn is_valid_mask_hex(s: &str) -> bool {
    s.len() == AMBIENT_MASK_HEX_LEN
        && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn sample_range(r: [f32; 2], t: f32) -> f32 {
    r[0] + (r[1] - r[0]) * t
}

fn sample_vec_range(lo: [f32; 3], hi: [f32; 3], next: &mut dyn FnMut() -> f32) -> Vec3 {
    Vec3::new(
        sample_range([lo[0], hi[0]], next()),
        sample_range([lo[1], hi[1]], next()),
        sample_range([lo[2], hi[2]], next()),
    )
}

fn sample_spawn_point(
    spawn: Option<&VpcfSpawn>,
    extent: [f32; 3],
    next: &mut dyn FnMut() -> f32,
) -> Vec3 {
    match spawn {
        Some(VpcfSpawn::Snapshot) => Vec3::ZERO,
        Some(VpcfSpawn::Ring { radius }) => {
            let angle = std::f32::consts::TAU * next();
            let r = sample_range(*radius, next());
            Vec3::new(r * angle.cos(), r * angle.sin(), 0.0)
        }
        Some(VpcfSpawn::Sphere { radius, bias, hemisphere }) => {
            let angle = std::f32::consts::TAU * next();
            let z = 2.0 * next() - 1.0;
            let r = (1.0 - z * z).max(0.0).sqrt();
            let r3 = sample_range([radius[0].powi(3), radius[1].powi(3)], next());
            let rad = r3.cbrt();
            let pt = [r * angle.cos(), r * angle.sin(), z];
            let axis = |i: usize| {
                let c = if hemisphere[i] == 0.0 { pt[i] } else { pt[i].abs() };
                c * rad * bias[i]
            };
            Vec3::new(axis(0), axis(1), axis(2))
        }
        Some(VpcfSpawn::Box { bounds }) => sample_vec_range(bounds[0], bounds[1], next),
        None => sample_vec_range(
            [-extent[0], -extent[1], -extent[2]],
            extent,
            next,
        ),
    }
}

/// CPU-prepared ambient particle instances + 16×16 `R8Unorm` sprite masks built from [`NativeAmbient`].
#[derive(Debug, Clone)]
pub struct AmbientParticleCpuData {
    pub instances: Vec<AmbientParticleInstance>,
    pub mask_bytes: Vec<u8>,
    pub mask_layers: u32,
    pub active_emitter_count: usize,
}

/// Builds deterministic GPU ambient particle instances & sprite masks matching `968dc392:mapAmbientEffects.ts`.
pub fn build_ambient_particle_data(ambient: &NativeAmbient) -> Option<AmbientParticleCpuData> {
    let mask_texels = (AMBIENT_MASK_EDGE * AMBIENT_MASK_EDGE) as usize;
    let mut instances = Vec::new();
    let mut mask_ids: HashMap<String, u32> = HashMap::new();
    let mut mask_bytes: Vec<u8> = vec![255u8; mask_texels];
    let mut active_emitter_count = 0usize;

    let wind_limit = ambient
        .wind
        .map_or(0.0_f32, |w| w.max_speed.max(w.gust_speed[1]));

    for emitter in &ambient.emitters {
        if !emitter.start_active {
            continue;
        }
        active_emitter_count += 1;
        let playback = parse_particle_playback(emitter);
        let seed_key = format!(
            "{}/{},{},{}",
            emitter.effect_name, emitter.position[0], emitter.position[1], emitter.position[2]
        );
        let seed = ambient_seed_of(&seed_key);
        let mut rng = Mulberry32::from_seed(seed);

        let scale = Vec3::from_array(emitter.scale);
        let radius_scale = emitter
            .scale
            .iter()
            .map(|v| v.abs())
            .fold(0.0_f32, f32::max);
        let cp0 = VpcfControlPoint {
            value: emitter.position,
            angles: Some(emitter.angles),
            parent: None,
        };
        let get_cp = |idx: Option<usize>| -> &VpcfControlPoint {
            let i = idx.unwrap_or(0);
            playback
                .control_points
                .as_ref()
                .and_then(|m| m.get(&i))
                .unwrap_or(&cp0)
        };
        let eval_control_scalar = |c: &VpcfControlScalar| -> f32 {
            let val = get_cp(Some(c.point)).value[c.component];
            match c.remap {
                None => val,
                Some([[from, to], [min_v, max_v]]) => {
                    let t = if (from - to).abs() < 1e-12 {
                        if val >= to { 1.0 } else { 0.0 }
                    } else {
                        ((val - from) / (to - from)).clamp(0.0, 1.0)
                    };
                    sample_range([min_v, max_v], t)
                }
            }
        };

        let mut samples: Vec<f32> = Vec::new();
        let mut profile = playback.layers[0].style.profile();

        for layer in &playback.layers {
            if !layer.secondary {
                samples.clear();
                profile = layer.style.profile();
            }
            let mut sample_idx = 0usize;
            let mut random = || -> f32 {
                if sample_idx == samples.len() {
                    samples.push(rng.next_f32());
                }
                let v = samples[sample_idx];
                sample_idx += 1;
                v
            };

            let control = get_cp(layer.spawn_control_point);
            let [pitch, yaw, roll] = control.angles.unwrap_or_else(|| {
                control
                    .parent
                    .and_then(|p| get_cp(Some(p)).angles)
                    .unwrap_or(emitter.angles)
            });
            let rotation = Quat::from_euler(
                EulerRot::ZYX,
                yaw.to_radians(),
                pitch.to_radians(),
                roll.to_radians(),
            );
            let world = Vec3::from_array(control.value);
            let mode = layer.style.mode_f32();

            let mut mask_id = 0u32;
            if let Some(tex_name) = layer.texture.as_deref()
                && let Some(mask_hex) = playback.masks.as_ref().and_then(|m| m.get(tex_name))
                && is_valid_mask_hex(mask_hex)
            {
                if let Some(&existing) = mask_ids.get(mask_hex) {
                    mask_id = existing;
                } else if mask_ids.len() < AMBIENT_MAX_MASK_LAYERS {
                    let next_id = (mask_bytes.len() / mask_texels) as u32;
                    for b in mask_hex.bytes() {
                        let nibble = if b.is_ascii_digit() { b - b'0' } else { b - b'a' + 10 };
                        mask_bytes.push(nibble * AMBIENT_MASK_NIBBLE_TO_BYTE);
                    }
                    mask_ids.insert(mask_hex.clone(), next_id);
                    mask_id = next_id;
                }
            }

            let lives = layer.life.unwrap_or(profile.life);
            let points = if matches!(layer.spawn, Some(VpcfSpawn::Snapshot)) {
                playback.snapshot.as_deref()
            } else {
                None
            };
            let rate = match &layer.noise {
                None => layer.rate,
                Some(n) => Some(n.output[1].max(0.0) + layer.rate.unwrap_or(0.0)),
            };
            if layer.noise.is_some()
                && rate == Some(0.0)
                && layer.initial.is_none_or(|v| v == 0.0)
            {
                continue;
            }
            let expected = match rate {
                None => layer.initial.unwrap_or(profile.count as f32),
                Some(r) => layer
                    .initial
                    .unwrap_or(0.0)
                    .max(r * (lives[0] + lives[1]) * 0.5),
            };
            let max_p = layer
                .max_particles
                .map_or(profile.limit, |v| (v.max(1.0) as usize).min(profile.limit));
            let limit = max_p.max(1);
            let pt_len = points.map_or(0, <[VpcfSnapshotPoint]>::len);
            let count = (expected.round().max(1.0) as usize).max(pt_len).min(limit);

            let gravity_src = layer.gravity.unwrap_or(profile.gravity);
            let gravity_w = source_to_world(gravity_src);
            let base_growth = layer.radius_scale.unwrap_or(profile.growth);
            let control_radius = layer
                .radius_control
                .as_ref()
                .map_or(1.0, |c| eval_control_scalar(c).max(0.0));
            let growth = [base_growth[0] * control_radius, base_growth[1] * control_radius];
            let trail = layer.trail.unwrap_or_else(|| {
                if layer.style == AmbientParticleStyle::Spark && layer.life.is_some() {
                    [0.0, 0.0]
                } else {
                    profile.trail.unwrap_or([0.0, 0.0])
                }
            });
            let velocity_range = layer.velocity.unwrap_or_else(|| {
                if layer.gravity.is_some() {
                    [[0.0; 3], [0.0; 3]]
                } else {
                    [profile.velocity, profile.velocity]
                }
            });
            let distance = layer
                .draw_distance
                .filter(|&d| d != 0.0)
                .unwrap_or(profile.distance)
                .max(1.0);
            let drag = layer.drag.unwrap_or(0.0).max(0.0) * AMBIENT_DRAG_MULTIPLIER;

            let mut placement_tint = emitter.tint;
            if let Some(cs) = layer.color_scale {
                placement_tint[0] *= cs[0];
                placement_tint[1] *= cs[1];
                placement_tint[2] *= cs[2];
            }
            if let Some(cc) = layer.color_control {
                let cv = get_cp(Some(cc)).value;
                placement_tint[0] *= (cv[0] / 255.0).clamp(0.0, 1.0);
                placement_tint[1] *= (cv[1] / 255.0).clamp(0.0, 1.0);
                placement_tint[2] *= (cv[2] / 255.0).clamp(0.0, 1.0);
            }
            let control_alpha = layer
                .alpha_control
                .as_ref()
                .map_or(1.0, |c| eval_control_scalar(c).max(0.0));
            let fade = layer.visibility.as_ref();
            let ratio_sqrt = (expected / count as f32).max(1.0).sqrt();
            let density_gain = match layer.style {
                AmbientParticleStyle::Rain => ratio_sqrt.min(AMBIENT_RAIN_DENSITY_GAIN_CAP),
                AmbientParticleStyle::Sand => ratio_sqrt.min(AMBIENT_SAND_DENSITY_GAIN_CAP),
                _ => 1.0,
            };

            let vis_cp_w = source_to_world(get_cp(layer.visibility_control_point).value);
            let blend_alpha = if layer.additive || layer.style == AmbientParticleStyle::Spark {
                0.0
            } else {
                1.0
            };

            for index in 0..count {
                let point = points.filter(|p| !p.is_empty()).map(|p| &p[index % p.len()]);
                let mut pos_src = match point {
                    Some(pt) => Vec3::from_array(pt.position),
                    None => sample_spawn_point(layer.spawn.as_ref(), profile.extent, &mut random),
                };
                let offset = match layer.offset {
                    Some([lo, hi]) => sample_vec_range(lo, hi, &mut random),
                    None => Vec3::ZERO,
                };
                if layer.local_offset {
                    pos_src += offset;
                }
                pos_src = rotation * (pos_src * scale) + world;
                if !layer.local_offset {
                    pos_src += offset;
                }
                let vel_src =
                    rotation * sample_vec_range(velocity_range[0], velocity_range[1], &mut random);
                let life = sample_range(lives, random()).max(AMBIENT_MIN_LIFE);
                let base_rad = match point {
                    Some(pt) if pt.radius != 0.0 => pt.radius,
                    _ => sample_range(layer.radius.unwrap_or(profile.radius), random()),
                };
                let radius = (base_rad * radius_scale).max(AMBIENT_MIN_RADIUS);

                let mut color = profile.color;
                if let Some([ca, cb]) = layer.color {
                    let m = random();
                    color = [
                        sample_range([ca[0], cb[0]], m),
                        sample_range([ca[1], cb[1]], m),
                        sample_range([ca[2], cb[2]], m),
                    ];
                }
                if let Some(pt) = point {
                    color[0] *= pt.color[0];
                    color[1] *= pt.color[1];
                    color[2] *= pt.color[2];
                }
                color[0] *= placement_tint[0];
                color[1] *= placement_tint[1];
                color[2] *= placement_tint[2];
                let linear_color = ambient_srgb_to_linear(color);

                let alpha = layer
                    .alpha
                    .map_or(profile.opacity, |a| sample_range(a, random()))
                    * control_alpha;
                let max_speed = vel_src.length() + gravity_w.length() * life;
                let max_growth = growth[0].max(growth[1]);
                let max_fade_rad = fade.map_or(1.0_f32, |f| f.radius[0].max(f.radius[1]));
                let padding = max_speed * life
                    + AMBIENT_ENVELOPE_RADIUS_SCALE * radius * max_growth * max_fade_rad
                    + (max_speed * trail[0]).min(trail[1]) * 0.5
                    + AMBIENT_ENVELOPE_WIND_SCALE * wind_limit * life
                    + AMBIENT_ENVELOPE_BASE_PADDING;

                let pos_w = source_to_world(pos_src.to_array());
                let vel_w = source_to_world(vel_src.to_array());
                let variation = (index as f32 + random() * AMBIENT_SEED_JITTER) / count as f32;

                let weighted_alpha = if layer.style == AmbientParticleStyle::Rain
                    && alpha >= AMBIENT_RAIN_ALPHA_THRESHOLD
                {
                    alpha
                } else {
                    alpha * density_gain
                };
                let fraction = if (pt_len > 0 || layer.noise.is_some())
                    && let Some(r) = rate
                {
                    (r * life / count as f32).clamp(AMBIENT_MIN_ACTIVE_FRACTION, 1.0)
                } else {
                    1.0
                };
                let fade_rad = fade.map_or([1.0, 1.0], |f| f.radius);
                let fade_dist = fade.map_or([0.0, 0.0], |f| f.distance);
                let fade_alpha = fade.map_or([1.0, 1.0], |f| f.alpha);
                let emission_noise = match (&layer.noise, rate) {
                    (Some(n), Some(r)) if r != 0.0 => {
                        let base_rate = layer.rate.unwrap_or(0.0);
                        [
                            (n.output[0] + base_rate) / r,
                            (n.output[1] + base_rate) / r,
                            n.scale,
                            n.offset + (seed as f32) * AMBIENT_NOISE_SEED_STRIDE,
                        ]
                    }
                    _ => [0.0; 4],
                };

                instances.push(AmbientParticleInstance {
                    source_mode: [pos_w.x, pos_w.y, pos_w.z, mode],
                    speed_life: [vel_w.x, vel_w.y, vel_w.z, life],
                    gravity_bounds: [gravity_w.x, gravity_w.y, gravity_w.z, padding],
                    shape_seed: [radius, trail[0], trail[1], variation],
                    appearance: [growth[0], growth[1], drag, distance],
                    tint: [
                        linear_color[0],
                        linear_color[1],
                        linear_color[2],
                        weighted_alpha.min(1.0),
                    ],
                    timing_mask: [fraction, mask_id as f32, fade_rad[0], fade_rad[1]],
                    control_point: [vis_cp_w.x, vis_cp_w.y, vis_cp_w.z, blend_alpha],
                    visibility: [fade_dist[0], fade_dist[1], fade_alpha[0], fade_alpha[1]],
                    emission_noise,
                });
            }
        }
    }

    if instances.is_empty() {
        return None;
    }

    let mask_layers = (mask_bytes.len() / mask_texels) as u32;
    Some(AmbientParticleCpuData {
        instances,
        mask_bytes,
        mask_layers,
        active_emitter_count,
    })
}

/// GPU instanced ambient map particle emitters (rain streaks, waterfall foam/spray, rising steam,
/// blowing dust/sand, leaves, sparks, insects) built from [`NativeAmbient::emitters`].
pub struct GpuAmbientParticles {
    pub instance_buf: wgpu::Buffer,
    pub uniform_buf: wgpu::Buffer,
    pub bind_group: wgpu::BindGroup,
    pub wind: Option<NativeWind>,
    pub wind_dir_world: Vec3,
    particle_count: u32,
    emitter_count: usize,
    mask_layer_count: u32,
}

impl std::fmt::Debug for GpuAmbientParticles {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GpuAmbientParticles")
            .field("particle_count", &self.particle_count)
            .field("emitter_count", &self.emitter_count)
            .field("mask_layer_count", &self.mask_layer_count)
            .finish_non_exhaustive()
    }
}

impl GpuAmbientParticles {
    /// Uploads all active ambient particle emitters and sprite mask layers from [`NativeAmbient`].
    pub fn upload(
        gpu: &GpuContext,
        pipelines: &MapFullPipelines,
        ambient: &NativeAmbient,
    ) -> Option<Self> {
        let cpu = build_ambient_particle_data(ambient)?;
        let device = &gpu.device;
        let queue = &gpu.queue;

        let instance_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("ambient-particles-instances-ssbo"),
            contents: bytemuck::cast_slice(&cpu.instances),
            usage: wgpu::BufferUsages::STORAGE,
        });

        let uniform_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("ambient-particles-ubo"),
            contents: bytemuck::bytes_of(&AmbientParticleUniforms::zeroed()),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        let mask_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ambient-particles-masks"),
            size: wgpu::Extent3d {
                width: AMBIENT_MASK_EDGE,
                height: AMBIENT_MASK_EDGE,
                depth_or_array_layers: cpu.mask_layers.max(1),
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: Some(wgpu::TextureViewDimension::D2Array),
        });
        let layer_bytes = (AMBIENT_MASK_EDGE * AMBIENT_MASK_EDGE) as usize;
        for layer in 0..cpu.mask_layers {
            let start = layer as usize * layer_bytes;
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &mask_tex,
                    mip_level: 0,
                    origin: wgpu::Origin3d { x: 0, y: 0, z: layer },
                    aspect: wgpu::TextureAspect::All,
                },
                &cpu.mask_bytes[start..start + layer_bytes],
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(AMBIENT_MASK_EDGE),
                    rows_per_image: Some(AMBIENT_MASK_EDGE),
                },
                wgpu::Extent3d {
                    width: AMBIENT_MASK_EDGE,
                    height: AMBIENT_MASK_EDGE,
                    depth_or_array_layers: 1,
                },
            );
        }
        let mask_view = mask_tex.create_view(&wgpu::TextureViewDescriptor {
            label: Some("ambient-particles-masks-view"),
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        });
        let mask_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("ambient-particles-mask-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });

        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ambient-particles-bg"),
            layout: &pipelines.ambient_particle_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: instance_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&mask_view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(&mask_sampler),
                },
            ],
        });

        let wind_dir_world = ambient
            .wind
            .map_or(Vec3::ZERO, |w| source_dir_to_world(w.direction));

        Some(Self {
            instance_buf,
            uniform_buf,
            bind_group,
            wind: ambient.wind,
            wind_dir_world,
            particle_count: cpu.instances.len() as u32,
            emitter_count: cpu.active_emitter_count,
            mask_layer_count: cpu.mask_layers,
        })
    }

    /// Updates camera matrices, wind gust speed, and transport time for the current frame.
    pub fn update_camera_and_time(
        &self,
        queue: &wgpu::Queue,
        view: Mat4,
        proj: Mat4,
        time_sec: f32,
    ) {
        let safe_time = if time_sec.is_finite() { time_sec } else { 0.0 };
        let wind_speed = sample_map_wind(self.wind.as_ref(), safe_time);
        let u = AmbientParticleUniforms {
            view: view.to_cols_array_2d(),
            proj: proj.to_cols_array_2d(),
            wind_dir_spd: [
                self.wind_dir_world.x,
                self.wind_dir_world.y,
                self.wind_dir_world.z,
                wind_speed,
            ],
            time_pad: [safe_time, 0.0, 0.0, 0.0],
        };
        queue.write_buffer(&self.uniform_buf, 0, bytemuck::bytes_of(&u));
    }

    /// Issues the instanced ambient particle draw into an active HDR render pass.
    pub fn render<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        pipelines: &'a MapFullPipelines,
        samples: u32,
    ) {
        if self.particle_count == 0 {
            return;
        }
        let variant = pipelines.variant(samples);
        pass.set_pipeline(&variant.ambient_particles);
        pass.set_bind_group(3, &self.bind_group, &[]);
        pass.draw(0..6, 0..self.particle_count);
    }

    pub const fn particle_count(&self) -> u32 {
        self.particle_count
    }

    pub const fn emitter_count(&self) -> usize {
        self.emitter_count
    }

    pub const fn mask_layer_count(&self) -> u32 {
        self.mask_layer_count
    }
}

// ── PVS Octree + Frustum + Clip-Plane + Distance-Fade Visibility Culler ──────────────────

#[derive(Debug, Clone, Copy)]
struct WorldAabb {
    min: Vec3,
    max: Vec3,
}

impl WorldAabb {
    fn from_source_bounds(min_src: [f32; 3], max_src: [f32; 3]) -> Self {
        let a = source_to_world(min_src);
        let b = source_to_world(max_src);
        let lo = a.min(b);
        let hi = a.max(b);
        let extent = lo.length().max(hi.length());
        let pad = 0.01 + extent * 1e-6;
        Self {
            min: lo - Vec3::splat(pad),
            max: hi + Vec3::splat(pad),
        }
    }

    fn intersects_frustum(&self, planes: &[Vec4; 6]) -> bool {
        for p in planes {
            let x = if p.x >= 0.0 { self.max.x } else { self.min.x };
            let y = if p.y >= 0.0 { self.max.y } else { self.min.y };
            let z = if p.z >= 0.0 { self.max.z } else { self.min.z };
            if p.x * x + p.y * y + p.z * z + p.w < 0.0 {
                return false;
            }
        }
        true
    }

    fn intersects_clip_plane(&self, plane: [f32; 4]) -> bool {
        let x = if plane[0] >= 0.0 { self.max.x } else { self.min.x };
        let y = if plane[1] >= 0.0 { self.max.y } else { self.min.y };
        let z = if plane[2] >= 0.0 { self.max.z } else { self.min.z };
        plane[0] * x + plane[1] * y + plane[2] * z + plane[3] >= 0.0
    }
}

#[derive(Debug, Clone)]
struct SectionBounds {
    start: u32,
    count: u32,
    bounds: WorldAabb,
}

#[derive(Debug, Clone)]
struct DistanceFade {
    origin_world: Vec3,
    start: f32,
    end: f32,
}

#[derive(Debug, Clone)]
struct BatchCullEntry {
    bounds: WorldAabb,
    total_indices: u32,
    sections: Vec<SectionBounds>,
    visibility_runs: Vec<NativeVisibilityRun>,
    fade: Option<DistanceFade>,
}

/// Per-batch visibility result produced by [`MapVisibilityCuller::cull`].
#[derive(Debug, Clone)]
pub struct BatchVisibilityResult {
    pub visible: bool,
    pub fade_opacity: f32,
    pub used_pvs: bool,
    pub index_ranges: Vec<Range<u32>>,
}

/// Source 2 VXVS octree PVS + frustum + cutaway clip-plane + distance-fade visibility culler.
#[derive(Debug)]
pub struct MapVisibilityCuller {
    visibility: Option<NativeVisibility>,
    entries: Vec<BatchCullEntry>,
    world_bounds: WorldAabb,
    union_row: Vec<u8>,
    last_node: Option<usize>,
    last_bit: Option<usize>,
    cached_row_valid: bool,
    results: Vec<BatchVisibilityResult>,
}

impl MapVisibilityCuller {
    pub fn new(visibility: Option<NativeVisibility>, batches: &[NativeBatch]) -> Self {
        let mut world_min = Vec3::splat(f32::INFINITY);
        let mut world_max = Vec3::splat(f32::NEG_INFINITY);
        let mut entries = Vec::with_capacity(batches.len());

        for batch in batches {
            let mut bmin = Vec3::splat(f32::INFINITY);
            let mut bmax = Vec3::splat(f32::NEG_INFINITY);
            for &pos in &batch.positions {
                let wp = source_to_world(pos);
                bmin = bmin.min(wp);
                bmax = bmax.max(wp);
            }
            if !bmin.is_finite() {
                bmin = Vec3::ZERO;
                bmax = Vec3::ZERO;
            }
            world_min = world_min.min(bmin);
            world_max = world_max.max(bmax);

            let extent = bmin.length().max(bmax.length());
            let pad = 0.01 + extent * 1e-6;
            let bounds = WorldAabb {
                min: bmin - Vec3::splat(pad),
                max: bmax + Vec3::splat(pad),
            };

            let mut start = 0u32;
            let mut sections = Vec::with_capacity(batch.sections.len().max(1));
            for s in &batch.sections {
                let count = s.index_count as u32;
                sections.push(SectionBounds {
                    start,
                    count,
                    bounds: WorldAabb::from_source_bounds(s.min, s.max),
                });
                start += count;
            }
            if sections.is_empty() && !batch.visibility_runs.is_empty() {
                sections.push(SectionBounds {
                    start: 0,
                    count: batch.indices.len() as u32,
                    bounds,
                });
            }

            let fade = batch.distance_fade.map(|df| DistanceFade {
                origin_world: source_to_world([df[0], df[1], df[2]]),
                start: df[3],
                end: df[4],
            });

            entries.push(BatchCullEntry {
                bounds,
                total_indices: batch.indices.len() as u32,
                sections,
                visibility_runs: batch.visibility_runs.clone(),
                fade,
            });
        }

        if !world_min.is_finite() {
            world_min = Vec3::ZERO;
            world_max = Vec3::ZERO;
        }
        let row_bytes = visibility.as_ref().map_or(0, |v| v.row_bytes);
        let results = entries
            .iter()
            .map(|e| BatchVisibilityResult {
                visible: e.total_indices > 0,
                fade_opacity: 1.0,
                used_pvs: false,
                index_ranges: if e.total_indices > 0 {
                    std::iter::once(0..e.total_indices).collect()
                } else {
                    Vec::new()
                },
            })
            .collect();

        Self {
            visibility,
            entries,
            world_bounds: WorldAabb { min: world_min, max: world_max },
            union_row: vec![0u8; row_bytes],
            last_node: None,
            last_bit: None,
            cached_row_valid: false,
            results,
        }
    }

    /// Queries the VXVS octree for the PVS cluster bitset row visible from `source_pos` (Z-up).
    pub fn query_pvs(&mut self, source_pos: [f32; 3]) -> Option<&[u8]> {
        let vis = self.visibility.as_ref()?;
        if vis.nodes.is_empty() || vis.row_bytes == 0 {
            return None;
        }
        let [x, y, z] = source_pos;
        if !(x >= vis.min[0]
            && x <= vis.max[0]
            && y >= vis.min[1]
            && y <= vis.max[1]
            && z >= vis.min[2]
            && z <= vis.max[2])
        {
            return None;
        }

        let mut lo = vis.min;
        let mut hi = vis.max;
        let octant = |lo: &mut [f32; 3], hi: &mut [f32; 3]| -> usize {
            let mut child = 0usize;
            for axis in 0..3 {
                let mid = f32::midpoint(lo[axis], hi[axis]);
                if source_pos[axis] > mid {
                    child |= 1 << axis;
                    lo[axis] = mid;
                } else {
                    hi[axis] = mid;
                }
            }
            child
        };

        let mut node = 0usize;
        let mut first = vis.nodes[0][0];
        while (first & 1) == 0 {
            node = (first >> 1) as usize + octant(&mut lo, &mut hi);
            let n = vis.nodes.get(node)?;
            first = n[0];
        }
        let region_count = (vis.nodes[node][1] & 0xff) as usize;
        if region_count == 0 {
            return None;
        }
        let coarse = octant(&mut lo, &mut hi);
        let fine = octant(&mut lo, &mut hi);
        let bit = (coarse & 1) * 2
            + (coarse & 2) * 4
            + (coarse & 4) * 8
            + (fine & 1)
            + (fine & 2) * 2
            + (fine & 4) * 4;

        if self.last_node == Some(node) && self.last_bit == Some(bit) {
            return self.cached_row_valid.then_some(self.union_row.as_slice());
        }
        self.last_node = Some(node);
        self.last_bit = Some(bit);
        self.union_row.fill(0);
        let mut any_cluster = false;

        let region_start = (first >> 1) as usize;
        for r_idx in region_start..region_start + region_count {
            let Some(&reg) = vis.regions.get(r_idx) else { break };
            let mask_idx = (reg[1] >> 8) as usize;
            let Some(&mask_bits) = vis.masks.get(mask_idx) else { continue };
            if (mask_bits & (1u64 << bit)) == 0 {
                continue;
            }
            let cluster = (reg[0] & 0x7fff) as usize;
            let row_off = cluster * vis.row_bytes;
            let Some(src_row) = vis.rows.get(row_off..row_off + vis.row_bytes) else {
                continue;
            };
            for (dst, &src) in self.union_row.iter_mut().zip(src_row) {
                *dst |= src;
            }
            any_cluster = true;
        }

        self.cached_row_valid = any_cluster;
        any_cluster.then_some(self.union_row.as_slice())
    }

    /// Evaluates visibility for all batches, returning merged contiguous visible index ranges per batch.
    pub fn cull(
        &mut self,
        view_proj: Mat4,
        camera_world: Vec3,
        clip_plane: Option<[f32; 4]>,
    ) -> &[BatchVisibilityResult] {
        let frustum = extract_frustum_planes(view_proj);

        // Disable PVS when cutaway clip plane actively cuts the world (matches `mapSceneVisibility.ts`).
        let cutaway_active = clip_plane.is_some_and(|p| {
            let x = if p[0] < 0.0 { self.world_bounds.max.x } else { self.world_bounds.min.x };
            let y = if p[1] < 0.0 { self.world_bounds.max.y } else { self.world_bounds.min.y };
            let z = if p[2] < 0.0 { self.world_bounds.max.z } else { self.world_bounds.min.z };
            p[0] * x + p[1] * y + p[2] * z + p[3] < 0.0
        });

        let cam_src = [camera_world.x, -camera_world.z, camera_world.y];
        let has_pvs = !cutaway_active && self.query_pvs(cam_src).is_some();
        let pvs_row: Option<&[u8]> = if has_pvs {
            Some(self.union_row.as_slice())
        } else {
            None
        };
        let memberships: &[u16] = self
            .visibility
            .as_ref()
            .map_or(&[], |v| v.memberships.as_slice());

        let box_visible = |b: &WorldAabb| -> bool {
            if !b.intersects_frustum(&frustum) {
                return false;
            }
            clip_plane.is_none_or(|p| b.intersects_clip_plane(p))
        };

        for (entry, out) in self.entries.iter().zip(self.results.iter_mut()) {
            out.index_ranges.clear();
            out.used_pvs = pvs_row.is_some();

            let mut fade_op = 1.0f32;
            if let Some(fade) = &entry.fade {
                let d = fade.origin_world.distance(camera_world);
                fade_op = if d >= fade.end {
                    0.0
                } else if d <= fade.start {
                    1.0
                } else {
                    (fade.end - d) / (fade.end - fade.start).max(1e-4)
                };
            }
            out.fade_opacity = fade_op;

            if fade_op <= 0.0 || entry.total_indices == 0 || !box_visible(&entry.bounds) {
                out.visible = false;
                continue;
            }

            if entry.sections.is_empty() {
                out.visible = true;
                out.index_ranges.push(0..entry.total_indices);
                continue;
            }

            let mut run_idx = 0usize;
            for section in &entry.sections {
                if !box_visible(&section.bounds) {
                    continue;
                }
                let sec_end = section.start + section.count;
                let Some(row) = pvs_row.filter(|_| !entry.visibility_runs.is_empty()) else {
                    append_merged_range(&mut out.index_ranges, section.start, sec_end);
                    continue;
                };

                while entry
                    .visibility_runs
                    .get(run_idx)
                    .is_some_and(|r| r.end_index <= section.start)
                {
                    run_idx += 1;
                }
                let mut cursor = section.start;
                while cursor < sec_end {
                    let Some(run) = entry.visibility_runs.get(run_idx) else {
                        append_merged_range(&mut out.index_ranges, cursor, sec_end);
                        break;
                    };
                    let next = run.end_index.min(sec_end);
                    if in_pvs(row, memberships, run.membership_offset as usize, run.membership_count as usize) {
                        append_merged_range(&mut out.index_ranges, cursor, next);
                    }
                    if next == run.end_index {
                        run_idx += 1;
                    }
                    cursor = next;
                }
            }
            out.visible = !out.index_ranges.is_empty();
        }

        &self.results
    }
}

fn append_merged_range(ranges: &mut Vec<Range<u32>>, start: u32, end: u32) {
    if start >= end {
        return;
    }
    if let Some(last) = ranges.last_mut()
        && last.end == start
    {
        last.end = end;
    } else {
        ranges.push(start..end);
    }
}

fn in_pvs(row: &[u8], memberships: &[u16], start: usize, count: usize) -> bool {
    if count == 0 {
        return true;
    }
    for &cluster in memberships.iter().skip(start).take(count) {
        let c = usize::from(cluster);
        if c == 0 {
            return true;
        }
        if let Some(&byte) = row.get(c >> 3)
            && (byte & (1u8 << (c & 7))) != 0
        {
            return true;
        }
    }
    false
}

/// Extracts 6 normalized inward-facing frustum planes from a wgpu `[0, 1]` depth clip `view_proj`.
#[must_use]
pub fn extract_frustum_planes(view_proj: Mat4) -> [Vec4; 6] {
    let r0 = view_proj.row(0);
    let r1 = view_proj.row(1);
    let r2 = view_proj.row(2);
    let r3 = view_proj.row(3);
    let norm = |p: Vec4| -> Vec4 {
        let len = p.truncate().length();
        if len > 1e-6 { p / len } else { p }
    };
    [
        norm(r3 + r0), // left
        norm(r3 - r0), // right
        norm(r3 + r1), // bottom
        norm(r3 - r1), // top
        norm(r2),      // near (z >= 0 in wgpu)
        norm(r3 - r2), // far  (z <= w)
    ]
}

fn smooth_unit(v: f32) -> f32 {
    let t = v.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn color_matrix_rows(cm: &[f32; 12]) -> [[f32; 4]; 3] {
    [
        [cm[0], cm[1], cm[2], cm[3]],
        [cm[4], cm[5], cm[6], cm[7]],
        [cm[8], cm[9], cm[10], cm[11]],
    ]
}

// ── Headless Vulkan Unit Tests ───────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use vibe_cs_source_assets::{
        NativeAtmosphere, NativeBatchSection, NativeBrdfLut, NativeExposure, NativeFogLayer,
        NativeIblLookupGrid, NativeIblMip, NativeLightCookie, NativeLighting, NativeLocalIbl,
        NativeLocalLight, NativeLocalLightKind, NativeLocalLightShape, NativeReflectionProbe,
        NativeRopeSegment, NativeSkyEffectAddress, NativeSkyEffectBlend, NativeSkyEffectFade,
        NativeSkyEffectLayer, NativeSkyEffectMask, NativeSkyEffectParams, NativeSkyEffects,
        NativeTonemap, NativeVisibility, NativeVisibilityRun, NativeWetWeather, NativeWind,
    };

    use super::*;

    fn synthetic_lighting() -> NativeLighting {
        NativeLighting {
            sun_direction: [0.4, 0.3, 0.86],
            sun_color: [2.2, 2.0, 1.7],
            sun_shadow: None,
            sky_color: [0.4, 0.6, 0.9],
            ground_color: [0.2, 0.18, 0.16],
            exposure: 1.0,
            exposure_params: NativeExposure {
                enabled: true,
                min: 0.25,
                max: 4.0,
                speed_up: 3.0,
                speed_down: 1.5,
                bias_scale: 1.0,
                compensation: 1.0,
                metering: None,
            },
            tonemap: NativeTonemap {
                p: 1.0,
                q: 0.22,
                r: 1.0,
                s: 0.30,
                u: 0.06,
                scale: 2.8,
                white: 11.2,
                gain: 1.08,
            },
            bloom: None,
            color_correction: None,
            local_ibl: Some(NativeLocalIbl {
                slices: 1,
                columns: 1,
                tile_edge: 8,
                mips: vec![
                    NativeIblMip { width: 8, height: 8, tile_edge: 8, data: vec![0u8; 8 * 8 * 4] },
                    NativeIblMip { width: 4, height: 4, tile_edge: 4, data: vec![0u8; 4 * 4 * 4] },
                ],
                probes: vec![NativeReflectionProbe {
                    slice: 0,
                    origin: [0.0, 0.0, 64.0],
                    rows: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                    mins: [-256.0, -256.0, -128.0],
                    maxs: [256.0, 256.0, 128.0],
                    projection_mins: [-256.0, -256.0, -128.0],
                    projection_maxs: [256.0, 256.0, 128.0],
                    edge_fade: [16.0, 16.0, 16.0],
                    priority: 0,
                    normalization: Some([0.0, 0.0, 0.1, 0.5]),
                }],
                lookup_grid: NativeIblLookupGrid {
                    origin: [-512.0, -512.0, -256.0],
                    cell_size: 256.0,
                    dimensions: [4, 4, 2],
                    cells: vec![[0, 1]; 4 * 4 * 2],
                    probe_indices: vec![0],
                },
                environment_brdf: Some(NativeBrdfLut {
                    edge: 4,
                    data: vec![0u8; 4 * 4 * 4],
                }),
            }),
            environment_brdf: None,
            baked_local_lights: vec![
                NativeLocalLight {
                    kind: NativeLocalLightKind::Barn,
                    position: [0.0, 0.0, 128.0],
                    direction: [0.0, 0.0, -1.0],
                    right: [1.0, 0.0, 0.0],
                    up: [0.0, 1.0, 0.0],
                    color: [1.5, 1.2, 0.9],
                    lumens: Some(1200.0),
                    range: 512.0,
                    falloff: [0.0, 0.0, 1.0],
                    shape_size: NativeLocalLightShape {
                        width: 64.0,
                        height: 64.0,
                        inverse_near: 0.02,
                        shear: [0.0, 0.0],
                        soft_x: 0.2,
                        soft_y: 0.2,
                        skirt: 0.25,
                        skirt_near: 0.1,
                        roundness: 0.5,
                        inner_angle: 30.0,
                        outer_angle: 60.0,
                        angle_segment_half_length: 0.0,
                    },
                    baked_shadow_index: None,
                    min_roughness: 0.08,
                    distance_fade: Some([2000.0, 3000.0]),
                    priority: Some(1),
                    render_diffuse: true,
                    render_specular: true,
                    illumination: Some([
                        [1.0 / 512.0, 0.0, 0.0, 0.0],
                        [0.0, 1.0 / 512.0, 0.0, 0.0],
                        [0.0, 0.0, 1.0 / 512.0, 0.0],
                    ]),
                    cookie: Some("test-cookie".to_owned()),
                    cookie_texture: Some(NativeLightCookie {
                        width: 4,
                        height: 4,
                        rgba8: vec![255u8; 4 * 4 * 4],
                    }),
                },
                NativeLocalLight {
                    kind: NativeLocalLightKind::Omni,
                    position: [128.0, 0.0, 64.0],
                    direction: [0.0, 0.0, -1.0],
                    right: [1.0, 0.0, 0.0],
                    up: [0.0, 1.0, 0.0],
                    color: [0.6, 0.9, 1.4],
                    lumens: Some(800.0),
                    range: 256.0,
                    falloff: [1.0, 0.0, 0.01],
                    shape_size: NativeLocalLightShape {
                        width: 8.0,
                        height: 8.0,
                        inverse_near: 0.0,
                        shear: [0.0, 0.0],
                        soft_x: 0.0,
                        soft_y: 0.0,
                        skirt: 0.2,
                        skirt_near: 0.0,
                        roundness: 0.0,
                        inner_angle: 180.0,
                        outer_angle: 180.0,
                        angle_segment_half_length: 0.0,
                    },
                    baked_shadow_index: Some(1),
                    min_roughness: 0.05,
                    distance_fade: None,
                    priority: None,
                    render_diffuse: true,
                    render_specular: true,
                    illumination: None,
                    cookie: None,
                    cookie_texture: None,
                },
            ],
            fog: NativeAtmosphere {
                gradient: Some(NativeFogLayer {
                    enabled: true,
                    start: 200.0,
                    end: 4000.0,
                    max_opacity: 0.65,
                    color: [0.45, 0.55, 0.7],
                    height: Some([-100.0, 800.0, 1.5]),
                    exponent: 1.2,
                    lod: 0.0,
                }),
                cubemap: None,
                fog_backdrop: None,
            },
            wet_weather: Some(NativeWetWeather {
                coverage: 0.6,
                drying: 0.1,
                rain: 0.5,
                ripples: 0.8,
                direction: 45.0,
            }),
            lightmap: None,
            has_light_probes: false,
            actor_probes: None,
        }
    }

    #[test]
    fn map_full_pipelines_ibl_local_lights_sky_effects_and_ropes_compile_and_draw_on_vulkan() {
        let gpu = GpuContext::new(None).expect("gpu context");
        let shadow_bgl = crate::shadows_gpu::create_shadow_sample_bgl(&gpu.device);
        let mut pipelines = MapFullPipelines::new(&gpu, &shadow_bgl);
        pipelines.ensure_variant(&gpu, 1);
        let variant = pipelines.variant(1);

        let lighting_data = synthetic_lighting();
        let mut gpu_lighting = GpuMapLighting::upload_parts(&gpu, &pipelines, &lighting_data, None, None);
        assert!(gpu_lighting.has_local_ibl);
        assert!(gpu_lighting.has_brdf_lut);
        assert_eq!(gpu_lighting.probe_count, 1);
        assert_eq!(gpu_lighting.total_local_lights, 2);

        let proj = crate::camera::perspective_rh(65.0_f32.to_radians(), 16.0 / 9.0, 2.0, 10_000.0);
        let view = crate::camera::look_at_rh(Vec3::new(0.0, 80.0, 260.0), Vec3::new(0.0, 32.0, 0.0), Vec3::Y);
        let view_proj = proj * view;
        let active = gpu_lighting.update_local_lights(&gpu.queue, Vec3::new(0.0, 80.0, 260.0), view_proj);
        assert_eq!(active, 2);

        // Ambient ropes test
        let ambient = NativeAmbient {
            emitters: Vec::new(),
            ropes: vec![NativeRopeSegment {
                start: [-64.0, 0.0, 96.0],
                end: [64.0, 0.0, 96.0],
                slack: 0.8,
                width: 2.0,
                radius_scales: [[1.0, 1.0], [1.0, 1.0]],
                color: [0.15, 0.15, 0.15],
                node_colors: [[1.0; 3], [1.0; 3]],
                material: None,
                subdivisions: 8,
            }],
            wind: Some(NativeWind {
                direction: [1.0, 0.0, 0.0],
                min_speed: 10.0,
                max_speed: 35.0,
                gust_interval: [2.0, 5.0],
                gust_speed: [45.0, 75.0],
                gust_duration: 1.5,
            }),
        };
        let ropes = GpuAmbientRopes::upload(&gpu, &pipelines, &ambient).expect("ropes uploaded");
        ropes.update(
            &gpu.queue,
            view_proj,
            view,
            proj,
            Vec3::new(0.0, 80.0, 260.0),
            1.25,
            128.0,
            128.0,
            Vec3::Y,
            Vec3::ONE,
            Vec3::splat(0.3),
        );

        // Sky effects test
        let empty_scene = NativeMapScene {
            textures: Vec::new(),
            foliage_volumes: Vec::new(),
            materials: Vec::new(),
            batches: Vec::new(),
            visibility: None,
            dynamic_props: Vec::new(),
            lighting: lighting_data,
            sky: None,
            backdrop: None,
            ambient,
            report: vibe_cs_source_assets::MapSceneReport::default(),
        };
        let sky_fx_src = NativeSkyEffects {
            layers: vec![NativeSkyEffectLayer {
                material: "test_cloud".to_owned(),
                positions: vec![[-100.0, 0.0, 200.0], [100.0, 0.0, 200.0], [0.0, 100.0, 200.0]],
                normals: vec![[0.0, 0.0, -1.0]; 3],
                uvs: vec![[0.0, 0.0], [1.0, 0.0], [0.5, 1.0]],
                tints: vec![[255, 255, 255, 200]; 3],
                indices: vec![0, 1, 2],
                render_order: 1,
                params: NativeSkyEffectParams {
                    color_texture: None,
                    masks: [NativeSkyEffectMask { texture: None, pan_speed: [0.01, 0.0], scale: [1.0, 1.0] }; 3],
                    tint_mask: None,
                    address: [NativeSkyEffectAddress::Repeat, NativeSkyEffectAddress::Clamp],
                    color_scroll: [0.02, 0.0],
                    color_boost: 1.2,
                    color_tint: [1.0, 0.95, 0.9],
                    opacity_scale: 0.7,
                    fresnel: NativeSkyEffectFade { min: 0.2, max: 1.0, falloff: 1.0 },
                    fresnel_exponent: 2.0,
                    fade: NativeSkyEffectFade { min: 0.0, max: 1.0, falloff: 1.0 },
                    fade_distance: 2000.0,
                    fog_enabled: true,
                    blend: NativeSkyEffectBlend::Translucent,
                    two_sided: true,
                    flip_backface_normals: true,
                    depth_test: true,
                    depth_feather: None,
                },
            }],
        };
        let mut sky_fx = GpuSkyEffects::upload(
            &gpu,
            &pipelines,
            &empty_scene,
            &sky_fx_src,
            Some(&empty_scene.lighting.fog),
            16.0,
        );
        sky_fx.update_camera(&gpu.queue, view_proj, proj.inverse(), Vec3::ZERO, 1.0, 128.0, 128.0);
        assert_eq!(sky_fx.layers.len(), 1);

        // Execute a real Vulkan render pass drawing sky effect + ropes into 128x128 HDR + Depth!
        let hdr_tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("map-test-hdr"),
            size: wgpu::Extent3d { width: 128, height: 128, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: HDR_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let depth_tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("map-test-depth"),
            size: wgpu::Extent3d { width: 128, height: 128, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let hdr_view = hdr_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let depth_view = depth_tex.create_view(&wgpu::TextureViewDescriptor::default());

        // Also build a full map material + frame bind group and draw with `map_full.wgsl`!
        let fb = upload_fallback_textures(&gpu.device, &gpu.queue);
        let samp_rep = gpu.device.create_sampler(&wgpu::SamplerDescriptor::default());
        let samp_cl = gpu.device.create_sampler(&wgpu::SamplerDescriptor::default());
        let frame_u = FullFrameUniforms {
            view_proj: view_proj.to_cols_array_2d(),
            view: view.to_cols_array_2d(),
            proj: proj.to_cols_array_2d(),
            eye_pos: [0.0, 80.0, 260.0, 1.0],
            sun_dir: [0.4, 0.86, -0.3, 0.0],
            sun_color: [2.2, 2.0, 1.7, 0.0],
            sky_color: [0.4, 0.6, 0.9, 0.0],
            ground_color: [0.2, 0.18, 0.16, 0.0],
            clip_plane: [0.0, -1.0, 0.0, 1e9],
            render_params: [2.0, 1.0, 0.0, 4.0],
            shadow_mask: [1.0, 0.0, 0.0, 0.0],
            backdrop_intensity: [1.0, 1.0, 1.0, 0.0],
            opaque_info: [128.0, 128.0, 2.0, 10_000.0],
            opaque_flags: [0.0, 15.0, 1.0, 0.0],
            wind_dir_extra: [0.0, 0.0, 0.0, 0.0],
        };
        let frame_buf = gpu.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("test-full-frame-ubo"),
            contents: bytemuck::bytes_of(&frame_u),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let frame_bg = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("test-full-frame-bg"),
            layout: &pipelines.frame_bgl,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: frame_buf.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&fb.black_view) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&fb.flat_normal_view) },
                wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(&fb.black_view) },
                wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::TextureView(&fb.cube_view) },
                wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::TextureView(&fb.black_view) },
                wgpu::BindGroupEntry { binding: 6, resource: wgpu::BindingResource::TextureView(&fb.white_view) },
                wgpu::BindGroupEntry { binding: 7, resource: wgpu::BindingResource::Sampler(&samp_rep) },
                wgpu::BindGroupEntry { binding: 8, resource: wgpu::BindingResource::Sampler(&samp_cl) },
            ],
        });
        let test_mat = NativeMaterial {
            shader: "csgo_complex".to_owned(),
            texture: None,
            tint: [0.8, 0.75, 0.7],
            model_tint_amount: 0.0,
            tint_mask: None,
            normal0: None,
            normal1: None,
            normal1_uv: None,
            normal2: None,
            ao0: None,
            ao1: None,
            ao2: None,
            surface_layers: Vec::new(),
            environment_ao: Vec::new(),
            alpha: NativeAlphaMode::Opaque,
            alpha_cutoff: 0.5,
            alpha_cutoffs: Vec::new(),
            alpha_edge_strength: None,
            opacity: 1.0,
            two_sided: false,
            dont_flip_backface_normals: false,
            no_shadow_cast: false,
            uv_scale: [1.0, 1.0],
            uv_offset: [0.0, 0.0],
            unlit: false,
            is_water: false,
            metalness: 0.1,
            metalness_texture: None,
            reflectance: 0.04,
            blend: None,
            blend_mask: None,
            blend_color_overlay: None,
            two_texture: None,
            scroll: [0.0, 0.0],
            animation: None,
            water: None,
            glass: None,
            parallax: None,
            details: Vec::new(),
            self_illum: None,
            foliage: None,
            transmissive: None,
            wetness: None,
        };
        let test_batch = NativeBatch {
            material: 0,
            overlay: false,
            order: 0,
            distance_fade: None,
            positions: vec![[-32.0, 0.0, 0.0], [32.0, 0.0, 0.0], [0.0, 0.0, 48.0]],
            normals: vec![[0.0, -1.0, 0.0]; 3],
            uvs: vec![[0.0, 0.0], [1.0, 0.0], [0.5, 1.0]],
            uvs2: Vec::new(),
            lightmap_uvs: Vec::new(),
            tints: Vec::new(),
            vlight: Vec::new(),
            paint: Vec::new(),
            colors: Vec::new(),
            indices: vec![0, 1, 2],
            sections: Vec::new(),
            visibility_runs: Vec::new(),
            has_lightmap: false,
            has_vertex_light: false,
        };
        let mut tex_cache = HashMap::new();
        let mut vol_cache = HashMap::new();
        let gpu_mat = GpuMapMaterialExtended::upload(
            &gpu,
            &pipelines,
            &empty_scene,
            &test_batch,
            &test_mat,
            Mat4::IDENTITY,
            false,
            false,
            &mut tex_cache,
            &mut vol_cache,
        );
        let map_verts = [
            MapVertex { pos: [-32.0, 0.0, 0.0], normal: [0.0, 0.0, 1.0], uv: [0.0, 0.0], uv2: [0.0; 2], lm_uv: [0.0; 2], tint: [255; 4], vlight: [128; 4], paint: [0; 4], vcolor: [255; 4] },
            MapVertex { pos: [32.0, 0.0, 0.0], normal: [0.0, 0.0, 1.0], uv: [1.0, 0.0], uv2: [0.0; 2], lm_uv: [0.0; 2], tint: [255; 4], vlight: [128; 4], paint: [0; 4], vcolor: [255; 4] },
            MapVertex { pos: [0.0, 48.0, 0.0], normal: [0.0, 0.0, 1.0], uv: [0.5, 1.0], uv2: [0.0; 2], lm_uv: [0.0; 2], tint: [255; 4], vlight: [128; 4], paint: [0; 4], vcolor: [255; 4] },
        ];
        let map_vb = gpu.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("test-map-vb"),
            contents: bytemuck::cast_slice(&map_verts),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let map_ib = gpu.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("test-map-ib"),
            contents: bytemuck::cast_slice(&[0u32, 1, 2]),
            usage: wgpu::BufferUsages::INDEX,
        });

        let shadows = crate::shadows_gpu::ShadowSystem::new(
            &gpu,
            &pipelines.material_bgl,
            &pipelines.material_bgl,
        );
        let mut enc = gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("map-lighting-smoke-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &hdr_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&variant.opaque_front);
            pass.set_bind_group(0, &frame_bg, &[]);
            pass.set_bind_group(1, &gpu_mat.bind_group, &[]);
            pass.set_bind_group(2, &gpu_lighting.lighting_bg, &[]);
            pass.set_bind_group(3, shadows.bind_group(), &[]);
            pass.set_vertex_buffer(0, map_vb.slice(..));
            pass.set_index_buffer(map_ib.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..3, 0, 0..1);

            pass.set_pipeline(&variant.sky_effect_translucent);
            let l0 = &sky_fx.layers[0];
            pass.set_bind_group(1, &l0.bind_group, &[]);
            pass.set_vertex_buffer(0, l0.vertex_buf.slice(..));
            pass.set_index_buffer(l0.index_buf.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..l0.index_count, 0, 0..1);

            pass.set_pipeline(&variant.ambient_ropes);
            pass.set_bind_group(2, &ropes.bind_group, &[]);
            pass.set_vertex_buffer(0, ropes.vertex_buf.slice(..));
            pass.set_index_buffer(ropes.index_buf.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..ropes.index_count, 0, 0..1);
        }
        gpu.queue.submit(Some(enc.finish()));
        let _ = gpu.device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        });
    }

    #[test]
    fn visibility_culler_executes_vxvs_pvs_frustum_and_distance_fade() {
        // Synthetic single-leaf VXVS octree covering [-512, 512]^3 with cluster 1 visible to cluster 1 (not cluster 2).
        let vis = NativeVisibility {
            min: [-512.0, -512.0, -512.0],
            max: [512.0, 512.0, 512.0],
            grid_size: 256.0,
            cluster_count: 3,
            row_bytes: 1,
            row_count: 3,
            sky_cluster: 0,
            sun_cluster: 0,
            // Single leaf node (bit 0 = 1, region start = 0), 1 region
            nodes: vec![[1, 1]],
            // Region 0: cluster 1, mask index 0
            regions: vec![[1, 0]],
            // Mask 0: all 64 fine sub-cells active
            masks: vec![u64::MAX],
            // Row 0 = 0b001, Row 1 = 0b010 (cluster 1 sees only cluster 1), Row 2 = 0b100
            rows: vec![0b001, 0b010, 0b100],
            enclosed_lists: Vec::new(),
            enclosed_clusters: Vec::new(),
            // Membership arena: [cluster 1, cluster 2]
            memberships: vec![1, 2],
        };

        let batch = NativeBatch {
            material: 0,
            overlay: false,
            order: 0,
            distance_fade: Some([0.0, 0.0, 0.0, 100.0, 300.0]),
            positions: vec![
                [-10.0, 0.0, 0.0],
                [10.0, 0.0, 0.0],
                [0.0, 10.0, 0.0],
                [-10.0, 0.0, 20.0],
                [10.0, 0.0, 20.0],
                [0.0, 10.0, 20.0],
            ],
            normals: vec![[0.0, 0.0, 1.0]; 6],
            uvs: vec![[0.0, 0.0]; 6],
            uvs2: Vec::new(),
            lightmap_uvs: Vec::new(),
            tints: Vec::new(),
            vlight: Vec::new(),
            paint: Vec::new(),
            colors: Vec::new(),
            indices: vec![0, 1, 2, 3, 4, 5],
            sections: vec![NativeBatchSection {
                index_count: 6,
                min: [-20.0, -20.0, -20.0],
                max: [20.0, 20.0, 40.0],
            }],
            visibility_runs: vec![
                // Triangles 0..3 belong to cluster 1 (visible)
                NativeVisibilityRun { end_index: 3, membership_offset: 0, membership_count: 1 },
                // Triangles 3..6 belong to cluster 2 (occluded by PVS!)
                NativeVisibilityRun { end_index: 6, membership_offset: 1, membership_count: 1 },
            ],
            has_lightmap: false,
            has_vertex_light: false,
        };

        let mut culler = MapVisibilityCuller::new(Some(vis), &[batch]);
        let eye = Vec3::new(0.0, 0.0, 200.0); // distance 200 -> 50% distance fade!
        let proj = crate::camera::perspective_rh(60.0_f32.to_radians(), 16.0 / 9.0, 1.0, 5000.0);
        let view = crate::camera::look_at_rh(eye, Vec3::ZERO, Vec3::Y);
        let res = culler.cull(proj * view, eye, None);
        assert_eq!(res.len(), 1);
        assert!(res[0].visible);
        assert!(res[0].used_pvs);
        assert!((res[0].fade_opacity - 0.5).abs() < 1e-3, "fade={}", res[0].fade_opacity);
        // Only run 0 (0..3) survives PVS; run 1 (3..6) is culled!
        assert_eq!(res[0].index_ranges, vec![0..3]);

        // Looking away -> frustum culled!
        let view_away = crate::camera::look_at_rh(eye, Vec3::new(0.0, 0.0, 500.0), Vec3::Y);
        let res_away = culler.cull(proj * view_away, eye, None);
        assert!(!res_away[0].visible);
    }

    #[test]
    fn ambient_particles_and_flow_water_compile_and_draw_on_vulkan() {
        let gpu = GpuContext::new(None).expect("headless Vulkan GPU context");
        let shadow_bgl = crate::shadows_gpu::create_shadow_sample_bgl(&gpu.device);
        let mut pipelines = MapFullPipelines::new(&gpu, &shadow_bgl);
        pipelines.ensure_variant(&gpu, 1);

        // 1. Build NativeAmbient with rain streaks, waterfall (foam+spray), rising steam, blowing sand,
        //    and a `#vpcf1=` JSON emitter with an embedded 16x16 hex sprite mask!
        let mask_hex = "f".repeat(256);
        let vpcf_tex = format!(
            "particles/custom.vtex#vpcf1={{\"layers\":[{{\"style\":\"spark\",\"texture\":\"spark_mask\",\"initial\":6,\"additive\":true,\"radius\":[1.5,2.5],\"life\":[0.4,0.8]}}],\"masks\":{{\"spark_mask\":\"{mask_hex}\"}}}}"
        );
        let ambient = NativeAmbient {
            emitters: vec![
                NativeParticleEmitter {
                    position: [0.0, 0.0, 80.0],
                    angles: [0.0, 0.0, 0.0],
                    effect_name: "particles/ambient_fx/rain_volume.vpcf".to_string(),
                    kind: NativeParticleKind::Rain,
                    bounds: Some([[-40.0, -40.0, -20.0], [40.0, 40.0, 20.0]]),
                    scale: [1.0, 1.0, 1.0],
                    tint: [1.0, 1.0, 1.0],
                    start_active: true,
                    velocity: None,
                    texture: None,
                    snapshot: None,
                },
                NativeParticleEmitter {
                    position: [20.0, 0.0, 20.0],
                    angles: [0.0, 45.0, 0.0],
                    effect_name: "particles/ambient_fx/waterfall_base.vpcf".to_string(),
                    kind: NativeParticleKind::Waterfall,
                    bounds: None,
                    scale: [1.0, 1.0, 1.0],
                    tint: [0.9, 0.95, 1.0],
                    start_active: true,
                    velocity: None,
                    texture: None,
                    snapshot: None,
                },
                NativeParticleEmitter {
                    position: [-15.0, 10.0, 15.0],
                    angles: [0.0, 0.0, 0.0],
                    effect_name: "particles/ambient_fx/vent_steam.vpcf".to_string(),
                    kind: NativeParticleKind::Steam,
                    bounds: None,
                    scale: [1.0, 1.0, 1.0],
                    tint: [1.0, 1.0, 1.0],
                    start_active: true,
                    velocity: None,
                    texture: None,
                    snapshot: None,
                },
                NativeParticleEmitter {
                    position: [0.0, -10.0, 25.0],
                    angles: [0.0, 0.0, 0.0],
                    effect_name: "particles/ambient_fx/desert_sand.vpcf".to_string(),
                    kind: NativeParticleKind::DustFog,
                    bounds: None,
                    scale: [1.0, 1.0, 1.0],
                    tint: [1.0, 0.92, 0.8],
                    start_active: true,
                    velocity: None,
                    texture: None,
                    snapshot: None,
                },
                NativeParticleEmitter {
                    position: [5.0, 5.0, 30.0],
                    angles: [0.0, 0.0, 0.0],
                    effect_name: "particles/ambient_fx/custom_sparks.vpcf".to_string(),
                    kind: NativeParticleKind::Other,
                    bounds: None,
                    scale: [1.0, 1.0, 1.0],
                    tint: [1.0, 0.8, 0.4],
                    start_active: true,
                    velocity: None,
                    texture: Some(vpcf_tex),
                    snapshot: None,
                },
                // Inactive emitter must be skipped!
                NativeParticleEmitter {
                    position: [0.0, 0.0, 0.0],
                    angles: [0.0, 0.0, 0.0],
                    effect_name: "particles/ambient_fx/disabled.vpcf".to_string(),
                    kind: NativeParticleKind::Steam,
                    bounds: None,
                    scale: [1.0, 1.0, 1.0],
                    tint: [1.0, 1.0, 1.0],
                    start_active: false,
                    velocity: None,
                    texture: None,
                    snapshot: None,
                },
            ],
            ropes: Vec::new(),
            wind: Some(NativeWind {
                direction: [1.0, 0.0, 0.0],
                min_speed: 12.0,
                max_speed: 28.0,
                gust_interval: [3.0, 6.0],
                gust_speed: [35.0, 60.0],
                gust_duration: 1.5,
            }),
        };

        let particles =
            GpuAmbientParticles::upload(&gpu, &pipelines, &ambient).expect("particles uploaded");
        assert_eq!(particles.emitter_count(), 5);
        // rain_volume (64) + waterfall foam (14) + spray (20) + steam (8) + sand (5) + custom sparks (6) = 117
        assert_eq!(particles.particle_count(), 117);
        // Layer 0 (default white) + Layer 1 (custom spark_mask)
        assert_eq!(particles.mask_layer_count(), 2);

        // Execute real Vulkan instanced draw of `GpuAmbientParticles` into an HDR target!
        let (w, h) = (64u32, 64u32);
        let hdr_tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ambient-particles-test-hdr"),
            size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: HDR_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let depth_tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ambient-particles-test-depth"),
            size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let hdr_view = hdr_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let depth_view = depth_tex.create_view(&wgpu::TextureViewDescriptor::default());

        let eye = Vec3::new(0.0, 40.0, 140.0);
        let view = crate::camera::look_at_rh(eye, Vec3::new(0.0, 30.0, 0.0), Vec3::Y);
        let proj = crate::camera::perspective_rh(65.0_f32.to_radians(), 1.0, 1.0, 4000.0);
        particles.update_camera_and_time(&gpu.queue, view, proj, 1.25);

        let scope = gpu.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let mut enc = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("ambient-particles-test-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &hdr_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            particles.render(&mut pass, &pipelines, 1);
        }
        gpu.queue.submit(Some(enc.finish()));
        let _ = gpu.device.poll(wgpu::PollType::wait_indefinitely());
        let val_err = crate::gpu::pollster_block_on(scope.pop());
        assert!(val_err.is_none(), "ambient particle Vulkan validation error: {val_err:?}");

        // 2. Verify flow-water `csgo_water` material uniform packing & WGSL constants.
        let flow_shader = include_str!("shaders/map_full.wgsl");
        assert!(flow_shader.contains("0.02231119"), "missing WATER_CONFIG.flow reflectionNormalMix");
        assert!(flow_shader.contains("0.9949874"), "missing WATER_CONFIG.flow reflectionRoughness");
        assert!(flow_shader.contains("water_depth - 0.05") && flow_shader.contains("* 20.0"));
        assert!(flow_shader.contains("water_depth * 3.5"));

        let flow_mat = NativeMaterial {
            shader: "csgo_water".to_owned(),
            texture: None,
            tint: [1.0; 3],
            model_tint_amount: 0.0,
            tint_mask: None,
            normal0: None,
            normal1: None,
            normal1_uv: None,
            normal2: None,
            ao0: None,
            ao1: None,
            ao2: None,
            surface_layers: Vec::new(),
            environment_ao: Vec::new(),
            alpha: NativeAlphaMode::Blend,
            alpha_cutoff: 0.5,
            alpha_cutoffs: Vec::new(),
            alpha_edge_strength: None,
            opacity: 1.0,
            two_sided: true,
            dont_flip_backface_normals: false,
            no_shadow_cast: true,
            uv_scale: [1.0, 1.0],
            uv_offset: [0.0, 0.0],
            unlit: false,
            is_water: true,
            metalness: 0.0,
            metalness_texture: None,
            reflectance: 0.04,
            blend: None,
            blend_mask: None,
            blend_color_overlay: None,
            two_texture: None,
            scroll: [0.0, 0.0],
            animation: None,
            water: Some(vibe_cs_source_assets::NativeWater {
                waves: 0,
                shader: NativeWaterShader::Flow(vibe_cs_source_assets::NativeFlowWater {
                    flow_map: 0,
                    noise_map: 0,
                    world_position_scale: 1.0,
                    world_uv_scale: 0.01,
                    normal_uv_scale: 0.02,
                    noise_uv_scale: 0.005,
                    time_scale: 1.0,
                    phase_interval: 2.0,
                    scroll_distance: 0.25,
                    lerp_exponent: 1.0,
                    noise_strength: 0.5,
                    bump_strength: 0.35,
                    refraction_amount: 0.04,
                    clip_adjustment: 2.0,
                    depth_start: 0.0,
                    depth_end: 48.0,
                    refraction_tint: [0.35, 0.55, 0.45],
                    reflection_direction: [0.0, 0.0, 1.0],
                    reflection_color: [0.9, 0.95, 1.0],
                    reflection_power: 16.0,
                }),
                debris: None,
                foam_caustics: None,
                refraction_limit: None,
                depth: 24.0,
                plane_offset: 0.0,
                glossiness: 0.5,
                max_depth: 64.0,
                fog_color: [0.1, 0.25, 0.2],
                fog_strength: 1.0,
                decay_color: [0.4, 0.6, 0.5],
                decay_strength: 1.0,
                fog_shadow_strength: 0.5,
                darkening: 0.5,
                wave_scale: [1.0, 1.0],
                direction: 0.0,
                speed: 1.0,
                iterations: 2,
                frequency_weights: [1.0, 0.5, 0.25],
                phase_offset: 0.0,
                sharpness: 0.5,
                normal_strength: 1.0,
                roughness: [0.1, 0.3],
                debris_range: [0.0, 1.0],
                debris_scale: 1.0,
                debris_sharpness: 1.0,
                debris_reflectance: 0.04,
                debris_tint: [1.0; 3],
                reflectance: 0.04,
                fresnel_exponent: 5.0,
                specular_power: 64.0,
                skybox_fade: None,
            }),
            glass: None,
            parallax: None,
            details: Vec::new(),
            self_illum: None,
            foliage: None,
            transmissive: None,
            wetness: None,
        };
        let empty_scene = NativeMapScene {
            textures: Vec::new(),
            foliage_volumes: Vec::new(),
            materials: Vec::new(),
            batches: Vec::new(),
            visibility: None,
            dynamic_props: Vec::new(),
            lighting: NativeLighting {
                sun_direction: [0.0, 0.0, 1.0],
                sun_color: [1.0; 3],
                sky_color: [0.5; 3],
                ground_color: [0.2; 3],
                sun_shadow: None,
                tonemap: vibe_cs_source_assets::NativeTonemap {
                    p: 1.0,
                    q: 0.22,
                    r: 1.0,
                    s: 0.3,
                    u: 0.06,
                    scale: 2.8,
                    white: 11.2,
                    gain: 1.08,
                },
                exposure: 1.0,
                exposure_params: vibe_cs_source_assets::NativeExposure {
                    enabled: false,
                    min: 0.25,
                    max: 4.0,
                    speed_up: 3.0,
                    speed_down: 1.5,
                    bias_scale: 1.0,
                    compensation: 1.0,
                    metering: None,
                },
                bloom: None,
                fog: NativeAtmosphere {
                    gradient: None,
                    cubemap: None,
                    fog_backdrop: None,
                },
                wet_weather: None,
                color_correction: None,
                lightmap: None,
                has_light_probes: false,
                actor_probes: None,
                local_ibl: None,
                environment_brdf: None,
                baked_local_lights: Vec::new(),
            },
            sky: None,
            backdrop: None,
            ambient,
            report: vibe_cs_source_assets::MapSceneReport::default(),
        };
        let dummy_batch = NativeBatch {
            material: 0,
            overlay: false,
            order: 0,
            distance_fade: None,
            positions: Vec::new(),
            normals: Vec::new(),
            uvs: Vec::new(),
            uvs2: Vec::new(),
            lightmap_uvs: Vec::new(),
            tints: Vec::new(),
            vlight: Vec::new(),
            paint: Vec::new(),
            colors: Vec::new(),
            indices: Vec::new(),
            sections: Vec::new(),
            visibility_runs: Vec::new(),
            has_lightmap: false,
            has_vertex_light: false,
        };
        let gpu_flow = GpuMapMaterialExtended::upload(
            &gpu,
            &pipelines,
            &empty_scene,
            &dummy_batch,
            &flow_mat,
            Mat4::IDENTITY,
            false,
            false,
            &mut HashMap::new(),
            &mut HashMap::new(),
        );
        assert_ne!(gpu_flow.uniforms.flags[0] & 128, 0, "is_flow flag bit 7 must be set");
        assert!((gpu_flow.uniforms.water_decay[0] - 0.35).abs() < 1e-6);
        assert!((gpu_flow.uniforms.water_waves0[1] - 48.0).abs() < 1e-6);
        assert!((gpu_flow.uniforms.water_ssr[3] - 16.0).abs() < 1e-6);
    }
}
