use bytemuck::{Pod, Zeroable};

use super::sprite_sheet::{create_sheet_bind_group, make_soft_radial_texture};
use crate::{
    gpu::GpuContext,
    pipelines::{DEPTH_FORMAT, HDR_FORMAT},
};

// ── Shared `fx_particles.wgsl` Pipeline Infrastructure (shared by CombatFxSystem & GroundFireSystem) ──

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub(crate) struct FxFrameUniforms {
    pub view_proj: [[f32; 4]; 4],
    pub eye_pos: [f32; 4],
    pub sun_dir: [f32; 4],
    pub sun_color: [f32; 4],
    pub sky_color: [f32; 4],
    pub ground_color: [f32; 4],
    pub clip_plane: [f32; 4],
    pub flags: [f32; 4],
    /// Active map gradient fog (`LightingUniforms::{grad_fog, grad_fog_height, grad_fog_color}`).
    pub fog_grad: [f32; 4],
    pub fog_height: [f32; 4],
    pub fog_color: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct FxSpriteVertex {
    pub pos: [f32; 3],
    pub uv: [f32; 2],
    pub color: [f32; 4],
    pub params: [f32; 4],
}

impl FxSpriteVertex {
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
                format: wgpu::VertexFormat::Float32x2,
                offset: 12,
                shader_location: 1,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 20,
                shader_location: 2,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 36,
                shader_location: 3,
            },
        ],
    };
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub(super) struct FxMeshVertex {
    pub(super) pos: [f32; 3],
    pub(super) normal: [f32; 3],
}

impl FxMeshVertex {
    const LAYOUT: wgpu::VertexBufferLayout<'static> = wgpu::VertexBufferLayout {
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
        ],
    };
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub(super) struct FxMeshInstance {
    pub(super) model: [[f32; 4]; 4],
    pub(super) color: [f32; 4],
    pub(super) material: [f32; 4],
}

impl FxMeshInstance {
    const LAYOUT: wgpu::VertexBufferLayout<'static> = wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &[
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 0,
                shader_location: 2,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 16,
                shader_location: 3,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 32,
                shader_location: 4,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 48,
                shader_location: 5,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 64,
                shader_location: 6,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 80,
                shader_location: 7,
            },
        ],
    };
}

/// Reusable GPU pipelines for `fx_particles.wgsl` (alpha sprites, additive sprites, and 3D instanced meshes).
pub struct FxParticlePipelines {
    pub sprite_alpha: wgpu::RenderPipeline,
    pub sprite_additive: wgpu::RenderPipeline,
    /// 1x depth-less additive pipeline for POV muzzle flash drawn after smoke, behind the weapon.
    pub sprite_additive_pov: wgpu::RenderPipeline,
    pub sprite_world_bloom: wgpu::RenderPipeline,
    pub screen_damage: wgpu::RenderPipeline,
    pub mesh_opaque: wgpu::RenderPipeline,
    pub frame_bgl: wgpu::BindGroupLayout,
    pub sheet_bgl: wgpu::BindGroupLayout,
    pub sampler: wgpu::Sampler,
    pub fallback_depth_view: wgpu::TextureView,
    pub fallback_white_bg: wgpu::BindGroup,
}

impl std::fmt::Debug for FxParticlePipelines {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FxParticlePipelines")
            .finish_non_exhaustive()
    }
}

impl FxParticlePipelines {
    /// Compiles the `fx_particles.wgsl` pipelines for the requested MSAA sample count.
    pub fn new(gpu: &GpuContext, sample_count: u32) -> Self {
        let device = &gpu.device;
        let queue = &gpu.queue;
        let cache = gpu.pipeline_cache.as_ref();
        let resolved_samples = gpu.resolve_sample_count(sample_count);

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("fx-particles-wgsl"),
            source: wgpu::ShaderSource::Wgsl(include_str!("../shaders/fx_particles.wgsl").into()),
        });

        let frame_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("fx-frame-bgl"),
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
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let sheet_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("fx-sheet-bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            }],
        });

        let sprite_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("fx-sprite-pl"),
            bind_group_layouts: &[Some(&frame_bgl), Some(&sheet_bgl)],
            immediate_size: 0,
        });
        let mesh_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("fx-mesh-pl"),
            bind_group_layouts: &[Some(&frame_bgl)],
            immediate_size: 0,
        });

        let make_sprite = |label: &str, blend: wgpu::BlendState| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&sprite_pl),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_sprite"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[Some(FxSpriteVertex::LAYOUT)],
                },
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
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
                    count: resolved_samples,
                    mask: !0,
                    alpha_to_coverage_enabled: false,
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_sprite"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: HDR_FORMAT,
                        blend: Some(blend),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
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
            alpha: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::Zero,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
        };

        let sprite_alpha = make_sprite("fx-sprite-alpha", wgpu::BlendState::ALPHA_BLENDING);
        let sprite_additive = make_sprite("fx-sprite-additive", additive_blend);
        let overlay_pipeline = |label, vertex, fragment, blend| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&sprite_pl),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some(vertex),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[Some(FxSpriteVertex::LAYOUT)],
                },
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    cull_mode: None,
                    ..Default::default()
                },
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(fragment),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: HDR_FORMAT,
                        blend: Some(blend),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache,
            })
        };
        let sprite_additive_pov = overlay_pipeline(
            "fx-sprite-additive-pov",
            "vs_sprite",
            "fs_sprite",
            additive_blend,
        );
        let sprite_world_bloom = overlay_pipeline(
            "fx-world-muzzle-bloom",
            "vs_sprite",
            "fs_world_bloom",
            additive_blend,
        );
        let screen_damage = overlay_pipeline(
            "fx-screen-damage",
            "vs_screen",
            "fs_screen",
            wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING,
        );

        let mesh_opaque = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("fx-mesh-opaque"),
            layout: Some(&mesh_pl),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_mesh"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[Some(FxMeshVertex::LAYOUT), Some(FxMeshInstance::LAYOUT)],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: Some(wgpu::Face::Back),
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState {
                count: resolved_samples,
                mask: !0,
                alpha_to_coverage_enabled: false,
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_mesh"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: HDR_FORMAT,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache,
        });

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("fx-linear-clamp"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });

        let fallback_depth_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("fx-fallback-depth"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let fallback_depth_view =
            fallback_depth_tex.create_view(&wgpu::TextureViewDescriptor::default());

        let white_view = make_soft_radial_texture(device, queue, 32);
        let fallback_white_bg =
            create_sheet_bind_group(device, &sheet_bgl, &white_view, "fx-fallback-sheet");

        Self {
            sprite_alpha,
            sprite_additive,
            sprite_additive_pov,
            sprite_world_bloom,
            screen_damage,
            mesh_opaque,
            frame_bgl,
            sheet_bgl,
            sampler,
            fallback_depth_view,
            fallback_white_bg,
        }
    }

    pub(crate) fn create_frame_bind_group(
        &self,
        device: &wgpu::Device,
        frame_buf: &wgpu::Buffer,
        scene_depth_view: Option<&wgpu::TextureView>,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("fx-frame-bg"),
            layout: &self.frame_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: frame_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(
                        scene_depth_view.unwrap_or(&self.fallback_depth_view),
                    ),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        })
    }
}
