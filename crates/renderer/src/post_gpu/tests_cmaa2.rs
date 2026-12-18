use super::Cmaa2Pass;
use crate::gpu::GpuContext;

const SIZE: u32 = 32;
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

// Aliased 1:4 diagonal: white below the line `y = x / 4 + 4`, black above it.
const STAIRCASE_WGSL: &str = r"
@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(p * 2.0 - 1.0, 0.0, 1.0);
}
@fragment fn fs(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let p = vec2<i32>(pos.xy);
    return select(vec4<f32>(0.0, 0.0, 0.0, 1.0), vec4<f32>(1.0), p.y * 4 >= p.x + 16);
}
";

fn staircase(x: u32, y: u32) -> u8 {
    if y * 4 >= x + 16 { 255 } else { 0 }
}

#[test]
fn cmaa2_smooths_diagonal_staircase_and_keeps_flat_regions_bit_identical() {
    let gpu = GpuContext::new(None).expect("gpu context");
    let device = &gpu.device;
    let mut cmaa2 = Cmaa2Pass::new(device, FORMAT);
    let source = cmaa2.source_view(device, SIZE, SIZE);
    let out = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("cmaa2-test-out"),
        size: wgpu::Extent3d {
            width: SIZE,
            height: SIZE,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let out_view = out.create_view(&wgpu::TextureViewDescriptor::default());
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("cmaa2-test-staircase"),
        source: wgpu::ShaderSource::Wgsl(STAIRCASE_WGSL.into()),
    });
    let staircase_pipe = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("cmaa2-test-staircase"),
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
            targets: &[Some(FORMAT.into())],
        }),
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    });

    let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    {
        let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("cmaa2-test-fill"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &source,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        pass.set_pipeline(&staircase_pipe);
        pass.draw(0..3, 0..1);
    }
    cmaa2.encode(&mut enc, &out_view);
    gpu.queue.submit(Some(enc.finish()));
    let pixels = crate::post_gpu::tests::readback_rgba8(&gpu, &out, SIZE, SIZE);

    let mut smoothed = 0;
    for y in 0..SIZE {
        for x in 0..SIZE {
            let got = pixels[((y * SIZE + x) * 4) as usize];
            let src = staircase(x, y);
            let flat = (-2_i32..=2).all(|dy| {
                (-2_i32..=2).all(|dx| {
                    let (nx, ny) = (
                        (x as i32 + dx).clamp(0, SIZE as i32 - 1),
                        (y as i32 + dy).clamp(0, SIZE as i32 - 1),
                    );
                    staircase(nx as u32, ny as u32) == src
                })
            });
            if flat {
                assert_eq!(got, src, "flat pixel ({x}, {y}) must be bit-identical");
            } else if (16..=239).contains(&got) {
                smoothed += 1;
            }
        }
    }
    assert!(
        smoothed >= 12,
        "expected the staircase edge to be blended, only {smoothed} intermediate pixels"
    );
}
