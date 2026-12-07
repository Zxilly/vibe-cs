use std::collections::{HashSet, VecDeque};

use vibe_cs_source_assets::NativeUtilitySprites;

use super::{
    WorldDecalSystem,
    textures::{
        FallbackDecalTex, make_blood_fallback_rgba, make_modulate_bullet_rgba,
        make_modulate_scorch_rgba, make_radial_rgba, tex_2d_entry, upload_decal_tex,
        upload_native_texture_2d, upload_rgba_2d,
    },
    types::{
        DecalFrameUniforms, DecalVertex, DrawRange, MAX_BLOOD_DECALS, MAX_BULLET_DECALS,
        MAX_BURN_DECALS, MAX_DECAL_INDICES, MAX_DECAL_VERTICES, MAX_SCORCH_DECALS,
    },
};
use crate::{
    gpu::GpuContext,
    pipelines::{DEPTH_FORMAT, HDR_FORMAT},
};

impl WorldDecalSystem {
    /// Creates the decal renderer uploading CS2 decal textures from `NativeUtilitySprites`.
    pub fn new(gpu: &GpuContext, sprites: &NativeUtilitySprites, sample_count: u32) -> Self {
        let device = &gpu.device;
        let queue = &gpu.queue;
        // Concrete and wood `csgo_decalmodulate` textures author neutral gray at linear byte 128.
        let concrete = upload_decal_tex(
            device,
            queue,
            &sprites.concrete_decal,
            false,
            gpu.has_bc_compression,
            FallbackDecalTex::ModulateBullet,
        );
        let wood = upload_decal_tex(
            device,
            queue,
            &sprites.wood_decal,
            false,
            gpu.has_bc_compression,
            FallbackDecalTex::ModulateBullet,
        );
        let metal = upload_decal_tex(
            device,
            queue,
            &sprites.metal_decal,
            true,
            gpu.has_bc_compression,
            FallbackDecalTex::AlphaBullet,
        );
        let he_scorch = upload_decal_tex(
            device,
            queue,
            &sprites.he_scorch,
            true,
            gpu.has_bc_compression,
            FallbackDecalTex::ModulateScorch,
        );
        let molo_scorch = upload_decal_tex(
            device,
            queue,
            &sprites.molotov_scorch,
            true,
            gpu.has_bc_compression,
            FallbackDecalTex::ModulateScorch,
        );
        let blood_albedo = upload_decal_tex(
            device,
            queue,
            &sprites.blood_decal_albedo,
            true,
            gpu.has_bc_compression,
            FallbackDecalTex::BloodAlbedo,
        );
        let (blood_normal, has_blood_normal) = match upload_native_texture_2d(
            device,
            queue,
            &sprites.blood_decal_normal,
            false,
            gpu.has_bc_compression,
        ) {
            Some(view) => (view, true),
            None => (
                upload_rgba_2d(
                    device,
                    queue,
                    16,
                    16,
                    &[128u8, 128, 38, 255].repeat(16 * 16),
                    false,
                ),
                false,
            ),
        };

        Self::from_views(
            gpu,
            sample_count,
            &[
                concrete,
                wood,
                metal,
                he_scorch,
                molo_scorch,
                blood_albedo,
                blood_normal,
            ],
            has_blood_normal,
        )
    }

    /// Creates a decal renderer with procedural fallback textures (for headless tests or no-VPK fallback).
    pub fn new_procedural(gpu: &GpuContext, sample_count: u32) -> Self {
        let device = &gpu.device;
        let queue = &gpu.queue;
        let mod_bullet_rgba = make_modulate_bullet_rgba(32);
        let alpha_bullet_rgba = make_radial_rgba(32, [58, 60, 64], 225);
        let scorch_rgba = make_modulate_scorch_rgba(32);
        let blood_rgba = make_blood_fallback_rgba(32, [110, 12, 10]);
        let flat_oct_norm = [128u8, 128, 38, 255].repeat(32 * 32);

        let concrete = upload_rgba_2d(device, queue, 32, 32, &mod_bullet_rgba, false);
        let wood = upload_rgba_2d(device, queue, 32, 32, &mod_bullet_rgba, false);
        let metal = upload_rgba_2d(device, queue, 32, 32, &alpha_bullet_rgba, true);
        let he_scorch = upload_rgba_2d(device, queue, 32, 32, &scorch_rgba, true);
        let molo_scorch = upload_rgba_2d(device, queue, 32, 32, &scorch_rgba, true);
        let blood_albedo = upload_rgba_2d(device, queue, 32, 32, &blood_rgba, true);
        let blood_normal = upload_rgba_2d(device, queue, 32, 32, &flat_oct_norm, false);

        Self::from_views(
            gpu,
            sample_count,
            &[
                concrete,
                wood,
                metal,
                he_scorch,
                molo_scorch,
                blood_albedo,
                blood_normal,
            ],
            false,
        )
    }

