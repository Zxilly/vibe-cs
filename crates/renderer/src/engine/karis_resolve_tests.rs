use super::KarisResolve;
use crate::{gpu::GpuContext, pipelines::HDR_FORMAT};

fn f16_to_f32(h: u16) -> f32 {
    let exp = i32::from((h >> 10) & 0x1f);
    let man = f32::from(h & 0x3ff);
    let mag = match exp {
        0 => man * 2f32.powi(-24),
        31 => f32::INFINITY,
        e => (1.0 + man / 1024.0) * 2f32.powi(e - 15),
    };
    if h & 0x8000 != 0 { -mag } else { mag }
}

const FIREFLY_WGSL: &str = r"
@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(p * 2.0 - 1.0, 0.0, 1.0);
}
@fragment fn fs() -> @location(0) vec4<f32> { return vec4<f32>(100.0, 100.0, 100.0, 1.0); }
";

fn hdr_texture(device: &wgpu::Device, samples: u32, usage: wgpu::TextureUsages) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("karis-test-hdr"),
        size: wgpu::Extent3d {
            width: 4,
            height: 4,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: samples,
        dimension: wgpu::TextureDimension::D2,
        format: HDR_FORMAT,
        usage,
        view_formats: &[],
        texture_binding_view_dimension: None,
    })
}

#[test]
fn karis_resolve_suppresses_single_subsample_firefly_under_4x_msaa() {
    let gpu = GpuContext::new(None).expect("gpu context");
    let device = &gpu.device;
    let msaa = hdr_texture(
        device,
        4,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
    );
    let msaa_view = msaa.create_view(&wgpu::TextureViewDescriptor::default());
    let dst = hdr_texture(
        device,
        1,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
    let dst_view = dst.create_view(&wgpu::TextureViewDescriptor::default());

    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("karis-test-firefly"),
        source: wgpu::ShaderSource::Wgsl(FIREFLY_WGSL.into()),
    });
    // Sample mask 0b0001: the firefly lands in exactly one of the four sub-samples.
    let firefly = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("karis-test-firefly"),
        layout: None,
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(HDR_FORMAT.into())],
        }),
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState {
            count: 4,
            mask: 0b0001,
            alpha_to_coverage_enabled: false,
        },
        multiview_mask: None,
        cache: None,
    });

    let dim = 0.1_f32;
    let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    {
        let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("karis-test-fill"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &msaa_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color {
                        r: 0.1,
                        g: 0.1,
                        b: 0.1,
                        a: 1.0,
                    }),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        pass.set_pipeline(&firefly);
        pass.draw(0..3, 0..1);
    }
    KarisResolve::new(device, &msaa_view, gpu.pipeline_cache.as_ref()).encode(&mut enc, &dst_view);

    let staging = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("karis-test-staging"),
        size: 256 * 4,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    enc.copy_texture_to_buffer(
        dst.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &staging,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(256),
                rows_per_image: Some(4),
            },
        },
        wgpu::Extent3d {
            width: 4,
            height: 4,
            depth_or_array_layers: 1,
        },
    );
    gpu.queue.submit(Some(enc.finish()));
    let slice = staging.slice(..);
    slice.map_async(wgpu::MapMode::Read, |_| {});
    let _ = device.poll(wgpu::PollType::Wait {
        submission_index: None,
        timeout: None,
    });
    let data = slice.get_mapped_range().expect("mapped range").to_vec();
    staging.unmap();

    let resolved = f16_to_f32(u16::from_le_bytes([data[0], data[1]]));
    let box_avg = (100.0 + 3.0 * dim) / 4.0;
    let (w_hot, w_dim) = (1.0 / 101.0, 1.0 / (1.0 + dim));
    let expected = (100.0 * w_hot + 3.0 * dim * w_dim) / (w_hot + 3.0 * w_dim);
    assert!(
        (resolved - expected).abs() < 0.01,
        "karis resolve {resolved} != expected {expected}"
    );
    assert!(
        resolved < box_avg * 0.05,
        "firefly not suppressed: karis {resolved} vs box {box_avg}"
    );
}
