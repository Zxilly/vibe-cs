//! FSR 3 render-res input pre-pass: stored static-world + sky motion vectors (`Rg16Float`) and a
//! reactive mask (`R8Unorm`) built from the isolated fire / HE bloom radiance.
//!
//! Written by a single fullscreen fragment pass with two colour targets (MRT) so no
//! adapter-specific storage-format features are required (`R8Unorm` / `Rg16Float` are not
//! base WebGPU storage formats and the device does not request
//! `TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES`).

use super::targets::TexturePair;

pub(super) const MOTION_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rg16Float;
pub(super) const REACTIVE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R8Unorm;

/// Builds the pre-pass bind group layout + MRT pipeline.
pub(super) fn build_pipeline(
    device: &wgpu::Device,
) -> (wgpu::BindGroupLayout, wgpu::RenderPipeline) {
    let fs = wgpu::ShaderStages::FRAGMENT;
    let tex = |binding: u32, sample_type: wgpu::TextureSampleType| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: fs,
        ty: wgpu::BindingType::Texture {
            sample_type,
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    };
    let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("fsr3-inputs-bgl"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: fs,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            tex(1, wgpu::TextureSampleType::Depth),
            tex(2, wgpu::TextureSampleType::Float { filterable: true }),
            wgpu::BindGroupLayoutEntry {
                binding: 3,
                visibility: fs,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
            tex(4, wgpu::TextureSampleType::Float { filterable: true }),
            tex(5, wgpu::TextureSampleType::Depth),
        ],
    });
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("fsr3-inputs-shader"),
        source: wgpu::ShaderSource::Wgsl(include_str!("../shaders/fsr3_inputs.wgsl").into()),
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("fsr3-inputs-layout"),
        bind_group_layouts: &[Some(&bgl)],
        immediate_size: 0,
    });
    let pipe = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("fsr3-inputs"),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vs_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[],
        },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some("fs_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(MOTION_FORMAT.into()), Some(REACTIVE_FORMAT.into())],
        }),
        multiview_mask: None,
        cache: None,
    });
    (bgl, pipe)
}

/// Allocates the render-res `(motion, reactive)` targets.
pub(super) fn create_targets(device: &wgpu::Device, w: u32, h: u32) -> (TexturePair, TexturePair) {
    (
        TexturePair::new(device, "fsr3-motion", w, h, MOTION_FORMAT),
        TexturePair::new(device, "fsr3-reactive", w, h, REACTIVE_FORMAT),
    )
}

/// Views consumed by [`run_inputs_pass`].
pub(super) struct InputsPassViews<'a> {
    pub uniforms: &'a wgpu::Buffer,
    pub depth: &'a wgpu::TextureView,
    pub reactive_src: &'a wgpu::TextureView,
    pub smoke_src: &'a wgpu::TextureView,
    pub vm_depth: &'a wgpu::TextureView,
    pub sampler: &'a wgpu::Sampler,
    pub motion_out: &'a wgpu::TextureView,
    pub reactive_out: &'a wgpu::TextureView,
}

/// Encodes the motion-vector + reactive-mask pre-pass, caching the bind group across steady-state frames.
pub(super) fn run_inputs_pass(
    encoder: &mut wgpu::CommandEncoder,
    device: &wgpu::Device,
    bgl: &wgpu::BindGroupLayout,
    pipe: &wgpu::RenderPipeline,
    v: &InputsPassViews<'_>,
    cache: &mut Option<(
        wgpu::TextureView,
        wgpu::TextureView,
        wgpu::TextureView,
        wgpu::TextureView,
        wgpu::BindGroup,
    )>,
) {
    let need_rebuild = !matches!(
        cache,
        Some((d, r, s, vm, _))
            if d == v.depth && r == v.reactive_src && s == v.smoke_src && vm == v.vm_depth
    );
    if need_rebuild {
        let tv = wgpu::BindingResource::TextureView;
        let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("fsr3-inputs-bg"),
            layout: bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: v.uniforms.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: tv(v.depth),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: tv(v.reactive_src),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(v.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: tv(v.smoke_src),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: tv(v.vm_depth),
                },
            ],
        });
        *cache = Some((
            v.depth.clone(),
            v.reactive_src.clone(),
            v.smoke_src.clone(),
            v.vm_depth.clone(),
            bg,
        ));
    }
    let bg = &cache.as_ref().expect("fsr3 inputs bg cached").4;
    let att = |view| {
        Some(wgpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                store: wgpu::StoreOp::Store,
            },
        })
    };
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("fsr3-inputs"),
        color_attachments: &[att(v.motion_out), att(v.reactive_out)],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    pass.set_pipeline(pipe);
    pass.set_bind_group(0, bg, &[]);
    pass.draw(0..3, 0..1);
}
