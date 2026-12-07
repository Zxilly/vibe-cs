//! Full Source 2 character/weapon PBR GPU pipeline, custom agent/glove/skin/sticker/accessory
//! bounded LRU cache (`ActorCosmeticsCache`), MDAT attachment queries, and `vibe_charm_swing`
//! spring physics solver.

use std::collections::{HashMap, VecDeque};

use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Quat, Vec3, Vec4};
use vibe_cs_source_assets::{
    Cs2AssetStore, Encoding, NativeActorMaterial, NativeAlphaMode, NativeBoneTransform,
    NativeBrdfLut, NativeIronsightOpacity, NativeLocalIbl, NativeModelAttachment, NativeModelRole,
    NativeSkinnedModel, NativeTexture, NativeWeaponLabel, Result as AssetResult,
};
use wgpu::util::DeviceExt;

use crate::{
    actor_probes_gpu::create_actor_probes_bgl,
    animation_rig::DualGripSplit,
    gpu::GpuContext,
    map_gpu::{upload_fallback_textures, upload_native_texture_2d},
    map_lighting_gpu::GpuReflectionProbe,
    pipelines::{DEPTH_FORMAT, HDR_FORMAT},
};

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

const MAX_STICKER_FINISHES: usize = 8;
const STICKER_DESCRIPTOR_WIDTH: u32 = 8;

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
        ],
    };
}

/// Frame-level uniforms for `shaders/actor_pbr.wgsl` (`@group(0) @binding(0)`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct ActorPbrFrameUniforms {
    pub view_proj: [[f32; 4]; 4],
    pub viewmodel_sun_matrix: [[f32; 4]; 4],
    pub viewmodel_to_world: [[f32; 4]; 4],
    /// `[eye_x, eye_y, eye_z, is_viewmodel (0 or 1)]`.
    pub eye_pos: [f32; 4],
    /// `[sun_x, sun_y, sun_z, has_viewmodel_sun_shadow (0 or 1)]`.
    pub sun_dir: [f32; 4],
    /// `[sun_r, sun_g, sun_b, viewmodel_sun_bias]`.
    pub sun_color: [f32; 4],
    /// `[sky_r, sky_g, sky_b, has_sky_cube (0 or 1)]`.
    pub sky_color: [f32; 4],
    /// `[ground_r, ground_g, ground_b, 0.0]`.
    pub ground_color: [f32; 4],
    /// `[intensity_r, intensity_g, intensity_b, backdrop_yaw_rad]`.
    pub backdrop_intensity: [f32; 4],
    /// `[anchor_x, anchor_y, anchor_z, ironsight (0..1)]`.
    pub viewmodel_anchor: [f32; 4],
    /// Cutaway clip plane `[nx, ny, nz, d]`.
    pub clip_plane: [f32; 4],
}

impl Default for ActorPbrFrameUniforms {
    fn default() -> Self {
        Self {
            view_proj: Mat4::IDENTITY.to_cols_array_2d(),
            viewmodel_sun_matrix: Mat4::IDENTITY.to_cols_array_2d(),
            viewmodel_to_world: Mat4::IDENTITY.to_cols_array_2d(),
            eye_pos: [0.0, 0.0, 0.0, 0.0],
            sun_dir: [0.4, 0.85, 0.33, 0.0],
            sun_color: [1.8, 1.7, 1.5, 0.001],
            sky_color: [0.45, 0.55, 0.72, 0.0],
            ground_color: [0.22, 0.20, 0.18, 0.0],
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
    pub sticker_levels: [[f32; 4]; MAX_STICKER_FINISHES],
    pub sticker_meta: [[f32; 4]; MAX_STICKER_FINISHES],
    pub sticker_extra: [[f32; 4]; MAX_STICKER_FINISHES],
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
            sticker_levels: [[0.0; 4]; MAX_STICKER_FINISHES],
            sticker_meta: [[0.0; 4]; MAX_STICKER_FINISHES],
            sticker_extra: [[0.0; 4]; MAX_STICKER_FINISHES],
        }
    }
}

/// Precompiled render pipelines for a specific MSAA sample count for full Source 2 actor PBR.
#[derive(Debug)]
pub struct ActorPbrVariant {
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

/// GPU-resident split-sum BRDF LUT and local parallax IBL atlas/grid bound to actor materials.
pub struct ActorIblResources {
    pub uniforms: ActorIblUniforms,
    pub uniform_buf: wgpu::Buffer,
    pub brdf_lut_view: wgpu::TextureView,
    pub ibl_atlas_view: wgpu::TextureView,
    pub ibl_grid_view: wgpu::TextureView,
    pub probe_indices_buf: wgpu::Buffer,
    pub probes_buf: wgpu::Buffer,
    pub has_local_ibl: bool,
    pub has_brdf_lut: bool,
    pub probe_count: usize,
}

impl std::fmt::Debug for ActorIblResources {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ActorIblResources")
            .field("has_local_ibl", &self.has_local_ibl)
            .field("has_brdf_lut", &self.has_brdf_lut)
            .field("probe_count", &self.probe_count)
            .finish_non_exhaustive()
    }
}

impl ActorIblResources {
    /// Creates 1×1 fallback BRDF LUT and IBL resources so actor shaders work with no map loaded.
    #[must_use]
    pub fn fallback(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        Self::upload(device, queue, None, None, 5.0)
    }

    /// Uploads a map's [`NativeLocalIbl`] and [`NativeBrdfLut`] (falling back to 1×1 placeholders
    /// when absent) for 1:1 split-sum BRDF + local parallax IBL shading on actors and viewmodels.
    #[must_use]
    pub fn upload(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        local_ibl: Option<&NativeLocalIbl>,
        environment_brdf: Option<&NativeBrdfLut>,
        sky_max_lod: f32,
    ) -> Self {
        let brdf_src = environment_brdf
            .or_else(|| local_ibl.and_then(|ibl| ibl.environment_brdf.as_ref()));
        let (brdf_lut_view, has_brdf_lut) = upload_actor_brdf_lut(device, queue, brdf_src);
        let (ibl_atlas_view, ibl_grid_view, probe_indices_buf, probes_buf, meta) =
            upload_actor_local_ibl(device, queue, local_ibl);

        let uniforms = ActorIblUniforms {
            ibl_origin_cell: [meta.origin[0], meta.origin[1], meta.origin[2], meta.cell_size],
            ibl_grid_meta: [
                meta.dims[0] as f32,
                meta.dims[1] as f32,
                meta.dims[2] as f32,
                meta.columns as f32,
            ],
            ibl_flags: [
                if meta.has_ibl { 1.0 } else { 0.0 },
                meta.max_mip,
                if has_brdf_lut { 1.0 } else { 0.0 },
                sky_max_lod.max(0.0),
            ],
        };
        let uniform_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("actor-ibl-uniform"),
            contents: bytemuck::bytes_of(&uniforms),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        Self {
            uniforms,
            uniform_buf,
            brdf_lut_view,
            ibl_atlas_view,
            ibl_grid_view,
            probe_indices_buf,
            probes_buf,
            has_local_ibl: meta.has_ibl,
            has_brdf_lut,
            probe_count: meta.probe_count,
        }
    }
}

/// Complete bind-group layouts and precompiled pipelines for `shaders/actor_pbr.wgsl`.
pub struct ActorPbrPipelines {
    pub frame_bgl: wgpu::BindGroupLayout,
    pub probes_bgl: wgpu::BindGroupLayout,
    pub material_bgl: wgpu::BindGroupLayout,
    pub shadow_depth_double: wgpu::RenderPipeline,
    active_ibl: ActorIblResources,
    shader: wgpu::ShaderModule,
    pipeline_layout: wgpu::PipelineLayout,
    variants: HashMap<u32, ActorPbrVariant>,
}

impl std::fmt::Debug for ActorPbrPipelines {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ActorPbrPipelines")
            .field("variants", &self.variants.len())
            .finish_non_exhaustive()
    }
}

