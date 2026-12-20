use vibe_cs_source_assets::NativeTexture;

use super::gpu_types::{FireSpriteVertex, fallback_depth, neutral_fire_noise};
use crate::{
    decals_gpu::upload_native_texture_2d,
    fx_gpu::GpuSpriteSheet,
    gpu::GpuContext,
    pipelines::{DEPTH_FORMAT, HDR_FORMAT},
};

// Apply the environment's fractional RGB loss to existing scene radiance.
pub(super) const FIELD_BLEND: wgpu::BlendState = wgpu::BlendState {
    color: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::Zero,
        dst_factor: wgpu::BlendFactor::OneMinusSrc,
        operation: wgpu::BlendOperation::Add,
    },
    alpha: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::Zero,
        dst_factor: wgpu::BlendFactor::One,
        operation: wgpu::BlendOperation::Add,
    },
};

pub(super) struct FirePipelines {
    pub(super) samples: u32,
    pub(super) field_pipeline: wgpu::RenderPipeline,
    pub(super) sprite_core_additive: wgpu::RenderPipeline,
    pub(super) sprite_outline_alpha: wgpu::RenderPipeline,
    pub(super) sprite_upscale: wgpu::RenderPipeline,
    pub(super) sprite_bloom_additive: wgpu::RenderPipeline,
    pub(super) sprite_bloom_outline_alpha: wgpu::RenderPipeline,
    pub(super) sprite_bloom_isolated_additive: wgpu::RenderPipeline,
    pub(super) sprite_bloom_isolated_outline_alpha: wgpu::RenderPipeline,
    pub(super) frame_bgl: wgpu::BindGroupLayout,
    pub(super) field_bgl: wgpu::BindGroupLayout,
    pub(super) sheet_bgl: wgpu::BindGroupLayout,
    pub(super) linear_clamp: wgpu::Sampler,
    pub(super) linear_repeat: wgpu::Sampler,
    pub(super) fallback_depth_view: wgpu::TextureView,
    pub(super) fire_noise_view: wgpu::TextureView,
}

