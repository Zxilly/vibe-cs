use std::collections::{HashMap, VecDeque};

use bytemuck::Zeroable;
use vibe_cs_source_assets::{NativeNoiseVolume3d, NativeUtilitySprites};

use super::{
    VolumetricSmokeSystem,
    procedural::{cached_procedural_smoke_noise, upload_noise_3d},
    types::{
        HALF_FLOAT_ONE, MAX_SMOKE_CLOUDS, ResolveUniforms, SMOKE_SLOT_EDGE, SmokeCloudGpu,
        SmokeFrameUniforms, SmokeSceneBuffer,
    },
};
use crate::{gpu::GpuContext, pipelines::HDR_FORMAT};

impl VolumetricSmokeSystem {
    /// Creates a new volumetric smoke system uploading CS2's 128³ Worley-Perlin noise from
    /// `NativeUtilitySprites`.
    pub fn new(gpu: &GpuContext, sprites: &NativeUtilitySprites) -> Self {
        Self::from_noise(gpu, &sprites.smoke_noise_3d, sprites.blue_noise.as_ref())
    }

    /// Creates a volumetric smoke system backed by a full-resolution `128³` procedural
    /// noise texture (cached once per process for headless tests or no-VPK fallback).
    pub fn new_procedural(gpu: &GpuContext) -> Self {
        Self::from_noise(gpu, cached_procedural_smoke_noise(), None)
    }

    /// Creates a volumetric smoke system from an explicit 3D noise volume.
    fn from_noise(
        gpu: &GpuContext,
        noise_3d: &NativeNoiseVolume3d,
        noise_2d: Option<&vibe_cs_source_assets::NativeMip>,
    ) -> Self {
        let device = &gpu.device;
        let queue = &gpu.queue;
        let cache = gpu.pipeline_cache.as_ref();

        let ray_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("smoke-ray-wgsl"),
            source: wgpu::ShaderSource::Wgsl(smoke_ray_wgsl_source().into()),
        });
        let resolve_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("smoke-resolve-wgsl"),
            source: wgpu::ShaderSource::Wgsl(include_str!("../shaders/smoke_resolve.wgsl").into()),
        });

        let ray_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("smoke-ray-bgl"),
            entries: &[
                uniform_entry(0),
                uniform_entry(1),
                tex_3d_entry(2),
                tex_3d_entry(3),
                tex_2d_entry(4, wgpu::TextureSampleType::Float { filterable: false }),
                tex_2d_entry(5, wgpu::TextureSampleType::Depth),
                sampler_entry(6),
                sampler_entry(7),
                tex_3d_entry(8),
            ],
        });

        let resolve_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("smoke-resolve-bgl"),
            entries: &[
                uniform_entry(0),
                tex_2d_entry(1, wgpu::TextureSampleType::Float { filterable: false }),
                tex_2d_entry(2, wgpu::TextureSampleType::Float { filterable: false }),
                tex_2d_entry(3, wgpu::TextureSampleType::Depth),
            ],
        });

        let shadow_bgl = crate::shadows_gpu::create_shadow_sample_bgl(device);
        let ray_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("smoke-ray-pl"),
            // Wave 10C-2a: @group(3) = live ShadowSystem CSM (`shadow_sample.wgsl`) for the
            // official smoke_volume_cs sun-shadow term (w10c_smoke_volume_cs_vrf.vfx:32205-32385).
            bind_group_layouts: &[Some(&ray_bgl), None, None, Some(&shadow_bgl)],
            immediate_size: 0,
        });
        let resolve_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("smoke-resolve-pl"),
            bind_group_layouts: &[Some(&resolve_bgl)],
            immediate_size: 0,
        });

        let ray_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("smoke-ray-pipeline"),
            layout: Some(&ray_pl),
            vertex: wgpu::VertexState {
                module: &ray_shader,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &ray_shader,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[
                    Some(wgpu::ColorTargetState {
                        format: HDR_FORMAT,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    }),
                    Some(wgpu::ColorTargetState {
                        format: wgpu::TextureFormat::Rgba32Float,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    }),
                ],
            }),
            multiview_mask: None,
            cache,
        });

        let resolve_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("smoke-resolve-pipeline"),
            layout: Some(&resolve_pl),
            vertex: wgpu::VertexState {
                module: &resolve_shader,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &resolve_shader,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: HDR_FORMAT,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache,
        });

        let frame_uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("smoke-frame-uniforms"),
            size: std::mem::size_of::<SmokeFrameUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let scene_uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("smoke-scene-uniforms"),
            size: std::mem::size_of::<SmokeSceneBuffer>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let resolve_uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("smoke-resolve-uniforms"),
            size: std::mem::size_of::<ResolveUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        // Padded 3D smoke voxel atlas: 34 x 34 x (34 * 8) RGBA8.
        let atlas_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("smoke-voxel-atlas-3d"),
            size: wgpu::Extent3d {
                width: SMOKE_SLOT_EDGE as u32,
                height: SMOKE_SLOT_EDGE as u32,
                depth_or_array_layers: (SMOKE_SLOT_EDGE * MAX_SMOKE_CLOUDS) as u32,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D3,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: Some(wgpu::TextureViewDimension::D3),
        });
        let atlas_view = atlas_tex.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D3),
            ..Default::default()
        });

        // Padded 3D smoke light probe atlas: 34 x 34 x (34 * 8) RGBA16F (irradiance RGB + sun visibility A).
        let light_atlas_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("smoke-light-atlas-3d"),
            size: wgpu::Extent3d {
                width: SMOKE_SLOT_EDGE as u32,
                height: SMOKE_SLOT_EDGE as u32,
                depth_or_array_layers: (SMOKE_SLOT_EDGE * MAX_SMOKE_CLOUDS) as u32,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D3,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: Some(wgpu::TextureViewDimension::D3),
        });
        let light_atlas_view = light_atlas_tex.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D3),
            ..Default::default()
        });

        let (noise_3d_tex, noise_3d_view, noise_3d_dims) = upload_noise_3d(device, queue, noise_3d);

        let linear_clamp = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("smoke-linear-clamp"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let linear_repeat = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("smoke-linear-repeat"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            address_mode_w: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });

        let blue_noise = crate::gpu::upload_blue_noise(gpu, noise_2d);
        let sun_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("smoke-sun-scene"),
            layout: &sun_scene_layout(device),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: scene_uniform_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&atlas_view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&noise_3d_view),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(&blue_noise),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: wgpu::BindingResource::Sampler(&linear_clamp),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: wgpu::BindingResource::Sampler(&linear_repeat),
                },
            ],
        });

        Self {
            ray_pipeline,
            resolve_pipeline,
            ray_bgl,
            resolve_bgl,
            frame_uniform_buf,
            scene_uniform_buf,
            resolve_uniform_buf,
            atlas_tex,
            atlas_view,
            light_atlas_tex,
            light_atlas_view,
            blue_noise,
            sun_group,
            hole_counts: [0; 2],
            _noise_3d_tex: noise_3d_tex,
            noise_3d_view,
            noise_3d_dims,
            linear_clamp,
            linear_repeat,
            targets: None,
            active_clouds: Vec::new(),
            blast_holes: Vec::new(),
            bullet_tunnels: Vec::new(),
            frame_index: 0,
            slot_staging: vec![0u8; SMOKE_SLOT_EDGE * SMOKE_SLOT_EDGE * SMOKE_SLOT_EDGE * 4],
            light_slot_staging: vec![
                HALF_FLOAT_ONE;
                SMOKE_SLOT_EDGE * SMOKE_SLOT_EDGE * SMOKE_SLOT_EDGE * 4
            ],
            actor_probes: None,
            light_field_cache: HashMap::new(),
            light_field_order: VecDeque::new(),
            uploaded_light_keys: [None; MAX_SMOKE_CLOUDS],
            slot_voxels: std::array::from_fn(|_| None),
            atlas_upload_count: 0,
            gpu_clouds: [SmokeCloudGpu::zeroed(); MAX_SMOKE_CLOUDS],
            gpu_cloud_count: 0,
        }
    }
}