impl ActorPbrPipelines {
    /// Compiles `shaders/actor_pbr.wgsl` + `SHADOW_SAMPLE_WGSL` and builds all actor & viewmodel
    /// self-shadow pipelines.
    pub fn new(gpu: &GpuContext, shadow_bgl: &wgpu::BindGroupLayout) -> Self {
        let device = &gpu.device;
        let shader_src = format!(
            "{}\n{}",
            include_str!("shaders/actor_pbr.wgsl"),
            crate::shadows_gpu::SHADOW_SAMPLE_WGSL
        );
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("actor-pbr-shader"),
            source: wgpu::ShaderSource::Wgsl(shader_src.into()),
        });

        let tex2d = |binding: u32| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let tex2d_arr = |binding: u32| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2Array,
                multisampled: false,
            },
            count: None,
        };

        let frame_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("actor-pbr-frame-bgl"),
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
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::Cube,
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
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 6,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });

        let probes_bgl = create_actor_probes_bgl(device);

        let material_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("actor-pbr-mat-bgl"),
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
                tex2d(1),
                tex2d(2),
                tex2d(3),
                tex2d(4),
                tex2d(5),
                tex2d(6),
                tex2d(7),
                tex2d(8),
                tex2d(9),
                tex2d_arr(10),
                tex2d_arr(11),
                wgpu::BindGroupLayoutEntry {
                    binding: 12,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                tex2d(13), // brdf_lut (Rg16Float)
                tex2d(14), // ibl_atlas (Rgb9e5Ufloat)
                wgpu::BindGroupLayoutEntry {
                    binding: 15,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Uint,
                        view_dimension: wgpu::TextureViewDimension::D3,
                        multisampled: false,
                    },
                    count: None,
                }, // ibl_grid (Rg32Uint 3D)
                wgpu::BindGroupLayoutEntry {
                    binding: 16,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                }, // ibl_probe_indices
                wgpu::BindGroupLayoutEntry {
                    binding: 17,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                }, // ibl_probes
            ],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("actor-pbr-pl"),
            bind_group_layouts: &[
                Some(&frame_bgl),
                Some(&probes_bgl),
                Some(&material_bgl),
                Some(shadow_bgl),
            ],
            immediate_size: 0,
        });

        let depth_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("actor-pbr-shadow-pl"),
            bind_group_layouts: &[Some(&frame_bgl)],
            immediate_size: 0,
        });

        let shadow_depth_double = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("actor-pbr-shadow-depth"),
            layout: Some(&depth_pl),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_depth_only"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[Some(ActorVertexFull::LAYOUT)],
            },
            fragment: None,
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                strip_index_format: None,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode: None,
                unclipped_depth: false,
                polygon_mode: wgpu::PolygonMode::Fill,
                conservative: false,
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState {
                count: 1,
                mask: !0,
                alpha_to_coverage_enabled: false,
            },
            multiview_mask: None,
            cache: gpu.pipeline_cache.as_ref(),
        });

        let active_ibl = ActorIblResources::fallback(device, &gpu.queue);

        let mut set = Self {
            frame_bgl,
            probes_bgl,
            material_bgl,
            shadow_depth_double,
            active_ibl,
            shader,
            pipeline_layout,
            variants: HashMap::new(),
        };
        set.ensure_variant(gpu, gpu.sample_count);
        set
    }

    /// Returns the active map BRDF LUT + local parallax IBL resources (or 1×1 fallbacks).
    #[must_use]
    pub fn active_ibl(&self) -> &ActorIblResources {
        &self.active_ibl
    }

    /// Uploads and activates a loaded map's split-sum BRDF LUT and local parallax IBL probes
    /// for all subsequent [`GpuCosmeticModel::upload`] and [`GpuCosmeticModel::rebind_ibl`] calls.
    pub fn set_map_ibl(
        &mut self,
        gpu: &GpuContext,
        local_ibl: Option<&NativeLocalIbl>,
        environment_brdf: Option<&NativeBrdfLut>,
        sky_max_lod: f32,
    ) {
        self.active_ibl = ActorIblResources::upload(
            &gpu.device,
            &gpu.queue,
            local_ibl,
            environment_brdf,
            sky_max_lod,
        );
    }

    /// Resets actor IBL bindings back to 1×1 fallback resources (e.g. when unloading a map).
    pub fn clear_map_ibl(&mut self, gpu: &GpuContext) {
        self.active_ibl = ActorIblResources::fallback(&gpu.device, &gpu.queue);
    }

    pub fn ensure_variant(&mut self, gpu: &GpuContext, samples: u32) {
        let resolved = gpu.resolve_sample_count(samples);
        if self.variants.contains_key(&resolved) {
            return;
        }
        let variant = self.compile_variant(gpu, resolved);
        self.variants.insert(resolved, variant);
    }

    #[must_use]
    pub fn variant(&self, samples: u32) -> &ActorPbrVariant {
        self.variants
            .get(&samples)
            .or_else(|| self.variants.values().next())
            .expect("at least one ActorPbrVariant compiled")
    }

    /// Selects the exact pipeline for a draw's blend mode, two-sided flag, and left-hand mirror.
    #[must_use]
    pub fn select_pipeline(
        &self,
        samples: u32,
        draw: &GpuCosmeticDraw,
        left_handed: bool,
    ) -> &wgpu::RenderPipeline {
        let v = self.variant(samples);
        if draw.additive {
            if draw.two_sided {
                &v.additive_double
            } else if left_handed {
                &v.additive_left_hand
            } else {
                &v.additive_front
            }
        } else if draw.alpha_mode == NativeAlphaMode::Blend {
            if draw.two_sided {
                &v.blend_double
            } else if left_handed {
                &v.blend_left_hand
            } else {
                &v.blend_front
            }
        } else if draw.two_sided {
            &v.opaque_double
        } else if left_handed {
            &v.opaque_left_hand
        } else {
            &v.opaque_front
        }
    }

    fn compile_variant(&self, gpu: &GpuContext, samples: u32) -> ActorPbrVariant {
        let device = &gpu.device;
        let cache = gpu.pipeline_cache.as_ref();

        let make = |label: &str,
                    front_face: wgpu::FrontFace,
                    cull_mode: Option<wgpu::Face>,
                    depth_write: bool,
                    blend: Option<wgpu::BlendState>| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&self.pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &self.shader,
                    entry_point: Some("vs_main"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[Some(ActorVertexFull::LAYOUT)],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &self.shader,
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
                    strip_index_format: None,
                    front_face,
                    cull_mode,
                    unclipped_depth: false,
                    polygon_mode: wgpu::PolygonMode::Fill,
                    conservative: false,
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
                    alpha_to_coverage_enabled: false,
                },
                multiview_mask: None,
                cache,
            })
        };

        let add_blend = Some(wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::SrcAlpha,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent::OVER,
        });

        ActorPbrVariant {
            opaque_front: make(
                "actor-pbr-opaque-front",
                wgpu::FrontFace::Ccw,
                Some(wgpu::Face::Back),
                true,
                None,
            ),
            opaque_double: make("actor-pbr-opaque-double", wgpu::FrontFace::Ccw, None, true, None),
            opaque_left_hand: make(
                "actor-pbr-opaque-lh",
                wgpu::FrontFace::Cw,
                Some(wgpu::Face::Back),
                true,
                None,
            ),
            blend_front: make(
                "actor-pbr-blend-front",
                wgpu::FrontFace::Ccw,
                Some(wgpu::Face::Back),
                false,
                Some(wgpu::BlendState::ALPHA_BLENDING),
            ),
            blend_double: make(
                "actor-pbr-blend-double",
                wgpu::FrontFace::Ccw,
                None,
                false,
                Some(wgpu::BlendState::ALPHA_BLENDING),
            ),
            blend_left_hand: make(
                "actor-pbr-blend-lh",
                wgpu::FrontFace::Cw,
                Some(wgpu::Face::Back),
                false,
                Some(wgpu::BlendState::ALPHA_BLENDING),
            ),
            additive_front: make(
                "actor-pbr-add-front",
                wgpu::FrontFace::Ccw,
                Some(wgpu::Face::Back),
                false,
                add_blend,
            ),
            additive_double: make(
                "actor-pbr-add-double",
                wgpu::FrontFace::Ccw,
                None,
                false,
                add_blend,
            ),
            additive_left_hand: make(
                "actor-pbr-add-lh",
                wgpu::FrontFace::Cw,
                Some(wgpu::Face::Back),
                false,
                add_blend,
            ),
        }
    }
}

#[derive(Debug, Clone)]
struct ActorMaterialTextureViews {
    albedo: wgpu::TextureView,
    normal: wgpu::TextureView,
    ao: wgpu::TextureView,
    rm: wgpu::TextureView,
    aniso: wgpu::TextureView,
    skin_mask: wgpu::TextureView,
    skin_falloff: wgpu::TextureView,
    eye_albedo: wgpu::TextureView,
    eye_mask: wgpu::TextureView,
    sticker_data: wgpu::TextureView,
    sticker_color: wgpu::TextureView,
}

fn create_actor_material_bind_group(
    device: &wgpu::Device,
    pipelines: &ActorPbrPipelines,
    mat_buf: &wgpu::Buffer,
    views: &ActorMaterialTextureViews,
) -> wgpu::BindGroup {
    let ibl = pipelines.active_ibl();
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("actor-pbr-mat-bg"),
        layout: &pipelines.material_bgl,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: mat_buf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(&views.albedo),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(&views.normal),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::TextureView(&views.ao),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: wgpu::BindingResource::TextureView(&views.rm),
            },
            wgpu::BindGroupEntry {
                binding: 5,
                resource: wgpu::BindingResource::TextureView(&views.aniso),
            },
            wgpu::BindGroupEntry {
                binding: 6,
                resource: wgpu::BindingResource::TextureView(&views.skin_mask),
            },
            wgpu::BindGroupEntry {
                binding: 7,
                resource: wgpu::BindingResource::TextureView(&views.skin_falloff),
            },
            wgpu::BindGroupEntry {
                binding: 8,
                resource: wgpu::BindingResource::TextureView(&views.eye_albedo),
            },
            wgpu::BindGroupEntry {
                binding: 9,
                resource: wgpu::BindingResource::TextureView(&views.eye_mask),
            },
            wgpu::BindGroupEntry {
                binding: 10,
                resource: wgpu::BindingResource::TextureView(&views.sticker_data),
            },
            wgpu::BindGroupEntry {
                binding: 11,
                resource: wgpu::BindingResource::TextureView(&views.sticker_color),
            },
            wgpu::BindGroupEntry {
                binding: 12,
                resource: ibl.uniform_buf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 13,
                resource: wgpu::BindingResource::TextureView(&ibl.brdf_lut_view),
            },
            wgpu::BindGroupEntry {
                binding: 14,
                resource: wgpu::BindingResource::TextureView(&ibl.ibl_atlas_view),
            },
            wgpu::BindGroupEntry {
                binding: 15,
                resource: wgpu::BindingResource::TextureView(&ibl.ibl_grid_view),
            },
            wgpu::BindGroupEntry {
                binding: 16,
                resource: ibl.probe_indices_buf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 17,
                resource: ibl.probes_buf.as_entire_binding(),
            },
        ],
    })
}

/// One draw call within a [`GpuCosmeticModel`].
#[derive(Debug)]
pub struct GpuCosmeticDraw {
    pub first_index: u32,
    pub index_count: u32,
    pub material_bg: wgpu::BindGroup,
    pub material_buf: wgpu::Buffer,
    material_views: ActorMaterialTextureViews,
    pub base_uniforms: ActorPbrMaterialUniforms,
    pub alpha_mode: NativeAlphaMode,
    pub additive: bool,
    pub two_sided: bool,
    pub ironsight_opacity: Option<NativeIronsightOpacity>,
    pub label: Option<NativeWeaponLabel>,
}

/// Eye rig bone indices for dynamic raytraced eye transforms.
#[derive(Debug, Clone, Copy)]
pub struct EyeRigIndices {
    pub left_bone: usize,
    pub right_bone: usize,
    pub target_bone: Option<usize>,
    pub left_bind: Mat4,
    pub right_bind: Mat4,
    pub target_bind: Mat4,
}

/// GPU-uploaded CS2 skinned agent, glove, or weapon model with full PBR materials & MDAT attachments.
pub struct GpuCosmeticModel {
    pub role: NativeModelRole,
    pub model_path: String,
    pub rig: Option<String>,
    pub vertex_buffer: wgpu::Buffer,
    pub index_buffer: wgpu::Buffer,
    pub draws: Vec<GpuCosmeticDraw>,
    pub bone_names: Vec<String>,
    pub bone_parents: Vec<Option<usize>>,
    pub bone_bind: Vec<NativeBoneTransform>,
    pub inverse_binds: Vec<Mat4>,
    pub attach_inv_bind: Mat4,
    pub attachments: HashMap<String, NativeModelAttachment>,
    pub dual_grip: Option<DualGripSplit>,
    pub eye_rig: Option<EyeRigIndices>,
    pub charm_swing: Option<CharmSwingSolver>,
    pub local_bounds_min: Vec3,
    pub local_bounds_max: Vec3,
}

impl std::fmt::Debug for GpuCosmeticModel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GpuCosmeticModel")
            .field("model_path", &self.model_path)
            .field("role", &self.role)
            .field("draws", &self.draws.len())
            .field("bones", &self.bone_names.len())
            .field("attachments", &self.attachments.len())
            .finish_non_exhaustive()
    }
}

