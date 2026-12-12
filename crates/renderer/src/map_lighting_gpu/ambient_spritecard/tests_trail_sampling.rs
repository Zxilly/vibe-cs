use wgpu::AddressMode::{ClampToEdge, Repeat};

use crate::gpu::GpuContext;

use super::trail::TRAIL;

const FIXTURE: &str = r"
@group(0) @binding(0) var base: texture_2d<f32>;
@group(0) @binding(1) var layer: texture_2d<f32>;
@group(0) @binding(2) var wrap: sampler;
@group(0) @binding(3) var clamp_v: sampler;
@group(0) @binding(4) var clamp_uv: sampler;

@vertex
fn vs_test(@builtin(vertex_index) vertex: u32) -> @builtin(position) vec4<f32> {
    let corners = array(vec2(-1.0, -1.0), vec2(3.0, -1.0), vec2(-1.0, 3.0));
    return vec4(corners[vertex], 0.0, 1.0);
}

@fragment
fn fs_test(@builtin(position) pixel: vec4<f32>) -> @location(0) vec4<f32> {
    let outside = vec2(1.25, 1.25);
    let wrapped = spritecard_trail_sample(base, wrap, clamp_v, clamp_uv, outside, false, 0u);
    let v_only = spritecard_trail_sample(base, wrap, clamp_v, clamp_uv, outside, false, 16384u);
    let both = spritecard_trail_sample(base, wrap, clamp_v, clamp_uv, outside, true, 16384u);
    let uv = spritecard_trail_sheet_uv(
        vec4(0.5), vec4(0.125, 0.125, 0.375, 0.375), vec4(0.625, 0.125, 0.875, 0.375),
        vec4(0.25, 0.25, 0.75, 0.75),
    );
    let packed_uv = vec4(uv.x * 2.0, uv.y, uv.z * 2.0, uv.w);
    let animated = spritecard_trail_frames(
        base, wrap, clamp_v, clamp_uv, packed_uv, 0.25, 2.0, false, false, 32768u | 1024u,
    );
    let single = spritecard_trail_frames(
        base, wrap, clamp_v, clamp_uv, packed_uv, -1.0, 2.0, false, false, 32768u | 1024u,
    );
    let layered = spritecard_trail_frames(
        layer, wrap, clamp_v, clamp_uv, uv, 0.5, 1.0, true, false, 32768u | 1024u,
    );
    let mixed = spritecard_trail_layer_mix(animated, layered, 0u, 1.0);
    let alpha = spritecard_trail_feather(
        0.5, 0.5, 0.5, vec3(0.0, 0.0, 2.0), vec3(0.0), vec3(0.0, 0.0, 1.0),
        vec2(0.0, 1.0), vec2(0.0, 0.25), vec2(1.0, 3.0), 0.5,
    );
    let outputs = array(
        wrapped, v_only, both, animated, single, mixed,
        spritecard_trail_blend_output(mixed.rgb, alpha, 0.0),
        spritecard_trail_blend_output(mixed.rgb, alpha, -1.0),
    );
    return outputs[u32(pixel.x)];
}
";

#[test]
fn ambient_trail_reflected_sampling_and_feather_rasterize_on_vulkan() {
    let gpu = GpuContext::new(None).expect("headless Vulkan GPU context");
    let device = &gpu.device;
    let source = format!("{TRAIL}\n{FIXTURE}");
    let module = wgpu::naga::front::wgsl::parse_str(&source).expect("trail WGSL parses");
    wgpu::naga::valid::Validator::new(
        wgpu::naga::valid::ValidationFlags::all(),
        wgpu::naga::valid::Capabilities::all(),
    )
    .validate(&module)
    .expect("trail raster WGSL validates");
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("VS144/PS1536 sampling contract"),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });

    let make_texture = |format, width, height, usage| {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some("trail sampling fixture"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            view_formats: &[],
            texture_binding_view_dimension: None,
        })
    };
    let fixture_texture = |colors: [[u8; 4]; 4]| {
        let texture = make_texture(
            wgpu::TextureFormat::Rgba8Unorm,
            2,
            2,
            wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        );
        gpu.queue.write_texture(
            texture.as_image_copy(),
            bytemuck::cast_slice(&colors),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(8),
                rows_per_image: None,
            },
            texture.size(),
        );
        texture.create_view(&wgpu::TextureViewDescriptor::default())
    };
    let base = fixture_texture([
        [255, 0, 0, 255],
        [0, 255, 0, 255],
        [0, 0, 255, 255],
        [255, 255, 255, 255],
    ]);
    let layer = fixture_texture([[255, 0, 255, 255]; 4]);
    let sampler = |address_mode_u, address_mode_v| {
        device.create_sampler(&wgpu::SamplerDescriptor {
            address_mode_u,
            address_mode_v,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        })
    };
    let wrap = sampler(Repeat, Repeat);
    let clamp_v = sampler(Repeat, ClampToEdge);
    let clamp_uv = sampler(ClampToEdge, ClampToEdge);

    let format = wgpu::TextureFormat::Rgba32Float;
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("VS144/PS1536 sampling contract"),
        layout: None,
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs_test"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[],
        },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs_test"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(format.into())],
        }),
        multiview_mask: None,
        cache: None,
    });
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("trail fixture textures and samplers"),
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&base),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(&layer),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(&wrap),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::Sampler(&clamp_v),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: wgpu::BindingResource::Sampler(&clamp_uv),
            },
        ],
    });
    let expected: [[f32; 4]; 8] = [
        [1.0, 0.0, 0.0, 1.0],
        [0.0, 0.0, 1.0, 1.0],
        [1.0, 1.0, 1.0, 1.0],
        [0.75, 0.25, 0.0, 1.0],
        [1.0, 0.0, 0.0, 1.0],
        [0.75, 0.0, 0.0, 1.0],
        [0.046_875, 0.0, 0.0, 0.0],
        [0.75, 0.0, 0.0, 0.0625],
    ];
    let output = make_texture(
        format,
        expected.len() as u32,
        1,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
    let view = output.create_view(&wgpu::TextureViewDescriptor::default());
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("trail fixture readback"),
        size: std::mem::size_of_val(&expected) as u64,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &group, &[]);
        pass.draw(0..3, 0..1);
    }
    encoder.copy_texture_to_buffer(
        output.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &readback,
            layout: wgpu::TexelCopyBufferLayout::default(),
        },
        output.size(),
    );
    gpu.queue.submit(Some(encoder.finish()));
    let slice = readback.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |result| tx.send(result).unwrap());
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    rx.recv().unwrap().unwrap();
    let bytes = slice.get_mapped_range().unwrap();
    assert_eq!(bytemuck::cast_slice::<u8, [f32; 4]>(&bytes), expected);
}
