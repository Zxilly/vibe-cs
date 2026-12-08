use glam::{Mat4, Vec3};
use wgpu::util::DeviceExt;

use crate::{
    actor_cosmetics_gpu::ActorVertexFull,
    gpu::GpuContext,
    pipelines::{DEPTH_FORMAT, MapVertex},
    smoke_gpu::SMOKE_GRID_EDGE,
};

use super::{
    LOCAL_SHADOW_ATLAS_SIZE, MAX_LOCAL_SHADOW_SLOTS, MAX_SMOKE_SHADOW_CASTERS, SHADOW_CASTER_WGSL,
    SMOKE_SHADOW_TILE_BYTES, SMOKE_SHADOW_TILE_EDGE, SUN_CASCADE_0_SIZE, SUN_CASCADE_1_SIZE,
    ShadowPassUniforms, ShadowSystem, ShadowSystemUniforms, create_shadow_sample_bgl,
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

        // 1. Sun 2-layer 2048x2048 Depth32Float active & static-cache textures.
        let sun_size = wgpu::Extent3d {
            width: SUN_CASCADE_0_SIZE,
            height: SUN_CASCADE_0_SIZE,
            depth_or_array_layers: 2,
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
            array_layer_count: Some(2),
            ..Default::default()
        });
        let sun_depth_layer_views = [
            sun_depth_tex.create_view(&wgpu::TextureViewDescriptor {
                label: Some("shadow-sun-csm-layer0"),
                dimension: Some(wgpu::TextureViewDimension::D2),
                base_array_layer: 0,
                array_layer_count: Some(1),
                ..Default::default()
            }),
            sun_depth_tex.create_view(&wgpu::TextureViewDescriptor {
                label: Some("shadow-sun-csm-layer1"),
                dimension: Some(wgpu::TextureViewDimension::D2),
                base_array_layer: 1,
                array_layer_count: Some(1),
                ..Default::default()
            }),
        ];

        let static_sun_depth_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("shadow-sun-static-cache-depth"),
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
        let static_sun_depth_array_view =
            static_sun_depth_tex.create_view(&wgpu::TextureViewDescriptor {
                label: Some("shadow-sun-static-array-view"),
                dimension: Some(wgpu::TextureViewDimension::D2Array),
                base_array_layer: 0,
                array_layer_count: Some(2),
                ..Default::default()
            });
        let static_sun_depth_layer_views = [
            static_sun_depth_tex.create_view(&wgpu::TextureViewDescriptor {
                label: Some("shadow-sun-static-layer0"),
                dimension: Some(wgpu::TextureViewDimension::D2),
                base_array_layer: 0,
                array_layer_count: Some(1),
                ..Default::default()
            }),
            static_sun_depth_tex.create_view(&wgpu::TextureViewDescriptor {
                label: Some("shadow-sun-static-layer1"),
                dimension: Some(wgpu::TextureViewDimension::D2),
                base_array_layer: 1,
                array_layer_count: Some(1),
                ..Default::default()
            }),
        ];

        // 2. 2x2 512px Local Dynamic Shadow Atlas (1024x1024 Depth32Float).
        let local_depth_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("shadow-local-2x2-atlas-depth"),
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
            label: Some("shadow-local-2x2-atlas-view"),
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
                | wgpu::TextureUsages::COPY_DST
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: Some(wgpu::TextureViewDimension::D2Array),
        });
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
        let sample_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("shadow-sample-bg"),
            layout: &sample_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: sample_uniform_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&sun_depth_array_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&local_depth_view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(&cmp_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(&smoke_atlas_view),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::Sampler(&smoke_atlas_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: wgpu::BindingResource::TextureView(&static_sun_depth_array_view),
                },
            ],
        });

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
        let (sun_buf0, sun_bg0) = make_pass_buf_bg("shadow-sun-pass-u0", "shadow-sun-pass-bg0");
        let (sun_buf1, sun_bg1) = make_pass_buf_bg("shadow-sun-pass-u1", "shadow-sun-pass-bg1");
        let (loc_buf0, loc_bg0) = make_pass_buf_bg("shadow-local-pass-u0", "shadow-local-pass-bg0");
        let (loc_buf1, loc_bg1) = make_pass_buf_bg("shadow-local-pass-u1", "shadow-local-pass-bg1");
        let (loc_buf2, loc_bg2) = make_pass_buf_bg("shadow-local-pass-u2", "shadow-local-pass-bg2");
        let (loc_buf3, loc_bg3) = make_pass_buf_bg("shadow-local-pass-u3", "shadow-local-pass-bg3");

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
            bind_group_layouts: &[
                Some(&pass_bgl),
                Some(&actor_skin_bgl),
                Some(actor_mat_bgl),
            ],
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

        let map_opaque_pipeline =
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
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

        let map_cutout_pipeline =
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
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
                depth_stencil: Some(depth_state.clone()),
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
                depth_stencil: Some(depth_state),
                multisample: single_sample,
                multiview_mask: None,
                cache,
            });

        let smoke_voxels = SMOKE_GRID_EDGE * SMOKE_GRID_EDGE * SMOKE_GRID_EDGE;
        Self {
            sample_bgl,
            sample_bg,
            sample_uniform_buf,
            uniforms,
            actor_skin_bgl,
            sun_depth_tex,
            sun_depth_layer_views,
            static_sun_depth_tex,
            static_sun_depth_layer_views,
            local_depth_tex,
            local_depth_view,
            sun_pass_uniform_bufs: [sun_buf0, sun_buf1],
            sun_pass_bgs: [sun_bg0, sun_bg1],
            local_pass_uniform_bufs: [loc_buf0, loc_buf1, loc_buf2, loc_buf3],
            local_pass_bgs: [loc_bg0, loc_bg1, loc_bg2, loc_bg3],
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
            smoke_core_grid: vec![0.0; smoke_voxels],
            smoke_expanded_grid: vec![0.0; smoke_voxels],
            smoke_tile_scratch: vec![0u8; SMOKE_SHADOW_TILE_BYTES],
            cascades: [
                CascadeState::new(SUN_CASCADE_0_SIZE),
                CascadeState::new(SUN_CASCADE_1_SIZE),
            ],
            active_sun_cascades: 0,
            sun_enabled: false,
            local_slots: [LocalShadowSlotState::default(); MAX_LOCAL_SHADOW_SLOTS],
            active_local_count: 0,
        }
    }
}
