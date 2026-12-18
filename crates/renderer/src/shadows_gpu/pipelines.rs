use glam::{Mat4, Vec3};
use wgpu::util::DeviceExt;

use crate::{
    actor_cosmetics_gpu::ActorVertexFull,
    gpu::GpuContext,
    pipelines::{DEPTH_FORMAT, MapVertex},
};

use super::{LOCAL_ATLAS_TILE_COUNT, MAX_OMNI_SHADOW_CASTERS, omni_shadows::OmniShadowSlotState};
use super::{
    LOCAL_SHADOW_ATLAS_SIZE, MAX_LOCAL_SHADOW_SLOTS, MAX_SMOKE_SHADOW_CASTERS, MAX_SUN_CASCADES,
    SHADOW_CASTER_WGSL, SMOKE_SHADOW_TILE_EDGE, STATIC_SUN_LAYERS, SUN_CASCADE_0_SIZE,
    SUN_CASCADE_SIZES, ShadowPassUniforms, ShadowSystem, ShadowSystemUniforms,
    create_shadow_sample_bgl,
    sampling::{ShadowSampleTextures, create_white_sao_view},
    uniforms::{CascadeState, LocalShadowSlotState},
};

impl ShadowSystem {
    /// Initializes all GPU shadow textures, comparison samplers, depth-only pipelines,
    /// smoke sphere geometry, and the `@group(3)` shadow sampling bind group.
    pub fn new(
        gpu: &GpuContext,
        map_batch_bgl: &wgpu::BindGroupLayout,
        actor_mat_bgl: &wgpu::BindGroupLayout,
    ) -> Self {
        let device = &gpu.device;
        let cache = gpu.pipeline_cache.as_ref();

        // 1. Sun Depth32Float arrays with a dedicated static layer for near viewmodel receivers.
        let sun_size = wgpu::Extent3d {
            width: SUN_CASCADE_0_SIZE,
            height: SUN_CASCADE_0_SIZE,
            depth_or_array_layers: MAX_SUN_CASCADES as u32,
        };
        let sun_depth_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("shadow-sun-csm-depth"),
            size: sun_size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: Some(wgpu::TextureViewDimension::D2Array),
        });
        let sun_depth_array_view = sun_depth_tex.create_view(&wgpu::TextureViewDescriptor {
            label: Some("shadow-sun-csm-array-view"),
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            base_array_layer: 0,
            array_layer_count: Some(MAX_SUN_CASCADES as u32),
            ..Default::default()
        });
        let sun_depth_layer_views: [wgpu::TextureView; MAX_SUN_CASCADES] =
            std::array::from_fn(|layer| {
                sun_depth_tex.create_view(&wgpu::TextureViewDescriptor {
                    label: Some("shadow-sun-csm-layer"),
                    dimension: Some(wgpu::TextureViewDimension::D2),
                    base_array_layer: layer as u32,
                    array_layer_count: Some(1),
                    ..Default::default()
                })
            });

        let static_sun_depth_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("shadow-sun-static-cache-depth"),
            size: wgpu::Extent3d {
                depth_or_array_layers: STATIC_SUN_LAYERS as u32,
                ..sun_size
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: Some(wgpu::TextureViewDimension::D2Array),
        });
        let static_sun_depth_array_view =
            static_sun_depth_tex.create_view(&wgpu::TextureViewDescriptor {
                label: Some("shadow-sun-static-array-view"),
                dimension: Some(wgpu::TextureViewDimension::D2Array),
                base_array_layer: 0,
                array_layer_count: Some(STATIC_SUN_LAYERS as u32),
                ..Default::default()
            });
        let static_sun_depth_layer_views: [wgpu::TextureView; STATIC_SUN_LAYERS] =
            std::array::from_fn(|layer| {
                static_sun_depth_tex.create_view(&wgpu::TextureViewDescriptor {
                    label: Some("shadow-sun-static-csm-layer"),
                    dimension: Some(wgpu::TextureViewDimension::D2),
                    base_array_layer: layer as u32,
                    array_layer_count: Some(1),
                    ..Default::default()
                })
            });

        // 2. 2x2 512px Local Dynamic Shadow Atlas (1024x1024 Depth32Float).
        let local_depth_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("shadow-local-tiled-atlas-depth"),
            size: wgpu::Extent3d {
                width: LOCAL_SHADOW_ATLAS_SIZE,
                height: LOCAL_SHADOW_ATLAS_SIZE,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let local_depth_view = local_depth_tex.create_view(&wgpu::TextureViewDescriptor {
            label: Some("shadow-local-tiled-atlas-view"),
            dimension: Some(wgpu::TextureViewDimension::D2),
            ..Default::default()
        });

        // 3. Hardware comparison sampler (`LessEqual`, bilinear PCF) + alpha-cutout sampler.
        let cmp_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("shadow-cmp-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            compare: Some(wgpu::CompareFunction::LessEqual),
            ..Default::default()
        });
        let alpha_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("shadow-alpha-cutout-sampler"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            address_mode_w: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });

        // 3b. 48x48x16 Rg8Unorm Voxel-Projected Smoke Sun Shadow Atlas + linear clamp sampler.
        let smoke_atlas_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("shadow-smoke-voxel-atlas"),
            size: wgpu::Extent3d {
                width: SMOKE_SHADOW_TILE_EDGE,
                height: SMOKE_SHADOW_TILE_EDGE,
                depth_or_array_layers: MAX_SMOKE_SHADOW_CASTERS as u32,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rg8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::COPY_DST
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: Some(wgpu::TextureViewDimension::D2Array),
        });
        let smoke_projector =
            super::smoke_projection_gpu::SmokeShadowProjector::new(device, &smoke_atlas_tex);
        let smoke_atlas_view = smoke_atlas_tex.create_view(&wgpu::TextureViewDescriptor {
            label: Some("shadow-smoke-voxel-atlas-view"),
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            base_array_layer: 0,
            array_layer_count: Some(MAX_SMOKE_SHADOW_CASTERS as u32),
            ..Default::default()
        });
        let smoke_atlas_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("shadow-smoke-voxel-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });

        // 4. `@group(3)` Shadow sampling uniforms & bind group.
        let uniforms = ShadowSystemUniforms::default();
        let sample_uniform_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("shadow-system-uniforms"),
            contents: bytemuck::bytes_of(&uniforms),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let sample_bgl = create_shadow_sample_bgl(device);
        let sample_textures = ShadowSampleTextures {
            sun: sun_depth_array_view,
            local: local_depth_view.clone(),
            comparison: cmp_sampler,
            smoke: smoke_atlas_view,
            linear_clamp: smoke_atlas_sampler,
            static_sun: static_sun_depth_array_view,
        };
        let white_sao = create_white_sao_view(device, &gpu.queue);
        let sample_bg = sample_textures.bind_group(
            device,
            &sample_bgl,
            &sample_uniform_buf,
            &white_sao,
            [1, 1],
            None,
            None,
        );

        // 5. Depth-only caster bind group layouts (structurally matching `PipelineSet`).
        let pass_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("shadow-pass-bgl"),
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
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let actor_skin_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("shadow-actor-skin-bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });

        let zero_pass = ShadowPassUniforms {
            light_view_proj: Mat4::IDENTITY.to_cols_array_2d(),
            clip_plane: [0.0, -1.0, 0.0, 1e9],
            light_dir_flags: [0.0, 1.0, 0.0, 0.0],
        };
        let make_pass_buf_bg = |label_buf: &str, label_bg: &str| {
            let buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some(label_buf),
                contents: bytemuck::bytes_of(&zero_pass),
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            });
            let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(label_bg),
                layout: &pass_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&alpha_sampler),
                    },
                ],
            });
            (buf, bg)
        };
        let sun_pass: [(wgpu::Buffer, wgpu::BindGroup); MAX_SUN_CASCADES] =
            std::array::from_fn(|_| make_pass_buf_bg("shadow-sun-pass-u", "shadow-sun-pass-bg"));
        let [
            (sun_buf0, sun_bg0),
            (sun_buf1, sun_bg1),
            (sun_buf2, sun_bg2),
            (sun_buf3, sun_bg3),
        ] = sun_pass;
        let (local_bufs, local_bgs): (Vec<_>, Vec<_>) = (0..LOCAL_ATLAS_TILE_COUNT)
            .map(|_| make_pass_buf_bg("shadow-local-pass-u", "shadow-local-pass-bg"))
            .unzip();

        // 6. Compile depth-only shadow pipelines from `shadow.wgsl`.
        let shadow_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("shadow-depth-casters-shader"),
            source: wgpu::ShaderSource::Wgsl(SHADOW_CASTER_WGSL.into()),
        });

        let map_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("shadow-map-pl"),
            bind_group_layouts: &[Some(&pass_bgl), Some(map_batch_bgl)],
            immediate_size: 0,
        });
        let actor_opaque_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("shadow-actor-opaque-pl"),
            bind_group_layouts: &[Some(&pass_bgl), Some(&actor_skin_bgl)],
            immediate_size: 0,
        });
        let actor_cutout_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("shadow-actor-cutout-pl"),
            bind_group_layouts: &[Some(&pass_bgl), Some(&actor_skin_bgl), Some(actor_mat_bgl)],
            immediate_size: 0,
        });

        let depth_state = wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::LessEqual),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        };
        let double_sided_primitive = wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            strip_index_format: None,
            front_face: wgpu::FrontFace::Ccw,
            cull_mode: None,
            unclipped_depth: false,
            polygon_mode: wgpu::PolygonMode::Fill,
            conservative: false,
        };
        let single_sample = wgpu::MultisampleState {
            count: 1,
            mask: !0,
            alpha_to_coverage_enabled: false,
        };

        let map_opaque_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("shadow-map-opaque-pipeline"),
            layout: Some(&map_pl),
            vertex: wgpu::VertexState {
                module: &shadow_shader,
                entry_point: Some("vs_map_shadow"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[Some(MapVertex::LAYOUT)],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shadow_shader,
                entry_point: Some("fs_map_opaque"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[],
            }),
            primitive: double_sided_primitive,
            depth_stencil: Some(depth_state.clone()),
            multisample: single_sample,
            multiview_mask: None,
            cache,
        });

        let map_cutout_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("shadow-map-cutout-pipeline"),
            layout: Some(&map_pl),
            vertex: wgpu::VertexState {
                module: &shadow_shader,
                entry_point: Some("vs_map_shadow"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[Some(MapVertex::LAYOUT)],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shadow_shader,
                entry_point: Some("fs_map_cutout"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[],
            }),
            primitive: double_sided_primitive,
            depth_stencil: Some(depth_state.clone()),
            multisample: single_sample,
            multiview_mask: None,
            cache,
        });

        // The character mesh receives its own cascade. Bias the caster at rasterization
        // so grazing triangles do not shadow themselves. Our depth runs near to far.
        let actor_depth_state = wgpu::DepthStencilState {
            bias: wgpu::DepthBiasState {
                constant: 256,
                slope_scale: 2.13,
                clamp: 0.0,
            },
            ..depth_state
        };
        let actor_opaque_pipeline =
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("shadow-actor-opaque-pipeline"),
                layout: Some(&actor_opaque_pl),
                vertex: wgpu::VertexState {
                    module: &shadow_shader,
                    entry_point: Some("vs_actor_shadow"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[Some(ActorVertexFull::LAYOUT)],
                },
                fragment: None,
                primitive: double_sided_primitive,
                depth_stencil: Some(actor_depth_state.clone()),
                multisample: single_sample,
                multiview_mask: None,
                cache,
            });

        let actor_cutout_pipeline =
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("shadow-actor-cutout-pipeline"),
                layout: Some(&actor_cutout_pl),
                vertex: wgpu::VertexState {
                    module: &shadow_shader,
                    entry_point: Some("vs_actor_shadow"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[Some(ActorVertexFull::LAYOUT)],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shadow_shader,
                    entry_point: Some("fs_actor_cutout"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[],
                }),
                primitive: double_sided_primitive,
                depth_stencil: Some(actor_depth_state),
                multisample: single_sample,
                multiview_mask: None,
                cache,
            });

        Self {
            sample_bgl,
            sample_bg,
            sample_textures,
            sample_uniform_buf,
            uniforms,
            actor_skin_bgl,
            sun_depth_tex,
            sun_depth_layer_views,
            static_sun_depth_tex,
            static_sun_depth_layer_views,
            local_depth_tex,
            local_depth_view,
            sun_pass_uniform_bufs: [sun_buf0, sun_buf1, sun_buf2, sun_buf3],
            sun_pass_bgs: [sun_bg0, sun_bg1, sun_bg2, sun_bg3],
            local_pass_uniform_bufs: local_bufs
                .try_into()
                .expect("local atlas tile pass buffers"),
            local_pass_bgs: local_bgs
                .try_into()
                .expect("local atlas tile pass bind groups"),
            map_opaque_pipeline,
            map_cutout_pipeline,
            actor_opaque_pipeline,
            actor_cutout_pipeline,
            smoke_atlas_tex,
            smoke_tiles: [None; MAX_SMOKE_SHADOW_CASTERS],
            smoke_voxel_sun_src: Vec3::ZERO,
            smoke_voxel_u: Vec3::X,
            smoke_voxel_v: Vec3::Y,
            active_smoke_voxel_count: 0,
            smoke_projector,
            cascades: SUN_CASCADE_SIZES.map(CascadeState::new),
            active_sun_cascades: 0,
            sun_enabled: false,
            local_slots: [LocalShadowSlotState::default(); MAX_LOCAL_SHADOW_SLOTS],
            active_local_count: 0,
            omni_slots: [OmniShadowSlotState::default(); MAX_OMNI_SHADOW_CASTERS],
            active_omni_count: 0,
        }
    }
}