impl FirePipelines {
    pub(super) fn new(
        gpu: &GpuContext,
        sample_count: u32,
        fire_noise: Option<&NativeTexture>,
    ) -> Self {
        let device = &gpu.device;
        let queue = &gpu.queue;
        let cache = gpu.pipeline_cache.as_ref();
        let resolved_samples = gpu.resolve_sample_count(sample_count);

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("fire-wgsl"),
            source: wgpu::ShaderSource::Wgsl(
                concat!(
                    include_str!("../shaders/fire_environment.wgsl"),
                    include_str!("../shaders/fire.wgsl")
                )
                .into(),
            ),
        });

        let frame_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("fire-frame-bgl"),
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
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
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
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });

        let field_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("fire-field-bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });

        let sheet_bgl = GpuSpriteSheet::layout(device);

        let field_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("fire-field-pl"),
            bind_group_layouts: &[Some(&frame_bgl), Some(&field_bgl)],
            immediate_size: 0,
        });
        let sprite_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("fire-sprite-pl"),
            bind_group_layouts: &[Some(&frame_bgl), Some(&sheet_bgl)],
            immediate_size: 0,
        });

        let fullscreen = |label, layout, fragment, blend, depth: bool| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_field"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[],
                },
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    cull_mode: None,
                    ..Default::default()
                },
                depth_stencil: depth.then_some(wgpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: Some(false),
                    depth_compare: Some(wgpu::CompareFunction::Always),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState {
                    count: if depth { resolved_samples } else { 1 },
                    mask: !0,
                    alpha_to_coverage_enabled: false,
                },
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
        let field_pipeline = fullscreen(
            "fire-inferno-field",
            &field_pl,
            "fs_field",
            FIELD_BLEND,
            true,
        );
        let sprite_upscale = fullscreen(
            "fire-sprite-upscale",
            &sprite_pl,
            "fs_fire_upscale",
            wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING,
            false,
        );

        let make_sprite_pipeline = |label: &str,
                                    entry_point: &str,
                                    blend: wgpu::BlendState,
                                    with_depth: bool,
                                    samples: u32| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&sprite_pl),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_fire"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[Some(FireSpriteVertex::LAYOUT)],
                },
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    cull_mode: None,
                    ..Default::default()
                },
                depth_stencil: with_depth.then_some(wgpu::DepthStencilState {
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
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(entry_point),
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

        // Pass 2: Additive core (`One`, `One`) since `fs_fire` outputs premultiplied `out_col * weighted`.
        let core_additive_blend = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::Zero,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
        };
        // Pass 3: Premultiplied alpha-blended outline trails (`One`, `OneMinusSrcAlpha`, cover = 0.45)
        // matching `968dc392:utilityEffectShaders.ts` so blackbody-red & cyan rims pop over bright floors!
        let outline_premul_alpha_blend = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                operation: wgpu::BlendOperation::Add,
            },
        };

        let sprite_core_additive = make_sprite_pipeline(
            "fire-core-additive",
            "fs_fire",
            core_additive_blend,
            false,
            1,
        );
        let sprite_outline_alpha = make_sprite_pipeline(
            "fire-outline-alpha",
            "fs_fire",
            outline_premul_alpha_blend,
            false,
            1,
        );
        let sprite_bloom_additive = make_sprite_pipeline(
            "fire-bloom-additive",
            "fs_fire_bloom",
            core_additive_blend,
            true,
            resolved_samples,
        );
        let sprite_bloom_outline_alpha = make_sprite_pipeline(
            "fire-bloom-outline-alpha",
            "fs_fire_bloom",
            outline_premul_alpha_blend,
            true,
            resolved_samples,
        );
        let sprite_bloom_isolated_additive = make_sprite_pipeline(
            "fire-bloom-isolated-additive",
            "fs_fire_bloom",
            core_additive_blend,
            false,
            1,
        );
        let sprite_bloom_isolated_outline_alpha = make_sprite_pipeline(
            "fire-bloom-isolated-outline-alpha",
            "fs_fire_bloom",
            outline_premul_alpha_blend,
            false,
            1,
        );

        let linear_clamp = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("fire-linear-clamp"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let linear_repeat = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("fire-linear-repeat"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            address_mode_w: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });

        let fallback_depth_view = fallback_depth(device);
        let fire_noise_view = fire_noise
            .and_then(|tex| {
                upload_native_texture_2d(device, queue, tex, false, gpu.has_bc_compression)
            })
            .unwrap_or_else(|| neutral_fire_noise(device, queue));

        Self {
            samples: resolved_samples,
            field_pipeline,
            sprite_core_additive,
            sprite_outline_alpha,
            sprite_upscale,
            sprite_bloom_additive,
            sprite_bloom_outline_alpha,
            sprite_bloom_isolated_additive,
            sprite_bloom_isolated_outline_alpha,
            frame_bgl,
            field_bgl,
            sheet_bgl,
            linear_clamp,
            linear_repeat,
            fallback_depth_view,
            fire_noise_view,
        }
    }

    pub(super) fn create_frame_bg(
        &self,
        device: &wgpu::Device,
        frame_buf: &wgpu::Buffer,
        scene_depth_view: Option<&wgpu::TextureView>,
        smoke_moments: Option<&wgpu::TextureView>,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("fire-frame-bg"),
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
                    resource: wgpu::BindingResource::TextureView(&self.fire_noise_view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(&self.linear_clamp),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::Sampler(&self.linear_repeat),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    // No smoke ray exists on dry frames. The shader skips
                    // the texture fetch in that case.
                    resource: wgpu::BindingResource::TextureView(
                        smoke_moments.unwrap_or(&self.fire_noise_view),
                    ),
                },
            ],
        })
    }
}
