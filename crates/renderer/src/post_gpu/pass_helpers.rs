pub(super) struct PostBindGroupLayouts {
    pub(super) sao_est_single_bgl: wgpu::BindGroupLayout,
    pub(super) sao_est_msaa_bgl: wgpu::BindGroupLayout,
    pub(super) sao_blur_bgl: wgpu::BindGroupLayout,
    pub(super) bloom_single_bgl: wgpu::BindGroupLayout,
    pub(super) bloom_msaa_bgl: wgpu::BindGroupLayout,
    pub(super) bloom_filter_bgl: wgpu::BindGroupLayout,
    pub(super) fire_bloom_bgl: wgpu::BindGroupLayout,
    pub(super) expo_hist_bgl: wgpu::BindGroupLayout,
    pub(super) expo_adapt_bgl: wgpu::BindGroupLayout,
    pub(super) fsr1_bgl: wgpu::BindGroupLayout,
    pub(super) comp_g0_single_bgl: wgpu::BindGroupLayout,
    pub(super) comp_g0_msaa_bgl: wgpu::BindGroupLayout,
    pub(super) comp_g1_bgl: wgpu::BindGroupLayout,
}

pub(super) fn create_post_bind_group_layouts(device: &wgpu::Device) -> PostBindGroupLayouts {
        // Bind group layouts
        let ubo = |binding: u32| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let tex2d = |binding: u32, filterable: bool| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let depth_entry = |binding: u32, multisampled: bool| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Depth,
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled,
            },
            count: None,
        };
        let sampler_entry = |binding: u32| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
            count: None,
        };

        let sao_est_single_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("sao-est-single-bgl"),
            entries: &[ubo(0), depth_entry(1, false)],
        });
        let sao_est_msaa_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("sao-est-msaa-bgl"),
            entries: &[ubo(0), depth_entry(1, true)],
        });
        let sao_blur_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("sao-blur-bgl"),
            entries: &[ubo(0), tex2d(2, false)],
        });

        let bloom_single_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("bloom-single-bgl"),
            entries: &[ubo(0), tex2d(1, true), tex2d(3, false), sampler_entry(4), depth_entry(5, false)],
        });
        let bloom_msaa_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("bloom-msaa-bgl"),
            entries: &[ubo(0), tex2d(1, true), tex2d(3, false), sampler_entry(4), depth_entry(5, true)],
        });
        let bloom_filter_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("bloom-filter-bgl"),
            entries: &[ubo(0), tex2d(1, true), tex2d(2, true), sampler_entry(4)],
        });
        let fire_bloom_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("fire-bloom-add-bgl"),
            entries: &[tex2d(1, true), sampler_entry(2)],
        });

        let storage = |binding, visibility, read_only| wgpu::BindGroupLayoutEntry {
            binding,
            visibility,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let expo_hist_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("expo-hist-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                storage(2, wgpu::ShaderStages::COMPUTE, false),
            ],
        });
        let expo_adapt_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("expo-adapt-bgl"),
            entries: &[ubo(0), tex2d(3, false), storage(4, wgpu::ShaderStages::FRAGMENT, true)],
        });

        let fsr1_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("fsr1-bgl"),
            entries: &[ubo(0), tex2d(1, false)],
        });

        let comp_g0_single_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("post-comp-g0-single-bgl"),
            entries: &[ubo(0), tex2d(1, true), sampler_entry(2), depth_entry(3, false)],
        });
        let comp_g0_msaa_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("post-comp-g0-msaa-bgl"),
            entries: &[ubo(0), tex2d(1, true), sampler_entry(2), depth_entry(3, true)],
        });
        let comp_g1_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("post-comp-g1-bgl"),
            entries: &[
                ubo(0),
                tex2d(1, false),
                tex2d(2, true),
                tex2d(3, false),
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D3,
                        multisampled: false,
                    },
                    count: None,
                },
                sampler_entry(5),
                tex2d(6, true),
                depth_entry(7, false),
            ],
        });

        PostBindGroupLayouts {
            sao_est_single_bgl,
            sao_est_msaa_bgl,
            sao_blur_bgl,
            bloom_single_bgl,
            bloom_msaa_bgl,
            bloom_filter_bgl,
            fire_bloom_bgl,
            expo_hist_bgl,
            expo_adapt_bgl,
            fsr1_bgl,
            comp_g0_single_bgl,
            comp_g0_msaa_bgl,
            comp_g1_bgl,
        }
}

pub(super) fn prepend_depth_helpers(binding: u32, multisampled: bool, body: &str) -> String {
    if multisampled {
        format!(
            "@group(0) @binding({binding}) var depth_tex: texture_depth_multisampled_2d;\n\
             fn load_depth_texel(pix: vec2<i32>) -> f32 {{ return textureLoad(depth_tex, pix, 0); }}\n\
             fn depth_dims() -> vec2<i32> {{ return vec2<i32>(textureDimensions(depth_tex)); }}\n\
             {body}"
        )
    } else {
        format!(
            "@group(0) @binding({binding}) var depth_tex: texture_depth_2d;\n\
             fn load_depth_texel(pix: vec2<i32>) -> f32 {{ return textureLoad(depth_tex, pix, 0); }}\n\
             fn depth_dims() -> vec2<i32> {{ return vec2<i32>(textureDimensions(depth_tex, 0)); }}\n\
             {body}"
        )
    }
}

pub(super) fn create_fs_pipeline(
    device: &wgpu::Device,
    cache: Option<&wgpu::PipelineCache>,
    label: &str,
    bind_group_layouts: &[Option<&wgpu::BindGroupLayout>],
    shader: &wgpu::ShaderModule,
    fs_entry: &str,
    target_format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(&format!("{label}-pl")),
        bind_group_layouts,
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(fs_entry),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: target_format,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache,
    })
}

pub(super) fn run_fs_pass(
    encoder: &mut wgpu::CommandEncoder,
    label: &str,
    target_view: &wgpu::TextureView,
    pipeline: &wgpu::RenderPipeline,
    bind_groups: &[&wgpu::BindGroup],
) {
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: target_view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    pass.set_pipeline(pipeline);
    for (i, bg) in bind_groups.iter().enumerate() {
        pass.set_bind_group(i as u32, *bg, &[]);
    }
    pass.draw(0..3, 0..1);
}

pub(super) fn run_additive_fs_pass(
    encoder: &mut wgpu::CommandEncoder,
    label: &str,
    target_view: &wgpu::TextureView,
    pipeline: &wgpu::RenderPipeline,
    bind_groups: &[&wgpu::BindGroup],
) {
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: target_view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Load,
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    pass.set_pipeline(pipeline);
    for (i, bg) in bind_groups.iter().enumerate() {
        pass.set_bind_group(i as u32, *bg, &[]);
    }
    pass.draw(0..3, 0..1);
}