impl GpuCosmeticModel {
    /// Uploads a [`NativeSkinnedModel`] with full Source 2 PBR materials, welded smooth normals,
    /// explicit tangents, UV2, holo/glitter sticker arrays, and MDAT attachments.
    pub fn upload(
        gpu: &GpuContext,
        pipelines: &ActorPbrPipelines,
        model: &NativeSkinnedModel,
        is_weapon: bool,
    ) -> Self {
        let device = &gpu.device;
        let queue = &gpu.queue;
        let fallbacks = upload_fallback_textures(device, queue);
        let fallback_arr = create_fallback_2d_array(device, queue);

        let bone_names: Vec<String> = model.bones.iter().map(|b| b.name.clone()).collect();
        let bone_parents: Vec<Option<usize>> = model.bones.iter().map(|b| b.parent).collect();
        let bone_bind: Vec<NativeBoneTransform> = model.bones.iter().map(|b| b.bind).collect();
        let inverse_binds: Vec<Mat4> = model
            .inverse_binds
            .iter()
            .map(|rows| rows3x4_to_mat4(*rows))
            .collect();
        let attach_inv_bind = rows3x4_to_mat4(model.attach_inv_bind);

        let eye_rig = detect_eye_rig(&bone_names, &inverse_binds, &model.materials);

        let mut tex_cache: HashMap<(usize, bool), wgpu::TextureView> = HashMap::new();
        let mut get_tex = |idx: usize, srgb: bool| -> Option<wgpu::TextureView> {
            if let Some(v) = tex_cache.get(&(idx, srgb)) {
                return Some(v.clone());
            }
            let desc = model.textures.get(idx)?;
            let view = upload_native_texture_2d(device, queue, desc, srgb, gpu.has_bc_compression)?;
            tex_cache.insert((idx, srgb), view.clone());
            Some(view)
        };

        let mut mat_entries: Vec<(
            wgpu::BindGroup,
            wgpu::Buffer,
            ActorMaterialTextureViews,
            ActorPbrMaterialUniforms,
            &NativeActorMaterial,
        )> = Vec::with_capacity(model.materials.len());

        for mat in &model.materials {
            let albedo_view = mat
                .albedo
                .and_then(|i| get_tex(i, true))
                .unwrap_or_else(|| fallbacks.white_view.clone());
            let (normal_view, has_normal) = mat
                .normal
                .and_then(|i| get_tex(i, false))
                .map_or_else(|| (fallbacks.flat_normal_view.clone(), false), |v| (v, true));
            let (ao_view, has_ao) = mat
                .ao
                .and_then(|i| get_tex(i, false))
                .map_or_else(|| (fallbacks.white_view.clone(), false), |v| (v, true));
            let (rm_view, has_rm) = mat
                .roughness_metalness
                .and_then(|i| get_tex(i, false))
                .map_or_else(|| (fallbacks.white_view.clone(), false), |v| (v, true));
            let (aniso_view, has_aniso) = mat
                .anisotropic_gloss
                .and_then(|i| get_tex(i, false))
                .map_or_else(|| (fallbacks.white_view.clone(), false), |v| (v, true));
            let (skin_mask_view, skin_falloff_view, has_skin) = if let Some(sss) = mat.skin_sss {
                let m = get_tex(sss.mask, false).unwrap_or_else(|| fallbacks.black_view.clone());
                let f =
                    get_tex(sss.diffuse_falloff, true).unwrap_or_else(|| fallbacks.white_view.clone());
                (m, f, true)
            } else {
                (fallbacks.black_view.clone(), fallbacks.white_view.clone(), false)
            };
            let (eye_albedo_view, eye_mask_view, has_eyes) =
                if let (Some(eyes), Some(_)) = (mat.eyeballs, eye_rig) {
                    let a = get_tex(eyes.albedo, true).unwrap_or_else(|| fallbacks.white_view.clone());
                    let m = get_tex(eyes.mask, false).unwrap_or_else(|| fallbacks.black_view.clone());
                    (a, m, true)
                } else {
                    (fallbacks.white_view.clone(), fallbacks.black_view.clone(), false)
                };

            let sticker_upload = mat
                .sticker_finish_mask
                .and_then(|desc| upload_sticker_arrays(device, queue, model, desc));

            let mut uniforms = ActorPbrMaterialUniforms::default();
            let mut flags = 0u32;
            if has_normal {
                flags |= FLAG_HAS_NORMAL;
                if mat.normal_roughness_in_blue {
                    flags |= FLAG_NORMAL_ROUGHNESS_BLUE;
                }
            }
            if has_ao {
                flags |= FLAG_HAS_AO;
            }
            if has_rm {
                flags |= FLAG_HAS_RM;
                if mat.ao.is_some() && mat.ao_channel == 2 {
                    flags |= FLAG_PACKED_SURFACE;
                }
            }
            if mat.metal_from_albedo_alpha {
                flags |= FLAG_METAL_FROM_ALPHA;
            }
            if let Some(sheen) = mat.cloth_sheen {
                flags |= FLAG_HAS_CLOTH_SHEEN;
                uniforms.cloth_sheen = sheen;
            }
            if has_skin && let Some(sss) = mat.skin_sss {
                flags |= FLAG_HAS_SKIN_SSS;
                uniforms.skin_params = [
                    sss.normal_softness[0],
                    sss.normal_softness[1],
                    sss.normal_softness[2],
                    sss.curvature_scale,
                ];
            }
            if has_aniso {
                flags |= FLAG_HAS_ANISO;
                if let Some(sph) = mat.spherical_anisotropy {
                    flags |= FLAG_HAS_SPHERICAL_ANISO;
                    uniforms.spherical_aniso = sph;
                }
            }
            if has_eyes && let (Some(eyes), Some(rig)) = (mat.eyeballs, eye_rig) {
                flags |= FLAG_HAS_EYEBALLS;
                if eyes.point_at_target && rig.target_bone.is_some() {
                    flags |= FLAG_EYE_POINT_AT_TARGET;
                }
                uniforms.eye_shape = [eyes.radius, eyes.iris_size, eyes.pupil_size, eyes.hue_shift];
                uniforms.eye_extra = [eyes.saturation, eyes.walleye[0], eyes.walleye[1], 0.0];
                let lp = rig.left_bind.w_axis.truncate();
                let rp = rig.right_bind.w_axis.truncate();
                uniforms.eye_left_bind = [lp.x, lp.y, lp.z, 0.0];
                uniforms.eye_right_bind = [rp.x, rp.y, rp.z, 0.0];
                uniforms.eye_left_world = rig.left_bind.to_cols_array_2d();
                uniforms.eye_right_world = rig.right_bind.to_cols_array_2d();
            }
            if let Some(dc) = mat.distance_contrast {
                flags |= FLAG_HAS_DISTANCE_CONTRAST;
                uniforms.distance_contrast = dc;
            }
            if mat.alpha_cutout || mat.alpha_mode == NativeAlphaMode::Cutout {
                flags |= FLAG_IS_CUTOUT;
            }
            if mat.alpha_mode == NativeAlphaMode::Blend {
                flags |= FLAG_IS_BLEND;
            }
            if mat.additive {
                flags |= FLAG_IS_ADDITIVE;
            }
            if mat.unlit {
                flags |= FLAG_IS_UNLIT;
            }
            if is_weapon && !mat.normal_roughness_in_blue {
                flags |= FLAG_IS_WEAPON;
            }
            if matches!(
                mat.label,
                Some(NativeWeaponLabel::StatTrak | NativeWeaponLabel::StatTrakKnife)
            ) {
                flags |= FLAG_IS_STATTRAK;
            }

            let (sticker_data_view, sticker_color_view, sticker_count) =
                if let Some(st) = sticker_upload {
                    flags |= FLAG_HAS_STICKERS;
                    uniforms.sticker_proj_size =
                        [st.proj_size[0] as f32, st.proj_size[1] as f32, 0.0, 0.0];
                    uniforms.sticker_levels = st.levels;
                    uniforms.sticker_meta = st.meta;
                    uniforms.sticker_extra = st.extra;
                    (st.data_view, st.color_view, st.count)
                } else {
                    (fallback_arr.clone(), fallback_arr.clone(), 0)
                };

            let (is_mode, is_param, base_alpha) = match mat.ironsight_opacity {
                Some(NativeIronsightOpacity::Constant { value }) => (0.0, value, value),
                Some(NativeIronsightOpacity::IronsightPower { exponent }) => (1.0, exponent, 1.0),
                Some(NativeIronsightOpacity::IronsightScale { scale }) => (2.0, scale, scale),
                None => (0.0, mat.tint[3], mat.tint[3]),
            };

            uniforms.flags = [flags, u32::from(mat.ao_channel), sticker_count, 0];
            uniforms.surface_params = [
                mat.alpha_cutoff,
                mat.metalness,
                mat.reflectance,
                mat.metalness_transition_bias,
            ];
            uniforms.metal_and_opacity = [
                mat.metalness_range[0],
                mat.metalness_range[1],
                is_mode,
                is_param,
            ];
            uniforms.linear_tint = [
                mat.linear_tint[0],
                mat.linear_tint[1],
                mat.linear_tint[2],
                base_alpha,
            ];

            let mat_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("actor-pbr-mat-uniform"),
                contents: bytemuck::bytes_of(&uniforms),
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            });
            let views = ActorMaterialTextureViews {
                albedo: albedo_view,
                normal: normal_view,
                ao: ao_view,
                rm: rm_view,
                aniso: aniso_view,
                skin_mask: skin_mask_view,
                skin_falloff: skin_falloff_view,
                eye_albedo: eye_albedo_view,
                eye_mask: eye_mask_view,
                sticker_data: sticker_data_view,
                sticker_color: sticker_color_view,
            };
            let bg = create_actor_material_bind_group(device, pipelines, &mat_buf, &views);
            mat_entries.push((bg, mat_buf, views, uniforms, mat));
        }

        let smooth_normals = compute_welded_smooth_normals(&model.positions, &model.indices);
        let tangents = compute_vertex_tangents(
            &model.positions,
            &model.normals,
            &model.uvs,
            &model.indices,
        );

        let mut bmin = Vec3::splat(f32::INFINITY);
        let mut bmax = Vec3::splat(f32::NEG_INFINITY);
        let verts: Vec<ActorVertexFull> = (0..model.positions.len())
            .map(|i| {
                let p = model.positions[i];
                let pv = Vec3::from_array(p);
                bmin = bmin.min(pv);
                bmax = bmax.max(pv);
                ActorVertexFull {
                    pos: p,
                    normal: model.normals.get(i).copied().unwrap_or([0.0, 0.0, 1.0]),
                    smooth_normal: smooth_normals.get(i).copied().unwrap_or([0.0, 0.0, 1.0]),
                    tangent: tangents.get(i).copied().unwrap_or([1.0, 0.0, 0.0, 1.0]),
                    uv: model.uvs.get(i).copied().unwrap_or([0.0, 0.0]),
                    uv2: model.uvs2.get(i).copied().unwrap_or([0.0, 0.0]),
                    joints: model.joints.get(i).copied().unwrap_or([0; 4]),
                    weights: model.weights.get(i).copied().unwrap_or([255, 0, 0, 0]),
                }
            })
            .collect();
        if !bmin.is_finite() {
            bmin = Vec3::splat(-1.0);
            bmax = Vec3::splat(1.0);
        }

        let vertex_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("actor-pbr-vb"),
            contents: bytemuck::cast_slice(&verts),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let index_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("actor-pbr-ib"),
            contents: bytemuck::cast_slice(&model.indices),
            usage: wgpu::BufferUsages::INDEX,
        });

        let draws: Vec<GpuCosmeticDraw> = model
            .draws
            .iter()
            .filter_map(|d| {
                let (bg, buf, views, uniforms, mat) = mat_entries.get(d.material)?;
                Some(GpuCosmeticDraw {
                    first_index: d.first_index,
                    index_count: d.index_count,
                    material_bg: bg.clone(),
                    material_buf: buf.clone(),
                    material_views: views.clone(),
                    base_uniforms: *uniforms,
                    alpha_mode: mat.alpha_mode,
                    additive: mat.additive,
                    two_sided: mat.two_sided,
                    ironsight_opacity: mat.ironsight_opacity,
                    label: mat.label,
                })
            })
            .collect();

        let attachments: HashMap<String, NativeModelAttachment> = model
            .attachments
            .iter()
            .map(|a| (a.name.to_ascii_lowercase(), a.clone()))
            .collect();

        let dual_grip = if model.role == NativeModelRole::ThirdPerson {
            DualGripSplit::detect(model)
        } else {
            None
        };

        let charm_swing = attachments
            .get("vibe_charm_swing")
            .and_then(|att| CharmSwingSolver::from_model(model, att.bone_index, &inverse_binds));

        Self {
            role: model.role,
            model_path: model.model_path.clone(),
            rig: model.rig.clone(),
            vertex_buffer,
            index_buffer,
            draws,
            bone_names,
            bone_parents,
            bone_bind,
            inverse_binds,
            attach_inv_bind,
            attachments,
            dual_grip,
            eye_rig,
            charm_swing,
            local_bounds_min: bmin,
            local_bounds_max: bmax,
        }
    }

    /// Queries the world-space transform of a named MDAT attachment (`muzzle_flash`, `weapon_eject`,
    /// `camera_buymenu`, `vibe_charm_swing`, etc.) given the model's posed bone world matrices.
    #[must_use]
    pub fn world_attachment_matrix(
        &self,
        name: &str,
        model_world_bones: &[Mat4],
        root_world: Mat4,
    ) -> Option<Mat4> {
        let att = self.attachments.get(&name.to_ascii_lowercase())?;
        let bone_mat = model_world_bones
            .get(att.bone_index)
            .copied()
            .unwrap_or(Mat4::IDENTITY);
        let local = Mat4::from_rotation_translation(
            Quat::from_array(att.local_rotation).normalize(),
            Vec3::from_array(att.local_position),
        );
        Some(root_world * bone_mat * local)
    }

    /// Updates the StatTrak LED counter across all StatTrak material draws of this weapon.
    pub fn update_stattrak(&mut self, queue: &wgpu::Queue, count: u32) {
        let clamped = count.min(999_999);
        for draw in &mut self.draws {
            if matches!(
                draw.label,
                Some(NativeWeaponLabel::StatTrak | NativeWeaponLabel::StatTrakKnife)
            ) && draw.base_uniforms.flags[3] != clamped
            {
                draw.base_uniforms.flags[3] = clamped;
                queue.write_buffer(
                    &draw.material_buf,
                    0,
                    bytemuck::bytes_of(&draw.base_uniforms),
                );
            }
        }
    }

    /// Rebinds all material bind groups in this model to the active BRDF LUT and local parallax
    /// IBL stored on `pipelines` (call once after loading or unloading a map).
    pub fn rebind_ibl(&mut self, device: &wgpu::Device, pipelines: &ActorPbrPipelines) {
        for draw in &mut self.draws {
            draw.material_bg = create_actor_material_bind_group(
                device,
                pipelines,
                &draw.material_buf,
                &draw.material_views,
            );
        }
    }

    /// Updates world-space raytraced eyeball matrices for character models with `eyeballs`.
    pub fn update_eye_transforms(
        &mut self,
        queue: &wgpu::Queue,
        model_world_bones: &[Mat4],
        root_world: Mat4,
    ) {
        let Some(rig) = self.eye_rig else {
            return;
        };
        let left_m = root_world
            * model_world_bones
                .get(rig.left_bone)
                .copied()
                .unwrap_or(Mat4::IDENTITY)
            * rig.left_bind;
        let right_m = root_world
            * model_world_bones
                .get(rig.right_bone)
                .copied()
                .unwrap_or(Mat4::IDENTITY)
            * rig.right_bind;
        let target = rig
            .target_bone
            .and_then(|tb| model_world_bones.get(tb).copied())
            .map_or(Vec3::ZERO, |tm| {
                (root_world * tm * rig.target_bind).w_axis.truncate()
            });

        for draw in &mut self.draws {
            if (draw.base_uniforms.flags[0] & FLAG_HAS_EYEBALLS) != 0 {
                draw.base_uniforms.eye_left_world = left_m.to_cols_array_2d();
                draw.base_uniforms.eye_right_world = right_m.to_cols_array_2d();
                draw.base_uniforms.eye_target_world = [target.x, target.y, target.z, 1.0];
                queue.write_buffer(
                    &draw.material_buf,
                    0,
                    bytemuck::bytes_of(&draw.base_uniforms),
                );
            }
        }
    }
}

