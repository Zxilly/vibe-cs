use bytemuck::{Pod, Zeroable};
use vibe_cs_source_assets::{NativeSpriteSequence, NativeUtilitySprites};

use super::sprite_sheet::make_soft_radial_texture;
use crate::{
    decals_gpu::upload_native_texture_2d,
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
    /// Secondary texture coordinates derived from the full, uncropped card.
    pub card_uv: [f32; 2],
    /// Next atlas coordinates and interpolation weights for the two sheet
    /// layers. UNORM16 resolves a 4096-wide sheet to 1/16 of a texel.
    pub next_uv: [[u16; 2]; 2],
    pub frame_blend: [u16; 2],
    /// Motion tiles are independently packed. Their uncropped coordinates
    /// can extend outside the atlas, so use signed coordinates.
    pub motion_uv: [f32; 4],
    pub motion_scale: [f32; 2],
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
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x2,
                offset: 52,
                shader_location: 4,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Unorm16x4,
                offset: 60,
                shader_location: 5,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Unorm16x2,
                offset: 68,
                shader_location: 6,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 72,
                shader_location: 7,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x2,
                offset: 88,
                shader_location: 8,
            },
        ],
    };
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub(super) struct FxMeshVertex {
    pub(super) pos: [f32; 3],
    pub(super) normal: [f32; 3],
    pub(super) uv: [f32; 2],
    pub(super) tangent: [f32; 4],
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
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x2,
                offset: 24,
                shader_location: 8,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 32,
                shader_location: 9,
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

pub(super) fn mesh_shader_source() -> String {
    crate::map_lighting_gpu::prop_shader(concat!(
        include_str!("../shaders/fx_frame.wgsl"),
        include_str!("../shaders/fx_mesh.wgsl"),
    ))
}

/// Reusable GPU pipelines for alpha sprites, additive sprites, and 3D instanced meshes.
pub struct FxParticlePipelines {
    pub sprite_alpha: wgpu::RenderPipeline,
    pub sprite_additive: wgpu::RenderPipeline,
    pub(super) tracer_blend_add: wgpu::RenderPipeline,
    pub(super) tracer_smoke: wgpu::RenderPipeline,
    pub(super) tracer_smoke_alpha: wgpu::RenderPipeline,
    pub(super) tracer_smoke_bgl: wgpu::BindGroupLayout,
    /// 1x depth-less additive pipeline for POV muzzle flash drawn after smoke, behind the weapon.
    pub sprite_additive_pov: wgpu::RenderPipeline,
    pub sprite_world_bloom: wgpu::RenderPipeline,
    pub(super) sprite_lighten_bloom: wgpu::RenderPipeline,
    pub screen_damage: wgpu::RenderPipeline,
    pub mesh_opaque: wgpu::RenderPipeline,
    pub(super) mesh_material_bgl: wgpu::BindGroupLayout,
    pub(super) untextured_mesh: wgpu::BindGroup,
    pub frame_bgl: wgpu::BindGroupLayout,
    pub sheet_bgl: wgpu::BindGroupLayout,
    pub sampler: wgpu::Sampler,
    pub fallback_depth_view: wgpu::TextureView,
    muzzle_ring: wgpu::TextureView,
    pub(super) has_muzzle_ring: bool,
    muzzle_bloom_steam: wgpu::TextureView,
    blood_gradients: wgpu::TextureView,
    distortion_sampler: wgpu::Sampler,
    pub(super) steam_sequence: Option<NativeSpriteSequence>,
}

impl std::fmt::Debug for FxParticlePipelines {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FxParticlePipelines")
            .finish_non_exhaustive()
    }
}