/// `smoke_ray.wgsl` composed with the shared `@group(3)` ShadowSystem sampling module, exactly
/// as `rope.wgsl` / `map_full.wgsl` / `actor_pbr.wgsl` consume it.
pub(crate) fn smoke_ray_wgsl_source() -> String {
    format!(
        "{}\n{}\n{}\n{}",
        include_str!("../shaders/smoke_field.wgsl"),
        include_str!("../shaders/smoke_reveal.wgsl"),
        include_str!("../shaders/smoke_ray.wgsl"),
        crate::shadows_gpu::SHADOW_SAMPLE_WGSL
    )
}

fn sun_scene_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("smoke-sun-scene-layout"),
        entries: &[
            uniform_entry(1),
            tex_3d_entry(2),
            tex_3d_entry(3),
            tex_2d_entry(4, wgpu::TextureSampleType::Float { filterable: false }),
            sampler_entry(6),
            sampler_entry(7),
        ],
    })
}

pub(crate) fn create_smoke_sun_pipeline(
    gpu: &GpuContext,
    light_layout: &wgpu::BindGroupLayout,
    depth: wgpu::DepthStencilState,
) -> wgpu::RenderPipeline {
    let device = &gpu.device;
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("smoke-volume-depth"),
        source: wgpu::ShaderSource::Wgsl(
            concat!(
                include_str!("../shaders/smoke_field.wgsl"),
                "\n",
                include_str!("../shaders/smoke_shadow_project.wgsl"),
            )
            .into(),
        ),
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("smoke-volume-depth-layout"),
        bind_group_layouts: &[Some(&sun_scene_layout(device)), Some(light_layout)],
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("smoke-volume-depth"),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vs_sun"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[],
        },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleStrip,
            ..Default::default()
        },
        depth_stencil: Some(depth),
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some("fs_sun"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[],
        }),
        multiview_mask: None,
        cache: gpu.pipeline_cache.as_ref(),
    })
}

fn uniform_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

fn tex_3d_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D3,
            multisampled: false,
        },
        count: None,
    }
}

fn tex_2d_entry(binding: u32, sample_type: wgpu::TextureSampleType) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type,
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

fn sampler_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
        count: None,
    }
}