// ---------------------------------------------------------------------------
// `vibe_charm_swing` spring physics solver
// ---------------------------------------------------------------------------

const CHARM_LIMIT_RAD: f32 = 28.0 * std::f32::consts::PI / 180.0;
const CHARM_SPRING_DECAY: f32 = 6.0;
const CHARM_SPRING_FREQ: f32 = 18.0;
const CHARM_HISTORY_SEC: f32 = 1.4;
const CHARM_BOUNDARY_FADE_SEC: f32 = 0.25;
const CHARM_PROTECTED_RING_RADIUS: f32 = 0.35;
const CHARM_MOUNT_PLANE_MAX_DIST: f32 = 0.75;
const CHARM_MOUNT_CLEARANCE_EPS: f32 = 0.005;
const CHARM_MIN_GRAVITY_Y: f32 = -0.4;
const CHARM_BISECTION_STEPS: usize = 10;

// Exact charm swing inertia constants from `968dc392:viewmodelRenderer.ts::VIEWMODEL_CONFIG.charm`.
pub const CHARM_INERTIA_LATERAL_GAIN: f32 = 0.035;
pub const CHARM_INERTIA_FORWARD_GAIN: f32 = 0.018;
pub const CHARM_INERTIA_MAX_YAW_RATE_DEG_PER_SEC: f32 = 480.0;
pub const CHARM_INERTIA_MAX_PITCH_RATE_DEG_PER_SEC: f32 = 320.0;
pub const CHARM_INERTIA_TELEPORT_SPEED_THRESHOLD: f32 = 900.0;
pub const CHARM_INERTIA_ACCEL_CLAMP: f32 = 350.0;
pub const CHARM_INERTIA_ACCEL_GAIN: f32 = 0.004;
pub const CHARM_INERTIA_RECOIL_GAIN: f32 = 0.48;
pub const CHARM_INERTIA_MAX_DT_SECONDS: f32 = 0.25;
pub const CHARM_INERTIA_HISTORY_SECONDS: f32 = CHARM_HISTORY_SEC;

/// Underdamped spring impulse response matching CS2 charm pendulum physics.
#[must_use]
pub fn charm_spring_response(age_sec: f32) -> f32 {
    if age_sec <= 0.0 || age_sec >= CHARM_HISTORY_SEC {
        return 0.0;
    }
    (-CHARM_SPRING_DECAY * age_sec).exp()
        * (CHARM_SPRING_FREQ * age_sec).sin()
        * ((CHARM_HISTORY_SEC - age_sec) / CHARM_BOUNDARY_FADE_SEC).min(1.0)
}

/// One weapon charm inertia impulse sample recorded over recent replay frames.
#[derive(Debug, Clone, Copy)]
pub struct CharmImpulseSample {
    pub age_sec: f32,
    /// Acceleration/recoil vector in renderer Y-up world space.
    pub impulse: Vec3,
}

/// One replay player motion observation used to reconstruct charm swing impulses.
#[derive(Debug, Clone, Copy)]
pub struct CharmMotionSample {
    pub tick: f64,
    pub alive: bool,
    /// Player feet position in Source Z-up coordinates.
    pub position: [f32; 3],
    /// Aim yaw in Source degrees.
    pub yaw: f32,
    /// Aim pitch in Source degrees.
    pub pitch: f32,
    /// Active weapon item definition index (used to reset inertia on weapon switch).
    pub weapon_item: Option<u32>,
}

/// One weapon-fire recoil event contributing to charm swing inertia.
#[derive(Debug, Clone, Copy)]
pub struct CharmFireSample {
    pub tick: f64,
    pub weapon_item: Option<u32>,
    /// Shooter aim yaw in Source degrees at the fire tick.
    pub yaw: f32,
}

/// Reconstructs charm swing impulse samples from a player's recent motion and weapon-fire history,
/// faithfully matching `968dc392:viewmodelRenderer.ts::charmInertia()`.
pub fn compute_charm_impulses(
    motion_history: &[CharmMotionSample],
    fire_history: &[CharmFireSample],
    tick: f64,
    tick_rate: f64,
    out: &mut Vec<CharmImpulseSample>,
) {
    out.clear();
    let safe_rate = tick_rate.max(1.0);
    let oldest = tick - f64::from(CHARM_INERTIA_HISTORY_SECONDS) * safe_rate;

    // Locate latest motion sample at or before `tick`.
    let Some(last) = motion_history.iter().rposition(|s| s.tick <= tick) else {
        return;
    };
    let latest = motion_history[last];
    if !latest.alive {
        return;
    }
    let equipped = |s: &CharmMotionSample| -> bool {
        s.alive && s.weapon_item == latest.weapon_item
    };

    let mut first = last;
    let mut idx = last;
    while idx > 0 {
        let cur = motion_history[idx];
        let prev = motion_history[idx - 1];
        let age = ((tick - cur.tick) / safe_rate) as f32;
        let dt = ((cur.tick - prev.tick) / safe_rate) as f32;
        if cur.tick <= oldest
            || dt <= 0.0
            || dt > CHARM_INERTIA_MAX_DT_SECONDS
            || !equipped(&prev)
            || !equipped(&cur)
        {
            break;
        }
        first = idx - 1;

        let yaw = cur.yaw.to_radians();
        let turn = (cur.yaw - prev.yaw + 180.0).rem_euclid(360.0) - 180.0;
        let lateral = turn.clamp(
            -CHARM_INERTIA_MAX_YAW_RATE_DEG_PER_SEC * dt,
            CHARM_INERTIA_MAX_YAW_RATE_DEG_PER_SEC * dt,
        ) * CHARM_INERTIA_LATERAL_GAIN;
        let forward = (cur.pitch - prev.pitch).clamp(
            -CHARM_INERTIA_MAX_PITCH_RATE_DEG_PER_SEC * dt,
            CHARM_INERTIA_MAX_PITCH_RATE_DEG_PER_SEC * dt,
        ) * CHARM_INERTIA_FORWARD_GAIN;

        let mut impulse = Vec3::new(
            lateral * yaw.sin() + forward * yaw.cos(),
            0.0,
            lateral * yaw.cos() - forward * yaw.sin(),
        );

        if idx >= 2 {
            let before_sample = motion_history[idx - 2];
            let prev_dt = ((prev.tick - before_sample.tick) / safe_rate) as f32;
            if equipped(&before_sample)
                && prev_dt > 0.0
                && prev_dt <= CHARM_INERTIA_MAX_DT_SECONDS
            {
                let accel_axis = |axis: usize| -> f32 {
                    let vel = (cur.position[axis] - prev.position[axis]) / dt;
                    let before_vel = (prev.position[axis] - before_sample.position[axis]) / prev_dt;
                    if vel.abs().max(before_vel.abs()) > CHARM_INERTIA_TELEPORT_SPEED_THRESHOLD {
                        return 0.0;
                    }
                    (vel - before_vel).clamp(-CHARM_INERTIA_ACCEL_CLAMP, CHARM_INERTIA_ACCEL_CLAMP)
                        * CHARM_INERTIA_ACCEL_GAIN
                };
                // Map Source Z-up (x, y, z) to renderer Y-up (x, z, -y) with inertial sign.
                impulse.x -= accel_axis(0);
                impulse.y -= accel_axis(2);
                impulse.z += accel_axis(1);
            }
        }

        out.push(CharmImpulseSample {
            age_sec: age,
            impulse,
        });
        idx -= 1;
    }

    let since = oldest.max(motion_history[first].tick);
    for shot in fire_history.iter().rev() {
        if shot.tick > tick {
            continue;
        }
        if shot.tick < since {
            break;
        }
        if shot.weapon_item.is_some()
            && latest.weapon_item.is_some()
            && shot.weapon_item != latest.weapon_item
        {
            continue;
        }
        let age = ((tick - shot.tick) / safe_rate) as f32;
        let yaw = shot.yaw.to_radians();
        out.push(CharmImpulseSample {
            age_sec: age,
            impulse: Vec3::new(
                CHARM_INERTIA_RECOIL_GAIN * yaw.cos(),
                0.0,
                -CHARM_INERTIA_RECOIL_GAIN * yaw.sin(),
            ),
        });
    }
}

#[derive(Debug, Default)]
struct PlayerCharmHistory {
    motion: VecDeque<CharmMotionSample>,
    fires: VecDeque<CharmFireSample>,
    motion_scratch: Vec<CharmMotionSample>,
    fire_scratch: Vec<CharmFireSample>,
    impulses: Vec<CharmImpulseSample>,
}