    fn from_views(
        gpu: &GpuContext,
        sample_count: u32,
        views: &[wgpu::TextureView; 7],
        has_blood_normal: bool,
    ) -> Self {
        let device = &gpu.device;
        let cache = gpu.pipeline_cache.as_ref();
        let resolved_samples = gpu.resolve_sample_count(sample_count);

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("decals-wgsl"),
            source: wgpu::ShaderSource::Wgsl(include_str!("../shaders/decals.wgsl").into()),
        });

        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("decals-bgl"),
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
                tex_2d_entry(1),
                tex_2d_entry(2),
                tex_2d_entry(3),
                tex_2d_entry(4),
                tex_2d_entry(5),
                tex_2d_entry(6),
                tex_2d_entry(7),
                wgpu::BindGroupLayoutEntry {
                    binding: 8,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("decals-pl"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });

        let make_pipeline = |label: &str, blend: wgpu::BlendState| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&pl),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[Some(DecalVertex::LAYOUT)],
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
                    bias: wgpu::DepthBiasState {
                        constant: -1,
                        slope_scale: -1.0,
                        clamp: 0.0,
                    },
                }),
                multisample: wgpu::MultisampleState {
                    count: resolved_samples,
                    mask: !0,
                    alpha_to_coverage_enabled: false,
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_main"),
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

        // 1) Alpha-blended pipeline (blood coverage + metal/glass bullets).
        let pipeline_alpha = make_pipeline("decals-alpha-pipeline", wgpu::BlendState::ALPHA_BLENDING);

        // 2) Multiply pipeline (`src = Dst, dst = Zero`) for concrete/wood/dirt `csgo_decalmodulate` bullets.
        let pipeline_bullet_multiply = make_pipeline(
            "decals-bullet-multiply-pipeline",
            wgpu::BlendState {
                color: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::Dst,
                    dst_factor: wgpu::BlendFactor::Zero,
                    operation: wgpu::BlendOperation::Add,
                },
                alpha: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::Zero,
                    dst_factor: wgpu::BlendFactor::One,
                    operation: wgpu::BlendOperation::Add,
                },
            },
        );

        // 3) 2x Modulate pipeline (`src = Dst, dst = Src`) for HE scorches & Molotov burns (neutral gray 0.5).
        let pipeline_scorch_modulate2x = make_pipeline(
            "decals-scorch-modulate2x-pipeline",
            wgpu::BlendState {
                color: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::Dst,
                    dst_factor: wgpu::BlendFactor::Src,
                    operation: wgpu::BlendOperation::Add,
                },
                alpha: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::Zero,
                    dst_factor: wgpu::BlendFactor::One,
                    operation: wgpu::BlendOperation::Add,
                },
            },
        );

        let frame_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("decals-frame-uniforms"),
            size: std::mem::size_of::<DecalFrameUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("decals-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            anisotropy_clamp: 4,
            ..Default::default()
        });

        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("decals-bg"),
            layout: &bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: frame_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&views[0]),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&views[1]),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&views[2]),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(&views[3]),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::TextureView(&views[4]),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: wgpu::BindingResource::TextureView(&views[5]),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: wgpu::BindingResource::TextureView(&views[6]),
                },
                wgpu::BindGroupEntry {
                    binding: 8,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
            ],
        });

        let vertex_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("decals-vb"),
            size: (MAX_DECAL_VERTICES * std::mem::size_of::<DecalVertex>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let index_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("decals-ib"),
            size: (MAX_DECAL_INDICES * std::mem::size_of::<u32>()) as u64,
            usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        Self {
            pipeline_alpha,
            pipeline_bullet_multiply,
            pipeline_scorch_modulate2x,
            frame_buf,
            bind_group,
            vertex_buf,
            index_buf,
            has_blood_normal,
            bullet_ring: VecDeque::with_capacity(MAX_BULLET_DECALS),
            blood_ring: VecDeque::with_capacity(MAX_BLOOD_DECALS),
            scorch_ring: VecDeque::with_capacity(MAX_SCORCH_DECALS),
            burn_ring: VecDeque::with_capacity(MAX_BURN_DECALS),
            burn_cells: HashSet::new(),
            actor_probes: None,
            decal_time_sec: None,
            rebuilding: false,
            dirty: false,
            scorch_range: DrawRange::default(),
            burn_range: DrawRange::default(),
            mod_bullet_range: DrawRange::default(),
            alpha_bullet_range: DrawRange::default(),
            blood_range: DrawRange::default(),
            cpu_vertices: Vec::with_capacity(4096),
            cpu_indices: Vec::with_capacity(8192),
        }
    }
}
