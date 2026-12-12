use crate::gpu::GpuContext;

pub(super) const TRAIL: &str = include_str!("../../shaders/ambient_trail.wgsl");

#[test]
fn ambient_spritecard_trail_expansion_and_texture_layer_mix_on_vulkan() {
    let source = format!(
        "{TRAIL}\n{}",
        r"
@group(0) @binding(0) var<storage, read_write> result: array<vec4<f32>, 3>;
@compute @workgroup_size(1)
fn main() {
    let points = array(
        vec4(0.0, -2.0, 0.0, 1.0), vec4(0.0, 0.0, 0.0, 2.0),
        vec4(0.0, 1.0, 0.0, 3.0), vec4(0.0, 4.0, 0.0, 4.0),
    );
    let eye = vec3(0.0, 0.0, 8.0);
    let corner = vec2(1.0, 0.0);
    result[0] = vec4(spritecard_trail_vertex(points, eye, corner), 1.0);
    result[1] = vec4(spritecard_trail_uv(corner, vec4(0.0, 0.0, 1.0, 1.0)), 0.0, 1.0);
    result[2] = spritecard_trail_layer_mix(
        vec4(1.0, 0.75, 0.5, 0.25), vec4(0.5, 1.0, 0.25, 0.5), 0u, 0.5,
    );
}
"
    );
    let module = wgpu::naga::front::wgsl::parse_str(&source).expect("trail geometry WGSL parses");
    wgpu::naga::valid::Validator::new(
        wgpu::naga::valid::ValidationFlags::all(),
        wgpu::naga::valid::Capabilities::all(),
    )
    .validate(&module)
    .expect("trail geometry WGSL validates");

    let gpu = GpuContext::new(None).expect("headless Vulkan GPU context");
    let device = &gpu.device;
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("VS144 trail geometry contract"),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("VS144 trail geometry contract"),
        layout: None,
        module: &shader,
        entry_point: Some("main"),
        compilation_options: wgpu::PipelineCompilationOptions::default(),
        cache: None,
    });
    let buffer = |usage| {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("VS144 trail geometry contract"),
            size: 48,
            usage,
            mapped_at_creation: false,
        })
    };
    let output = buffer(wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC);
    let readback = buffer(wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST);
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("VS144 trail geometry contract"),
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: output.as_entire_binding(),
        }],
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    {
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor::default());
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups(1, 1, 1);
    }
    encoder.copy_buffer_to_buffer(&output, 0, &readback, 0, 48);
    gpu.queue.submit(Some(encoder.finish()));
    let slice = readback.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |result| tx.send(result).unwrap());
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    rx.recv().unwrap().unwrap();
    let bytes = slice.get_mapped_range().unwrap();
    let result: &[f32] = bytemuck::cast_slice(&bytes);
    assert_eq!(
        result,
        &[
            2.5, 0.4375, 0.0, 1.0, 1.0, 0.5, 0.0, 1.0, 0.75, 0.75, 0.3125, 0.1875
        ],
    );
}