/// Scrub-safe per-player tracker that buffers recent motion & weapon fire events and produces
/// `CharmImpulseSample` slices for both first-person viewmodel and third-person world charms.
#[derive(Debug, Default)]
pub struct CharmInertiaTracker {
    round_id: Option<u32>,
    last_tick: Option<f64>,
    players: HashMap<String, PlayerCharmHistory>,
}

impl CharmInertiaTracker {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.players.clear();
        self.round_id = None;
        self.last_tick = None;
    }

    /// Resets buffered histories on round change or backward seek so scrubbing stays deterministic.
    pub fn sync_timeline(&mut self, tick: f64, round_id: Option<u32>) {
        if round_id.is_some() && self.round_id.is_some() && round_id != self.round_id {
            self.players.clear();
        }
        self.round_id = round_id;
        if let Some(prev) = self.last_tick
            && tick < prev - 1e-4
        {
            self.players.clear();
        }
        self.last_tick = Some(tick);
    }

    /// Appends a player motion sample and refreshes that player's cached impulse slice at `sample.tick`.
    pub fn record_sample(
        &mut self,
        player_id: &str,
        sample: CharmMotionSample,
        tick_rate: f64,
    ) {
        let safe_rate = tick_rate.max(1.0);
        self.last_tick = Some(self.last_tick.map_or(sample.tick, |prev| prev.max(sample.tick)));
        let cutoff = sample.tick - f64::from(CHARM_INERTIA_HISTORY_SECONDS) * 2.0 * safe_rate;
        let hist = self.players.entry(player_id.to_owned()).or_default();

        if let Some(back) = hist.motion.back_mut() {
            if (back.tick - sample.tick).abs() < 1e-4 {
                *back = sample;
            } else if sample.tick > back.tick {
                hist.motion.push_back(sample);
            } else {
                hist.motion.clear();
                hist.fires.clear();
                hist.motion.push_back(sample);
            }
        } else {
            hist.motion.push_back(sample);
        }
        while hist.motion.front().is_some_and(|s| s.tick < cutoff) {
            hist.motion.pop_front();
        }
        while hist.fires.front().is_some_and(|s| s.tick < cutoff) {
            hist.fires.pop_front();
        }

        hist.motion_scratch.clear();
        hist.motion_scratch.extend(hist.motion.iter().copied());
        hist.fire_scratch.clear();
        hist.fire_scratch.extend(hist.fires.iter().copied());
        compute_charm_impulses(
            &hist.motion_scratch,
            &hist.fire_scratch,
            sample.tick,
            safe_rate,
            &mut hist.impulses,
        );
    }

    /// Records a weapon-fire recoil event for `player_id` and updates cached impulses if motion exists.
    pub fn record_fire(&mut self, player_id: &str, fire: CharmFireSample, tick_rate: f64) {
        let safe_rate = tick_rate.max(1.0);
        let cutoff = fire.tick - f64::from(CHARM_INERTIA_HISTORY_SECONDS) * 2.0 * safe_rate;
        let hist = self.players.entry(player_id.to_owned()).or_default();
        if hist
            .fires
            .iter()
            .any(|f| (f.tick - fire.tick).abs() < 1e-4 && f.weapon_item == fire.weapon_item)
        {
            return;
        }
        hist.fires.push_back(fire);
        while hist.fires.front().is_some_and(|s| s.tick < cutoff) {
            hist.fires.pop_front();
        }
        if let Some(latest_tick) = hist.motion.back().map(|m| m.tick) {
            hist.motion_scratch.clear();
            hist.motion_scratch.extend(hist.motion.iter().copied());
            hist.fire_scratch.clear();
            hist.fire_scratch.extend(hist.fires.iter().copied());
            compute_charm_impulses(
                &hist.motion_scratch,
                &hist.fire_scratch,
                latest_tick,
                safe_rate,
                &mut hist.impulses,
            );
        }
    }

    /// Returns the most recently computed impulse samples for `player_id` (suitable for viewmodels).
    #[must_use]
    pub fn impulses_for_player(&self, player_id: &str) -> &[CharmImpulseSample] {
        self.players
            .get(player_id)
            .map_or(&[], |h| h.impulses.as_slice())
    }

    /// Returns the accumulated world-space inertial acceleration vector for `player_id`
    /// (suitable for third-person world weapon `CharmSwingSolver::evaluate_delta`).
    #[must_use]
    pub fn accumulated_impulse(&self, player_id: &str) -> Vec3 {
        CharmSwingSolver::accumulate_inertia(self.impulses_for_player(player_id))
    }
}

/// Pendulum swing solver with receiver mount-plane clearance for `vibe_charm_swing` accessories.
#[derive(Debug, Clone)]
pub struct CharmSwingSolver {
    pub bone_index: usize,
    pub parent_bone: Option<usize>,
    anchor: Vec3,
    rest_dir: Vec3,
    mount_plane: Option<(Vec3, f32)>,
    protected_vertices: Vec<Vec3>,
}

impl CharmSwingSolver {
    /// Builds a [`CharmSwingSolver`] from the weapon's charm bone and receiver triangles.
    #[must_use]
    pub fn from_model(
        model: &NativeSkinnedModel,
        bone_index: usize,
        inverse_binds: &[Mat4],
    ) -> Option<Self> {
        let inv = *inverse_binds.get(bone_index)?;
        let bind = inv.inverse();
        let anchor = bind.w_axis.truncate();
        let rest_dir = bind.transform_vector3(Vec3::NEG_Z).normalize_or_zero();
        if rest_dir.length_squared() < 1e-6 {
            return None;
        }
        let parent_bone = model.bones.get(bone_index).and_then(|b| b.parent);
        let bone_u8 = u8::try_from(bone_index).ok()?;

        let mut protected_vertices = Vec::new();
        let ring_sq = CHARM_PROTECTED_RING_RADIUS * CHARM_PROTECTED_RING_RADIUS;
        for (vi, pos) in model.positions.iter().enumerate() {
            if model.joints.get(vi).is_some_and(|j| j[0] == bone_u8) {
                let p = Vec3::from_array(*pos);
                if p.distance_squared(anchor) > ring_sq {
                    protected_vertices.push(p);
                }
            }
        }

        // Locate nearest receiver triangle plane so the charm never clips inside the gun body.
        let mut nearest_sq = CHARM_MOUNT_PLANE_MAX_DIST * CHARM_MOUNT_PLANE_MAX_DIST;
        let mut mount_plane = None;
        for tri in model.indices.as_chunks::<3>().0 {
            let i0 = tri[0] as usize;
            if model.joints.get(i0).is_some_and(|j| j[0] == bone_u8) {
                continue;
            }
            let (Some(&p0), Some(&p1), Some(&p2)) = (
                model.positions.get(i0),
                model.positions.get(tri[1] as usize),
                model.positions.get(tri[2] as usize),
            ) else {
                continue;
            };
            let a = Vec3::from_array(p0);
            let b = Vec3::from_array(p1);
            let c = Vec3::from_array(p2);
            let n = (b - a).cross(c - a);
            let n_len = n.length();
            if n_len < 1e-6 {
                continue;
            }
            let unit_n = n / n_len;
            let closest = closest_point_on_triangle(anchor, a, b, c);
            let d_sq = closest.distance_squared(anchor);
            if d_sq < nearest_sq {
                nearest_sq = d_sq;
                mount_plane = Some((unit_n, -unit_n.dot(closest)));
            }
        }

        Some(Self {
            bone_index,
            parent_bone,
            anchor,
            rest_dir,
            mount_plane,
            protected_vertices,
        })
    }

    /// Evaluates the local delta transform for the charm bone given world-space inertia and
    /// the weapon parent's world transform (`weapon_world * parent_bone_world`).
    #[must_use]
    pub fn evaluate_delta(&self, parent_to_world: Mat4, inertia_world: Vec3) -> Mat4 {
        let world_to_bind = parent_to_world.inverse();
        let mut gravity = inertia_world;
        gravity.y = (gravity.y - 1.0).min(CHARM_MIN_GRAVITY_Y);
        let desired = world_to_bind
            .transform_vector3(gravity)
            .normalize_or_zero();
        if desired.length_squared() < 1e-6 {
            return Mat4::IDENTITY;
        }
        let mut swing = Quat::from_rotation_arc(self.rest_dir, desired);
        let angle = swing.angle_between(Quat::IDENTITY);
        if angle > CHARM_LIMIT_RAD {
            swing = Quat::IDENTITY.slerp(swing, CHARM_LIMIT_RAD / angle);
        }
        if let Some((plane_n, plane_d)) = self.mount_plane
            && !self.clears_mount(swing, plane_n, plane_d)
        {
            let mut lo = 0.0f32;
            let mut hi = 1.0f32;
            for _ in 0..CHARM_BISECTION_STEPS {
                let mid = f32::midpoint(lo, hi);
                if self.clears_mount(Quat::IDENTITY.slerp(swing, mid), plane_n, plane_d) {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            swing = Quat::IDENTITY.slerp(swing, lo);
        }
        let rotated_anchor = swing * self.anchor;
        Mat4::from_rotation_translation(swing, self.anchor - rotated_anchor)
    }

    /// Accumulates world-space inertial acceleration from recent turn/accel/recoil impulses.
    #[must_use]
    pub fn accumulate_inertia(samples: &[CharmImpulseSample]) -> Vec3 {
        let mut out = Vec3::ZERO;
        for s in samples {
            out += s.impulse * charm_spring_response(s.age_sec);
        }
        out
    }

    fn clears_mount(&self, rot: Quat, plane_n: Vec3, plane_d: f32) -> bool {
        for &v in &self.protected_vertices {
            let bind_dist = plane_n.dot(v) + plane_d;
            let moved = rot * (v - self.anchor) + self.anchor;
            let moved_dist = plane_n.dot(moved) + plane_d;
            if moved_dist < bind_dist.min(0.0) - CHARM_MOUNT_CLEARANCE_EPS {
                return false;
            }
        }
        true
    }
}

// ---------------------------------------------------------------------------
// Bounded LRU GPU Cosmetic Model Cache
// ---------------------------------------------------------------------------

/// Cache key for custom CS2 agents and 4-layer `.vcompmat` custom gloves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AgentCacheKey {
    pub character_def: u16,
    pub mesh_group_mask: Option<u64>,
    /// `(glove_item_def, paint_kit, seed, wear_bits)` — wear quantized to `f32::to_bits` at 0.01 precision.
    pub glove: Option<(u16, u32, u32, u32)>,
    pub first_person: bool,
}

impl AgentCacheKey {
    #[must_use]
    pub fn new(
        character_def: u16,
        mesh_group_mask: Option<u64>,
        glove: Option<(u16, u32, u32, f32)>,
        first_person: bool,
    ) -> Self {
        let quantized = glove.map(|(item, kit, seed, wear)| {
            let q = ((wear.clamp(0.0, 1.0) * 100.0).round() / 100.0).to_bits();
            (item, kit, seed, q)
        });
        Self {
            character_def,
            mesh_group_mask,
            glove: quantized,
            first_person,
        }
    }
}

/// Cache key for CS2 weapon skins, 5-slot stickers, StatTrak, NameTag, and Charms.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct WeaponCacheKey {
    pub item_def: u16,
    /// `(paint_kit, seed, quantized_wear_bits)`.
    pub paint: Option<(u32, u32, u32)>,
    pub stickers: [Option<[u32; 7]>; 5],
    pub stattrak: bool,
    pub nametag: bool,
    pub charm: Option<(u32, Option<[u32; 3]>)>,
    pub first_person: bool,
}