impl FxParticlePipelines {
    /// Compiles the `fx_particles.wgsl` pipelines for the requested MSAA sample count.
    pub fn new(
        gpu: &GpuContext,
        sample_count: u32,
        sprites: Option<&NativeUtilitySprites>,
    ) -> Self {
        let device = &gpu.device;
        let queue = &gpu.queue;
        let cache = gpu.pipeline_cache.as_ref();
        let resolved_samples = gpu.resolve_sample_count(sample_count);

        let source = concat!(
            include_str!("../shaders/fx_frame.wgsl"),
            include_str!("../shaders/fx_particles.wgsl"),
        );
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("fx-particles-wgsl"),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });
        let mesh_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("fx-mesh-wgsl"),
            source: wgpu::ShaderSource::Wgsl(mesh_shader_source().into()),
        });

        let texture_entry = |binding, filterable| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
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
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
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
                texture_entry(3, true),
                texture_entry(4, true),
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                texture_entry(6, true),
            ],
        });

        let texture_layout = |label, filterable| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some(label),
                entries: &[texture_entry(0, filterable)],
            })
        };

        let sheet_bgl = super::GpuSpriteSheet::layout(device);
        let tracer_smoke_bgl = texture_layout("fx-tracer-smoke-bgl", false);
        let tracer_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("fx-tracer-smoke-pl"),
            bind_group_layouts: &[Some(&frame_bgl), Some(&sheet_bgl), Some(&tracer_smoke_bgl)],
            immediate_size: 0,
        });
        let sprite_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("fx-sprite-pl"),
            bind_group_layouts: &[Some(&frame_bgl), Some(&sheet_bgl)],
            immediate_size: 0,
        });
        let screen_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("fx-screen-pl"),
            bind_group_layouts: &[Some(&frame_bgl), Some(&sheet_bgl), Some(&sheet_bgl)],
            immediate_size: 0,
        });
        let shadow_bgl = crate::shadows_gpu::create_shadow_sample_bgl(device);
        let map_bgl = crate::map_lighting_gpu::create_map_lighting_bgl(device);
        let mesh_material_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("fx-mesh-material-bgl"),
            entries: &[
                texture_entry(0, true),
                texture_entry(1, true),
                texture_entry(2, true),
            ],
        });
        let mesh_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("fx-mesh-pl"),
            bind_group_layouts: &[
                Some(&frame_bgl),
                Some(&map_bgl),
                Some(&mesh_material_bgl),
                Some(&shadow_bgl),
            ],
            immediate_size: 0,
        });

        let make_sprite = |label: &str, blend: wgpu::BlendState, smoke: bool| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(if smoke { &tracer_pl } else { &sprite_pl }),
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
                    count: if smoke { 1 } else { resolved_samples },
                    mask: !0,
                    alpha_to_coverage_enabled: false,
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(if smoke {
                        "fs_smoke_tracer"
                    } else {
                        "fs_sprite"
                    }),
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

        let sprite_alpha = make_sprite("fx-sprite-alpha", wgpu::BlendState::ALPHA_BLENDING, false);
        let sprite_additive = make_sprite("fx-sprite-additive", additive_blend, false);
        // Spritecard BLEND_ADD writes emissive RGB independently of the
        // opacity used to attenuate the scene behind the bullet.
        let blend_add = wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING;
        let tracer_blend_add = make_sprite("fx-tracer-blend-add", blend_add, false);
        let tracer_smoke = make_sprite("fx-tracer-smoke", additive_blend, true);
        let tracer_smoke_alpha = make_sprite("fx-tracer-smoke-blend-add", blend_add, true);
        let overlay_pipeline = |label, layout, vertex, fragment, blend| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(layout),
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
            &sprite_pl,
            "vs_sprite",
            "fs_sprite",
            additive_blend,
        );
        let sprite_world_bloom = overlay_pipeline(
            "fx-world-muzzle-bloom",
            &sprite_pl,
            "vs_sprite",
            "fs_world_bloom",
            additive_blend,
        );
        let sprite_lighten_bloom = overlay_pipeline(
            "fx-muzzle-beam-lighten",
            &sprite_pl,
            "vs_sprite",
            "fs_lighten_bloom",
            wgpu::BlendState {
                color: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::One,
                    dst_factor: wgpu::BlendFactor::One,
                    operation: wgpu::BlendOperation::Max,
                },
                alpha: additive_blend.alpha,
            },
        );
        let screen_damage = overlay_pipeline(
            "fx-screen-damage",
            &screen_pl,
            "vs_screen",
            "fs_screen",
            wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING,
        );

        let mesh_opaque = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("fx-mesh-opaque"),
            layout: Some(&mesh_pl),
            vertex: wgpu::VertexState {
                module: &mesh_shader,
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
                module: &mesh_shader,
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

        let upload =
            |tex| upload_native_texture_2d(device, queue, tex, true, gpu.has_bc_compression);
        let muzzle_ring = sprites.and_then(|s| upload(s.muzzle_ring.as_ref()?));
        let steam = sprites.map(|s| &s.muzzle_bloom_steam);
        let muzzle_bloom_steam = steam.and_then(|s| upload(&s.texture));
        // Spritecard clamps the tracer art but wraps the distortion layer
        // across texel boundaries, including the seam of each mip level.
        let distortion_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("fx-distortion-repeat"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        // Only the first layer has a RandomSequence initializer. Secondary
        // sheets play the particle's independent sequence number, here zero.
        let steam_sequence = muzzle_bloom_steam
            .as_ref()
            .and_then(|_| steam?.sequence(0))
            .cloned();
        let white = make_soft_radial_texture(device, queue, 1);
        let untextured_mesh = mesh_material(device, &mesh_material_bgl, [&white; 3]);

        Self {
            sprite_alpha,
            sprite_additive,
            tracer_blend_add,
            tracer_smoke,
            tracer_smoke_alpha,
            tracer_smoke_bgl,
            sprite_additive_pov,
            sprite_world_bloom,
            sprite_lighten_bloom,
            screen_damage,
            mesh_opaque,
            mesh_material_bgl,
            untextured_mesh,
            frame_bgl,
            sheet_bgl,
            sampler,
            fallback_depth_view,
            has_muzzle_ring: muzzle_ring.is_some(),
            steam_sequence,
            muzzle_bloom_steam: muzzle_bloom_steam.unwrap_or_else(|| white.clone()),
            blood_gradients: sprites
                .and_then(|s| upload(&s.blood_gradients))
                .unwrap_or_else(|| white.clone()),
            distortion_sampler,
            muzzle_ring: muzzle_ring.unwrap_or(white),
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
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&self.muzzle_ring),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(&self.muzzle_bloom_steam),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::Sampler(&self.distortion_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: wgpu::BindingResource::TextureView(&self.blood_gradients),
                },
            ],
        })
    }
}

pub(super) fn mesh_material(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    textures: [&wgpu::TextureView; 3],
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("fx-mesh-material"),
        layout,
        entries: &[0, 1, 2].map(|binding| wgpu::BindGroupEntry {
            binding,
            resource: wgpu::BindingResource::TextureView(textures[binding as usize]),
        }),
    })
}