impl WeaponCacheKey {
    #[allow(clippy::too_many_arguments)]
    #[must_use]
    pub fn new(
        item_def: u16,
        paint: Option<(u32, u32, f32)>,
        stickers: [Option<[u32; 7]>; 5],
        stattrak: bool,
        nametag: bool,
        charm: Option<(u32, Option<[f32; 3]>)>,
        first_person: bool,
    ) -> Self {
        let q_paint = paint.map(|(kit, seed, wear)| {
            let q = ((wear.clamp(0.0, 1.0) * 100.0).round() / 100.0).to_bits();
            (kit, seed, q)
        });
        let q_charm = charm.map(|(id, anchor)| (id, anchor.map(|a| a.map(f32::to_bits))));
        Self {
            item_def,
            paint: q_paint,
            stickers,
            stattrak,
            nametag,
            charm: q_charm,
            first_person,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum CosmeticKey {
    Agent(AgentCacheKey),
    Weapon(WeaponCacheKey),
}

/// Bounded LRU cache of GPU-uploaded custom agents, gloves, and decorated weapons.
#[derive(Debug)]
pub struct ActorCosmeticsCache {
    capacity: usize,
    entries: HashMap<CosmeticKey, GpuCosmeticModel>,
    lru_order: VecDeque<CosmeticKey>,
}

impl ActorCosmeticsCache {
    #[must_use]
    pub fn new(capacity: usize) -> Self {
        let cap = capacity.max(8);
        Self {
            capacity: cap,
            entries: HashMap::with_capacity(cap),
            lru_order: VecDeque::with_capacity(cap),
        }
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    #[must_use]
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.lru_order.clear();
    }

    /// Rebinds every cached cosmetic model to the active map BRDF LUT & local parallax IBL.
    pub fn rebind_all_ibl(&mut self, device: &wgpu::Device, pipelines: &ActorPbrPipelines) {
        for model in self.entries.values_mut() {
            model.rebind_ibl(device, pipelines);
        }
    }

    #[must_use]
    pub fn peek_agent(&self, key: AgentCacheKey) -> Option<&GpuCosmeticModel> {
        self.entries.get(&CosmeticKey::Agent(key))
    }

    #[must_use]
    pub fn peek_weapon(&self, key: WeaponCacheKey) -> Option<&GpuCosmeticModel> {
        self.entries.get(&CosmeticKey::Weapon(key))
    }

    #[must_use]
    pub fn get_agent(&mut self, key: AgentCacheKey) -> Option<&GpuCosmeticModel> {
        let ck = CosmeticKey::Agent(key);
        if self.entries.contains_key(&ck) {
            self.touch(ck);
            self.entries.get(&ck)
        } else {
            None
        }
    }

    #[must_use]
    pub fn get_agent_mut(&mut self, key: AgentCacheKey) -> Option<&mut GpuCosmeticModel> {
        let ck = CosmeticKey::Agent(key);
        if self.entries.contains_key(&ck) {
            self.touch(ck);
            self.entries.get_mut(&ck)
        } else {
            None
        }
    }

    #[must_use]
    pub fn get_weapon(&mut self, key: WeaponCacheKey) -> Option<&GpuCosmeticModel> {
        let ck = CosmeticKey::Weapon(key);
        if self.entries.contains_key(&ck) {
            self.touch(ck);
            self.entries.get(&ck)
        } else {
            None
        }
    }

    #[must_use]
    pub fn get_weapon_mut(&mut self, key: WeaponCacheKey) -> Option<&mut GpuCosmeticModel> {
        let ck = CosmeticKey::Weapon(key);
        if self.entries.contains_key(&ck) {
            self.touch(ck);
            self.entries.get_mut(&ck)
        } else {
            None
        }
    }

    pub fn insert_agent(&mut self, key: AgentCacheKey, model: GpuCosmeticModel) {
        self.insert_inner(CosmeticKey::Agent(key), model);
    }

    pub fn insert_weapon(&mut self, key: WeaponCacheKey, model: GpuCosmeticModel) {
        self.insert_inner(CosmeticKey::Weapon(key), model);
    }

    /// Loads (or returns cached) a custom CS2 agent + optional custom gloves on demand.
    pub fn get_or_load_agent(
        &mut self,
        gpu: &GpuContext,
        pipelines: &ActorPbrPipelines,
        store: &Cs2AssetStore,
        key: AgentCacheKey,
    ) -> AssetResult<&mut GpuCosmeticModel> {
        let ck = CosmeticKey::Agent(key);
        if self.entries.contains_key(&ck) {
            self.touch(ck);
        } else {
            let glove = key
                .glove
                .map(|(item, kit, seed, wear_bits)| (item, kit, seed, f32::from_bits(wear_bits)));
            let native = store.load_native_agent(
                key.character_def,
                key.mesh_group_mask,
                glove,
                key.first_person,
            )?;
            let uploaded = GpuCosmeticModel::upload(gpu, pipelines, &native, false);
            self.insert_inner(ck, uploaded);
        }
        Ok(self.entries.get_mut(&ck).expect("entry present after insert"))
    }

    /// Loads (or returns cached) a custom CS2 weapon with skins, 5-slot stickers, StatTrak,
    /// NameTag, and Charm on demand.
    pub fn get_or_load_weapon(
        &mut self,
        gpu: &GpuContext,
        pipelines: &ActorPbrPipelines,
        store: &Cs2AssetStore,
        key: WeaponCacheKey,
    ) -> AssetResult<&mut GpuCosmeticModel> {
        let ck = CosmeticKey::Weapon(key);
        if self.entries.contains_key(&ck) {
            self.touch(ck);
        } else {
            let paint = key
                .paint
                .map(|(kit, seed, wear_bits)| (kit, seed, f32::from_bits(wear_bits)));
            let charm = key
                .charm
                .map(|(id, anchor)| (id, anchor.map(|a| a.map(f32::from_bits))));
            let native = store.load_native_weapon(
                key.item_def,
                paint,
                key.stickers,
                key.stattrak,
                key.nametag,
                charm,
                key.first_person,
            )?;
            let uploaded = GpuCosmeticModel::upload(gpu, pipelines, &native, true);
            self.insert_inner(ck, uploaded);
        }
        Ok(self.entries.get_mut(&ck).expect("entry present after insert"))
    }

    fn touch(&mut self, key: CosmeticKey) {
        if let Some(pos) = self.lru_order.iter().position(|k| *k == key) {
            self.lru_order.remove(pos);
        }
        self.lru_order.push_back(key);
    }

    fn insert_inner(&mut self, key: CosmeticKey, model: GpuCosmeticModel) {
        if let std::collections::hash_map::Entry::Occupied(mut occupied) = self.entries.entry(key) {
            occupied.insert(model);
            self.touch(key);
            return;
        }
        while self.entries.len() >= self.capacity {
            if let Some(oldest) = self.lru_order.pop_front() {
                self.entries.remove(&oldest);
            } else {
                break;
            }
        }
        self.entries.insert(key, model);
        self.lru_order.push_back(key);
    }
}

struct ActorIblMeta {
    has_ibl: bool,
    origin: [f32; 3],
    cell_size: f32,
    dims: [u32; 3],
    columns: u32,
    max_mip: f32,
    probe_count: usize,
}

fn upload_actor_local_ibl(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    ibl: Option<&NativeLocalIbl>,
) -> (
    wgpu::TextureView,
    wgpu::TextureView,
    wgpu::Buffer,
    wgpu::Buffer,
    ActorIblMeta,
) {
    let dummy_probe = [GpuReflectionProbe::zeroed()];
    let dummy_idx = [0u32];

    let Some(ibl) = ibl.filter(|i| !i.mips.is_empty() && !i.probes.is_empty()) else {
        let atlas = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("actor-ibl-fallback-atlas"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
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
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4),
                rows_per_image: Some(1),
            },
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        let grid = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("actor-ibl-fallback-grid"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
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
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(8),
                rows_per_image: Some(1),
            },
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        let idx_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("actor-ibl-fallback-indices"),
            contents: bytemuck::cast_slice(&dummy_idx),
            usage: wgpu::BufferUsages::STORAGE,
        });
        let probe_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("actor-ibl-fallback-probes"),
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
            ActorIblMeta {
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
        label: Some("actor-ibl-octahedral-atlas"),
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

    let [dx, dy, dz] = ibl.lookup_grid.dimensions;
    let (gx, gy, gz) = (dx.max(1), dy.max(1), dz.max(1));
    let total_cells = (gx * gy * gz) as usize;
    let mut cell_data = vec![[0u32; 2]; total_cells];
    let copy_len = cell_data.len().min(ibl.lookup_grid.cells.len());
    cell_data[..copy_len].copy_from_slice(&ibl.lookup_grid.cells[..copy_len]);
    let grid = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("actor-ibl-lookup-grid-3d"),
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

    let probe_indices: Vec<u32> = if ibl.lookup_grid.probe_indices.is_empty() {
        vec![0u32]
    } else {
        ibl.lookup_grid
            .probe_indices
            .iter()
            .map(|&i| u32::from(i))
            .collect()
    };
    let probe_indices_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("actor-ibl-probe-indices"),
        contents: bytemuck::cast_slice(&probe_indices),
        usage: wgpu::BufferUsages::STORAGE,
    });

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
        label: Some("actor-ibl-probes-ssbo"),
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
        ActorIblMeta {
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

fn upload_actor_brdf_lut(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    lut: Option<&NativeBrdfLut>,
) -> (wgpu::TextureView, bool) {
    if let Some(lut) = lut {
        let expected = (lut.edge * lut.edge * 4) as usize;
        if lut.edge >= 2 && lut.data.len() >= expected {
            let tex = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("actor-brdf-lut-rg16f"),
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

    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("actor-brdf-fallback"),
        size: wgpu::Extent3d {
            width: 1,
            height: 1,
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
    // Half-float (0.0, 1.0) = [0x0000, 0x3C00]
    let fallback_rg: [u16; 2] = [0x0000, 0x3C00];
    queue.write_texture(
        tex.as_image_copy(),
        bytemuck::cast_slice(&fallback_rg),
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(4),
            rows_per_image: Some(1),
        },
        wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
    );
    (tex.create_view(&wgpu::TextureViewDescriptor::default()), false)
}

// ---------------------------------------------------------------------------
// Internal geometry, sticker array, and eye helpers
// ---------------------------------------------------------------------------

struct StickerArrayUpload {
    data_view: wgpu::TextureView,
    color_view: wgpu::TextureView,
    proj_size: [u32; 2],
    count: u32,
    levels: [[f32; 4]; MAX_STICKER_FINISHES],
    meta: [[f32; 4]; MAX_STICKER_FINISHES],
    extra: [[f32; 4]; MAX_STICKER_FINISHES],
}

fn upload_sticker_arrays(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    model: &NativeSkinnedModel,
    descriptor_idx: usize,
) -> Option<StickerArrayUpload> {
    let desc_tex = model.textures.get(descriptor_idx)?;
    let desc_mip = desc_tex.mips.first()?;
    if desc_mip.width != STICKER_DESCRIPTOR_WIDTH || desc_mip.height == 0 {
        return None;
    }
    let finish_count = (desc_mip.height as usize).min(MAX_STICKER_FINISHES);
    let bytes = &desc_mip.data;

    let read_f32 = |row: usize, lane: usize| -> f32 {
        let off = (row * (STICKER_DESCRIPTOR_WIDTH as usize) + lane) * 4;
        if off + 4 <= bytes.len() {
            f32::from_le_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]])
        } else {
            0.0
        }
    };

    let mut next_idx = descriptor_idx + 1;
    let mut next_rgba = || -> Option<&NativeTexture> {
        let t = model.textures.get(next_idx)?;
        next_idx += 1;
        (t.encoding == Encoding::Rgba8 && !t.mips.is_empty()).then_some(t)
    };

    let mut projections: Vec<&NativeTexture> = Vec::with_capacity(finish_count);
    let mut flakes: Vec<&NativeTexture> = Vec::new();
    let mut colors: Vec<&NativeTexture> = Vec::with_capacity(finish_count);

    let mut levels = [[0.0f32; 4]; MAX_STICKER_FINISHES];
    let mut meta = [[0.0f32; 4]; MAX_STICKER_FINISHES];
    let mut extra = [[0.0f32; 4]; MAX_STICKER_FINISHES];

    for row in 0..finish_count {
        let kind = read_f32(row, 0);
        let boost = read_f32(row, 1);
        let lo = read_f32(row, 2);
        let exp = read_f32(row, 3);
        let hi = read_f32(row, 4);
        levels[row] = [lo, exp, hi, boost];

        let proj = next_rgba()?;
        projections.push(proj);
        let authored = next_rgba()?;
        let a_mip = &authored.mips[0];

        if kind < 0.5 {
            // Holo sticker finish.
            colors.push(authored);
            let boost_factor = read_f32(row, 5);
            let inv_bf = if boost_factor.abs() > 1e-6 {
                1.0 / boost_factor
            } else {
                0.0
            };
            meta[row] = [a_mip.width as f32, a_mip.height as f32, inv_bf, read_f32(row, 6)];
            extra[row] = [0.0, 0.0, a_mip.width as f32, a_mip.height as f32];
        } else {
            // Glitter sticker finish.
            let color = next_rgba()?;
            let c_mip = &color.mips[0];
            let flake_layer = finish_count + flakes.len();
            flakes.push(authored);
            colors.push(color);
            let glitter_scale = if model.role == NativeModelRole::FirstPerson {
                1.0
            } else {
                0.5
            };
            meta[row] = [
                a_mip.width as f32,
                a_mip.height as f32,
                glitter_scale * read_f32(row, 6),
                read_f32(row, 7),
            ];
            extra[row] = [1.0, flake_layer as f32, c_mip.width as f32, c_mip.height as f32];
        }
    }

    let proj_size = [projections[0].mips[0].width, projections[0].mips[0].height];
    let mut data_layers = projections;
    data_layers.extend(flakes);
    let data_view = upload_rgba_texture_array(device, queue, &data_layers, false)?;
    let color_view = upload_rgba_texture_array(device, queue, &colors, true)?;

    Some(StickerArrayUpload {
        data_view,
        color_view,
        proj_size,
        count: finish_count as u32,
        levels,
        meta,
        extra,
    })
}

fn upload_rgba_texture_array(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    layers: &[&NativeTexture],
    srgb: bool,
) -> Option<wgpu::TextureView> {
    if layers.is_empty() {
        return None;
    }
    let width = layers.iter().map(|l| l.mips[0].width).max()?.max(1);
    let height = layers.iter().map(|l| l.mips[0].height).max()?.max(1);
    let layer_count = layers.len() as u32;
    let format = if srgb {
        wgpu::TextureFormat::Rgba8UnormSrgb
    } else {
        wgpu::TextureFormat::Rgba8Unorm
    };
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("sticker-finish-array"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: layer_count,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: Some(wgpu::TextureViewDimension::D2Array),
    });

    let mut tiled = vec![0u8; (width * height * 4) as usize];
    for (idx, layer) in layers.iter().enumerate() {
        let mip = &layer.mips[0];
        let lw = mip.width.max(1) as usize;
        let lh = mip.height.max(1) as usize;
        let w = width as usize;
        let h = height as usize;
        for y in 0..h {
            let src_row = (y % lh) * lw * 4;
            let dst_row = y * w * 4;
            let mut x = 0usize;
            while x < w {
                let copy_px = lw.min(w - x);
                let byte_len = copy_px * 4;
                if src_row + byte_len <= mip.data.len() {
                    tiled[dst_row + x * 4..dst_row + x * 4 + byte_len]
                        .copy_from_slice(&mip.data[src_row..src_row + byte_len]);
                }
                x += lw;
            }
        }
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &tex,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: 0,
                    y: 0,
                    z: idx as u32,
                },
                aspect: wgpu::TextureAspect::All,
            },
            &tiled,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 4),
                rows_per_image: Some(height),
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
    }

    Some(tex.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::D2Array),
        ..Default::default()
    }))
}

fn create_fallback_2d_array(device: &wgpu::Device, queue: &wgpu::Queue) -> wgpu::TextureView {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("fallback-2d-array"),
        size: wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: Some(wgpu::TextureViewDimension::D2Array),
    });
    queue.write_texture(
        tex.as_image_copy(),
        &[0u8, 0, 0, 0],
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(4),
            rows_per_image: Some(1),
        },
        wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
    );
    tex.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::D2Array),
        ..Default::default()
    })
}

fn detect_eye_rig(
    bone_names: &[String],
    inverse_binds: &[Mat4],
    materials: &[NativeActorMaterial],
) -> Option<EyeRigIndices> {
    if !materials.iter().any(|m| m.eyeballs.is_some()) {
        return None;
    }
    let left_bone = bone_names
        .iter()
        .position(|n| n.eq_ignore_ascii_case("eyeball_l"))?;
    let right_bone = bone_names
        .iter()
        .position(|n| n.eq_ignore_ascii_case("eyeball_r"))?;
    let target_bone = bone_names
        .iter()
        .position(|n| n.eq_ignore_ascii_case("eye_target"));
    let left_bind = inverse_binds.get(left_bone).copied()?.inverse();
    let right_bind = inverse_binds.get(right_bone).copied()?.inverse();
    let target_bind = target_bone
        .and_then(|tb| inverse_binds.get(tb).copied())
        .map_or(Mat4::IDENTITY, |m| m.inverse());
    Some(EyeRigIndices {
        left_bone,
        right_bone,
        target_bone,
        left_bind,
        right_bind,
        target_bind,
    })
}

fn compute_welded_smooth_normals(positions: &[[f32; 3]], indices: &[u32]) -> Vec<[f32; 3]> {
    let mut places: HashMap<[u32; 3], usize> = HashMap::with_capacity(positions.len());
    let mut welded = Vec::with_capacity(positions.len());
    let mut vertex_to_welded = Vec::with_capacity(positions.len());
    for &pos in positions {
        let key = pos.map(f32::to_bits);
        let idx = *places.entry(key).or_insert_with(|| {
            let id = welded.len();
            welded.push(Vec3::from_array(pos));
            id
        });
        vertex_to_welded.push(idx);
    }
    let mut accum = vec![Vec3::ZERO; welded.len()];
    for tri in indices.as_chunks::<3>().0 {
        let (Some(&wa), Some(&wb), Some(&wc)) = (
            vertex_to_welded.get(tri[0] as usize),
            vertex_to_welded.get(tri[1] as usize),
            vertex_to_welded.get(tri[2] as usize),
        ) else {
            continue;
        };
        let n = (welded[wb] - welded[wa]).cross(welded[wc] - welded[wa]);
        accum[wa] += n;
        accum[wb] += n;
        accum[wc] += n;
    }
    let unit: Vec<[f32; 3]> = accum
        .into_iter()
        .map(|n| {
            let len = n.length();
            if len > 1e-6 {
                (n / len).to_array()
            } else {
                [0.0, 0.0, 1.0]
            }
        })
        .collect();
    vertex_to_welded.into_iter().map(|i| unit[i]).collect()
}

fn compute_vertex_tangents(
    positions: &[[f32; 3]],
    normals: &[[f32; 3]],
    uvs: &[[f32; 2]],
    indices: &[u32],
) -> Vec<[f32; 4]> {
    let n = positions.len();
    let mut tan1 = vec![Vec3::ZERO; n];
    let mut tan2 = vec![Vec3::ZERO; n];

    for tri in indices.as_chunks::<3>().0 {
        let (i0, i1, i2) = (tri[0] as usize, tri[1] as usize, tri[2] as usize);
        if i0 >= n || i1 >= n || i2 >= n {
            continue;
        }
        let p0 = Vec3::from_array(positions[i0]);
        let p1 = Vec3::from_array(positions[i1]);
        let p2 = Vec3::from_array(positions[i2]);
        let uv0 = uvs.get(i0).copied().unwrap_or([0.0, 0.0]);
        let uv1 = uvs.get(i1).copied().unwrap_or([0.0, 0.0]);
        let uv2 = uvs.get(i2).copied().unwrap_or([0.0, 0.0]);

        let e1 = p1 - p0;
        let e2 = p2 - p0;
        let du1 = uv1[0] - uv0[0];
        let dv1 = uv1[1] - uv0[1];
        let du2 = uv2[0] - uv0[0];
        let dv2 = uv2[1] - uv0[1];
        let det = du1 * dv2 - du2 * dv1;
        if det.abs() < 1e-8 {
            continue;
        }
        let r = 1.0 / det;
        let sdir = (e1 * dv2 - e2 * dv1) * r;
        let tdir = (e2 * du1 - e1 * du2) * r;
        for idx in [i0, i1, i2] {
            tan1[idx] += sdir;
            tan2[idx] += tdir;
        }
    }

    (0..n)
        .map(|i| {
            let norm = Vec3::from_array(normals.get(i).copied().unwrap_or([0.0, 0.0, 1.0]))
                .normalize_or_zero();
            let t = tan1[i] - norm * norm.dot(tan1[i]);
            let len = t.length();
            if len > 1e-6 {
                let tu = t / len;
                let hand = if norm.cross(tu).dot(tan2[i]) < 0.0 {
                    -1.0
                } else {
                    1.0
                };
                [tu.x, tu.y, tu.z, hand]
            } else {
                let up = if norm.z.abs() > 0.9 { Vec3::X } else { Vec3::Z };
                let fallback = up.cross(norm).normalize_or_zero();
                [fallback.x, fallback.y, fallback.z, 1.0]
            }
        })
        .collect()
}

fn closest_point_on_triangle(pt: Vec3, v0: Vec3, v1: Vec3, v2: Vec3) -> Vec3 {
    let ab = v1 - v0;
    let ac = v2 - v0;
    let ap = pt - v0;
    let d1 = ab.dot(ap);
    let d2 = ac.dot(ap);
    if d1 <= 0.0 && d2 <= 0.0 {
        return v0;
    }
    let bp = pt - v1;
    let d3 = ab.dot(bp);
    let d4 = ac.dot(bp);
    if d3 >= 0.0 && d4 <= d3 {
        return v1;
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        let bary_v = d1 / (d1 - d3);
        return v0 + ab * bary_v;
    }
    let cp = pt - v2;
    let d5 = ab.dot(cp);
    let d6 = ac.dot(cp);
    if d6 >= 0.0 && d5 <= d6 {
        return v2;
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        let bary_w = d2 / (d2 - d6);
        return v0 + ac * bary_w;
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        let bary_w = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        return v1 + (v2 - v1) * bary_w;
    }
    let denom = 1.0 / (va + vb + vc).max(1e-8);
    let bary_v = vb * denom;
    let bary_w = vc * denom;
    v0 + ab * bary_v + ac * bary_w
}

fn rows3x4_to_mat4(rows: [[f32; 4]; 3]) -> Mat4 {
    Mat4::from_cols(
        Vec4::new(rows[0][0], rows[1][0], rows[2][0], 0.0),
        Vec4::new(rows[0][1], rows[1][1], rows[2][1], 0.0),
        Vec4::new(rows[0][2], rows[1][2], rows[2][2], 0.0),
        Vec4::new(rows[0][3], rows[1][3], rows[2][3], 1.0),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use vibe_cs_source_assets::{NativeActorBone, NativeActorDraw};

    #[test]
    fn compiles_actor_pbr_and_viewmodel_shadow_pipelines_on_vulkan() {
        let gpu = GpuContext::new(None).expect("headless GPU context");
        let shadow_bgl = crate::shadows_gpu::create_shadow_sample_bgl(&gpu.device);
        let scope = gpu.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let src = format!(
            "{}\n{}",
            include_str!("shaders/actor_pbr.wgsl"),
            crate::shadows_gpu::SHADOW_SAMPLE_WGSL
        );
        let module = gpu.device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("actor-pbr-check"),
            source: wgpu::ShaderSource::Wgsl(src.into()),
        });
        let info = crate::gpu::pollster_block_on(module.get_compilation_info());
        for msg in &info.messages {
            eprintln!("[WGSL {:?}] {:?}: {}", msg.message_type, msg.location, msg.message);
        }
        let err = crate::gpu::pollster_block_on(scope.pop());
        assert!(err.is_none(), "actor_pbr.wgsl validation error: {err:?}");
        let pipelines = ActorPbrPipelines::new(&gpu, &shadow_bgl);
        // Verify all 9 color variants + depth-only shadow pipeline compiled cleanly.
        let v = pipelines.variant(gpu.sample_count);
        let _ = (
            &v.opaque_front,
            &v.opaque_double,
            &v.opaque_left_hand,
            &v.blend_front,
            &v.blend_double,
            &v.blend_left_hand,
            &v.additive_front,
            &v.additive_double,
            &v.additive_left_hand,
            &pipelines.shadow_depth_double,
        );
    }

    #[test]
    fn uploads_cosmetic_model_queries_mdat_attachments_and_lru_evicts() {
        let gpu = GpuContext::new(None).expect("headless GPU context");
        let shadow_bgl = crate::shadows_gpu::create_shadow_sample_bgl(&gpu.device);
        let pipelines = ActorPbrPipelines::new(&gpu, &shadow_bgl);
        let identity_3x4 = [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
        ];
        let synthetic = NativeSkinnedModel {
            role: NativeModelRole::FirstPerson,
            model_path: "weapons/models/ak47/weapon_rif_ak47.vmdl".to_owned(),
            rig: None,
            attachments: vec![NativeModelAttachment {
                name: "muzzle_flash".to_owned(),
                bone_index: 0,
                local_position: [28.0, 0.0, 4.0],
                local_rotation: [0.0, 0.0, 0.0, 1.0],
            }],
            bones: vec![NativeActorBone {
                name: "weapon_hand_r".to_owned(),
                parent: None,
                bind: NativeBoneTransform::IDENTITY,
            }],
            inverse_binds: vec![identity_3x4],
            positions: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            normals: vec![[0.0, 0.0, 1.0]; 3],
            uvs: vec![[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]],
            uvs2: vec![[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]],
            joints: vec![[0; 4]; 3],
            weights: vec![[255, 0, 0, 0]; 3],
            indices: vec![0, 1, 2],
            draws: vec![NativeActorDraw {
                first_index: 0,
                index_count: 3,
                material: 0,
            }],
            materials: vec![NativeActorMaterial {
                albedo: None,
                normal: None,
                normal_roughness_in_blue: false,
                ao: None,
                ao_channel: 0,
                roughness_metalness: None,
                metalness_range: [0.0, 1.0],
                metalness_transition_bias: 1.0,
                metal_from_albedo_alpha: false,
                cloth_sheen: Some([0.8, 0.8, 0.8, 0.5]),
                skin_sss: None,
                anisotropic_gloss: None,
                spherical_anisotropy: None,
                eyeballs: None,
                distance_contrast: Some([0.4, 0.4, 0.4, 1.0]),
                alpha_mode: NativeAlphaMode::Opaque,
                alpha_cutout: false,
                alpha_cutoff: 0.5,
                additive: false,
                unlit: false,
                two_sided: false,
                metalness: 0.2,
                reflectance: 0.04,
                tint: [1.0, 1.0, 1.0, 1.0],
                linear_tint: [1.0, 1.0, 1.0],
                ironsight_opacity: Some(NativeIronsightOpacity::IronsightPower { exponent: 2.0 }),
                label: Some(NativeWeaponLabel::StatTrak),
                sticker_finish_mask: None,
            }],
            textures: Vec::new(),
            attach_inv_bind: identity_3x4,
        };

        let uploaded = GpuCosmeticModel::upload(&gpu, &pipelines, &synthetic, true);
        let root = Mat4::from_translation(Vec3::new(10.0, 20.0, 30.0));
        let muzzle = uploaded
            .world_attachment_matrix("muzzle_flash", &[Mat4::IDENTITY], root)
            .expect("muzzle_flash attachment");
        assert!((muzzle.w_axis.truncate() - Vec3::new(38.0, 20.0, 34.0)).length() < 1e-4);

        // Verify LRU cache eviction at capacity boundary (minimum capacity 8).
        let mut cache = ActorCosmeticsCache::new(8);
        for i in 0..10u16 {
            let key = WeaponCacheKey::new(i, None, [None; 5], false, false, None, true);
            cache.insert_weapon(key, GpuCosmeticModel::upload(&gpu, &pipelines, &synthetic, true));
        }
        assert_eq!(cache.len(), 8);
        let evicted = WeaponCacheKey::new(0, None, [None; 5], false, false, None, true);
        assert!(cache.get_weapon(evicted).is_none());
        let retained = WeaponCacheKey::new(9, None, [None; 5], false, false, None, true);
        assert!(cache.get_weapon(retained).is_some());
    }

    #[test]
    fn charm_spring_response_decays_and_clamps_to_history_window() {
        assert_eq!(charm_spring_response(0.0), 0.0);
        assert!(charm_spring_response(0.08).abs() > 0.3);
        assert!(charm_spring_response(1.2).abs() < 0.01);
        assert_eq!(charm_spring_response(1.5), 0.0);
    }

    #[test]
    fn charm_inertia_tracker_reconstructs_turn_accel_recoil_and_rejects_teleports() {
        let mut tracker = CharmInertiaTracker::new();
        let tick_rate = 64.0;

        // 1. Record smooth motion with yaw turn + acceleration, then a weapon shot.
        tracker.record_sample(
            "p1",
            CharmMotionSample {
                tick: 64.0,
                alive: true,
                position: [0.0, 0.0, 0.0],
                yaw: 0.0,
                pitch: 0.0,
                weapon_item: Some(7),
            },
            tick_rate,
        );
        tracker.record_sample(
            "p1",
            CharmMotionSample {
                tick: 68.0,
                alive: true,
                position: [12.5, 0.0, 0.0], // 200 u/s
                yaw: 20.0,
                pitch: -4.0,
                weapon_item: Some(7),
            },
            tick_rate,
        );
        tracker.record_fire(
            "p1",
            CharmFireSample {
                tick: 68.0,
                weapon_item: Some(7),
                yaw: 20.0,
            },
            tick_rate,
        );
        tracker.record_sample(
            "p1",
            CharmMotionSample {
                tick: 72.0,
                alive: true,
                position: [12.5, 0.0, 0.0], // sudden stop -> -200 u/s accel
                yaw: 30.0,
                pitch: 0.0,
                weapon_item: Some(7),
            },
            tick_rate,
        );
        // Advance slightly so spring response at age > 0 is non-zero.
        tracker.record_sample(
            "p1",
            CharmMotionSample {
                tick: 76.0,
                alive: true,
                position: [12.5, 0.0, 0.0],
                yaw: 30.0,
                pitch: 0.0,
                weapon_item: Some(7),
            },
            tick_rate,
        );

        let impulses = tracker.impulses_for_player("p1");
        assert!(impulses.len() >= 3, "expected motion + recoil impulse samples");
        let acc = tracker.accumulated_impulse("p1");
        assert!(acc.length() > 0.1, "charm inertia must be non-zero after turn/stop/recoil: {acc:?}");

        // 2. Teleport (> 900 u/s) must be rejected from translational accel contribution.
        let mut out = Vec::new();
        let teleport_history = [
            CharmMotionSample {
                tick: 100.0,
                alive: true,
                position: [0.0, 0.0, 0.0],
                yaw: 0.0,
                pitch: 0.0,
                weapon_item: Some(7),
            },
            CharmMotionSample {
                tick: 104.0,
                alive: true,
                position: [0.0, 0.0, 0.0],
                yaw: 0.0,
                pitch: 0.0,
                weapon_item: Some(7),
            },
            CharmMotionSample {
                tick: 108.0,
                alive: true,
                position: [500.0, 0.0, 0.0], // 8000 u/s teleport!
                yaw: 0.0,
                pitch: 0.0,
                weapon_item: Some(7),
            },
        ];
        compute_charm_impulses(&teleport_history, &[], 112.0, tick_rate, &mut out);
        assert!(
            CharmSwingSolver::accumulate_inertia(&out).length() < 1e-5,
            "teleport jump must not inject acceleration impulse"
        );

        // 3. Backward seek resets history cleanly.
        tracker.sync_timeline(32.0, Some(1));
        assert!(tracker.impulses_for_player("p1").is_empty());
        assert_eq!(tracker.accumulated_impulse("p1"), Vec3::ZERO);
    }

    #[test]
    fn binds_map_brdf_lut_and_local_ibl_probes_into_actor_pipelines() {
        use vibe_cs_source_assets::{NativeIblLookupGrid, NativeIblMip, NativeReflectionProbe};

        let gpu = GpuContext::new(None).expect("headless GPU context");
        let shadow_bgl = crate::shadows_gpu::create_shadow_sample_bgl(&gpu.device);
        let mut pipelines = ActorPbrPipelines::new(&gpu, &shadow_bgl);
        assert!(!pipelines.active_ibl().has_local_ibl);
        assert!(!pipelines.active_ibl().has_brdf_lut);

        let brdf = NativeBrdfLut {
            edge: 4,
            data: [0x00, 0x00, 0x00, 0x3C].repeat(16),
        };
        let ibl = NativeLocalIbl {
            slices: 1,
            columns: 1,
            tile_edge: 4,
            mips: vec![NativeIblMip {
                width: 4,
                height: 4,
                tile_edge: 4,
                data: vec![0u8; 4 * 4 * 4],
            }],
            lookup_grid: NativeIblLookupGrid {
                origin: [-256.0, -256.0, -64.0],
                cell_size: 512.0,
                dimensions: [1, 1, 1],
                cells: vec![[0, 1]],
                probe_indices: vec![0],
            },
            probes: vec![NativeReflectionProbe {
                slice: 0,
                origin: [0.0, 0.0, 64.0],
                rows: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                mins: [-256.0, -256.0, -128.0],
                maxs: [256.0, 256.0, 256.0],
                projection_mins: [-256.0, -256.0, -128.0],
                projection_maxs: [256.0, 256.0, 256.0],
                edge_fade: [32.0, 32.0, 32.0],
                priority: 0,
                normalization: None,
            }],
            environment_brdf: Some(brdf.clone()),
        };

        pipelines.set_map_ibl(&gpu, Some(&ibl), Some(&brdf), 5.0);
        assert!(pipelines.active_ibl().has_local_ibl);
        assert!(pipelines.active_ibl().has_brdf_lut);
        assert_eq!(pipelines.active_ibl().probe_count, 1);

        pipelines.clear_map_ibl(&gpu);
        assert!(!pipelines.active_ibl().has_local_ibl);
        assert!(!pipelines.active_ibl().has_brdf_lut);
    }
}
