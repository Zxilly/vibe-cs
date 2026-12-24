use super::{
    tests::readback_rgba8,
    tests_sao::{HEIGHT, TRIANGLE, WIDTH, depth_fixture},
};
use crate::gpu::GpuContext;

#[test]
fn deferred_particle_visibility_uses_receiver_depth_and_blends_cascades() {
    use crate::smoke_gpu::{DeferredParticleShadows, ParticleShadowParams};
    use bytemuck::Zeroable;

    let gpu = GpuContext::new(None).expect("gpu context");
    let device = &gpu.device;
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let pipeline = DeferredParticleShadows::new(device, format);
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    let depth = depth_fixture(&gpu, &mut encoder, 1, [1.0, 16.0], [4.0, 2.0], 60);
    gpu.queue.submit([encoder.finish()]);
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        compare: Some(wgpu::CompareFunction::LessEqual),
        min_filter: wgpu::FilterMode::Linear,
        mag_filter: wgpu::FilterMode::Linear,
        ..Default::default()
    });
    let out = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("particle-visibility"),
        size: depth.texture().size(),
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let view = out.create_view(&wgpu::TextureViewDescriptor::default());
    let draw = |params: &ParticleShadowParams| {
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        pipeline.encode(
            device,
            &mut encoder,
            params,
            &depth,
            &depth,
            &sampler,
            &view,
        );
        gpu.queue.submit([encoder.finish()]);
        let data = readback_rgba8(&gpu, &out, WIDTH, HEIGHT);
        [64, 40].map(|x| data[((48 * WIDTH + x) * 4 + 2) as usize])
    };
    let mut p = ParticleShadowParams::zeroed();
    assert_eq!(draw(&p), [255; 2]);
    let (w, h) = (WIDTH as f32, HEIGHT as f32);
    p.viewport = [1.0 / w, 1.0 / h, w, h];
    p.rays = [[0.0, 0.0, 1.0, 0.0]; 3];
    p.forward = p.rays[0];
    p.depth = [0.0, 1.0, -15.0 / 16.0, 1.0];
    p.count = 1;
    p.world_to_shadow[0][3] = [0.75, 0.5, 0.7, 1.0];
    p.tiles[0] = [-0.25, 0.0, 1.0, 1.0];
    p.distance_fade = [2.0, 0.25];
    p.atlas_edge = [0.0, 0.0, 0.0, 2.0];
    // All taps shadowed. Receiver distances 2 and 4 give 0 and 50% fade.
    let [near, far] = draw(&p);
    assert_eq!(near, 0);
    assert!(far.abs_diff(128) <= 1);
    // The footprint now covers columns 57..=60, only the last of which is occluded.
    p.tiles[0][0] = 60.25 / w - 0.75;
    let [near, far] = draw(&p);
    assert!(
        near.abs_diff(191) <= 1 && far.abs_diff(223) <= 1,
        "{near}, {far}"
    );
    p.tiles[0][0] = -0.25;
    p.count = 2;
    p.world_to_shadow[1][3] = [0.5, 0.5, 0.0, 1.0];
    p.tiles[1] = [0.0, 0.0, 1.0, 1.0];
    let [near, far] = draw(&p);
    assert!(
        near.abs_diff(128) <= 1 && far.abs_diff(191) <= 1,
        "{near}, {far}"
    );
    p.world_to_shadow[0][3][0] = 1.1;
    assert_eq!(draw(&p), [255; 2]);
}

#[test]
fn filtered_particle_blue_limits_faded_csm_independently_of_sao() {
    use crate::{
        actor_cosmetics_gpu::ActorPbrPipelines,
        camera::CameraRig,
        engine::ShadowMode,
        map_lighting_gpu::MapFullPipelines,
        shadows_gpu::{
            SHADOW_SAMPLE_WGSL, ShadowFrameInput, ShadowSystem, create_shadow_sample_bgl,
        },
        smoke_gpu::ParticleShadowBuffer,
    };
    use wgpu::util::DeviceExt;

    let gpu = GpuContext::new(None).expect("gpu context");
    let device = &gpu.device;
    let layout = create_shadow_sample_bgl(device);
    let actors = ActorPbrPipelines::new(&gpu, &layout);
    let maps = MapFullPipelines::new(&gpu, &layout);
    let mut shadows = ShadowSystem::new(&gpu, &maps.depth_material_bgl, &actors.material_bgl);
    let camera = CameraRig::default().matrices(1.0);
    let frame = ShadowFrameInput::from_engine_mode(ShadowMode::All, &camera, glam::Vec3::Y, None);
    shadows.prepare_frame(&gpu.queue, &frame);

    let source = format!(
        "{SHADOW_SAMPLE_WGSL}
        {TRIANGLE}
        @vertex fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {{
            return triangle(i, 0.0);
        }}
        @fragment fn fs_main(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {{
            return vec4(sample_screen_sao(pos.xy), particle_sun_visibility(0.25, 3.0, pos.xy),
                        particle_sun_visibility(0.25, 0.0, pos.xy), 1.0);
        }}"
    );
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("filtered-particle-consumer"),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let pipeline = super::pass_helpers::create_fs_pipeline(
        device,
        None,
        "filtered-particle-consumer",
        &[None, None, None, Some(&layout)],
        &shader,
        "fs_main",
        format,
    );
    let desc = wgpu::TextureDescriptor {
        label: Some("particle-test"),
        size: wgpu::Extent3d {
            width: 2,
            height: 1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
        texture_binding_view_dimension: None,
    };
    let input = |bytes: &[u8]| {
        device
            .create_texture_with_data(
                &gpu.queue,
                &desc,
                wgpu::util::TextureDataOrder::LayerMajor,
                bytes,
            )
            .create_view(&wgpu::TextureViewDescriptor::default())
    };
    let sao = input(&[73, 0, 0, 255, 73, 0, 0, 255]);
    let filtered = input(&[0, 255, 32, 255, 0, 255, 255, 255]);
    let out = device.create_texture(&wgpu::TextureDescriptor {
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        ..desc
    });
    let view = out.create_view(&wgpu::TextureViewDescriptor::default());
    let draw = |particle| {
        let group = shadows.bind_group_with_screen_shadows(device, &sao, [8, 4], particle);
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations::default(),
                })],
                ..Default::default()
            });
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(3, &group, &[]);
            pass.draw(0..3, 0..1);
        }
        gpu.queue.submit([encoder.finish()]);
        readback_rgba8(&gpu, &out, 2, 1)
    };
    assert_eq!(draw(None), [73, 64, 64, 255, 73, 64, 64, 255]);
    // At distance 3 the fade is 0.5, so CSM rises to 0.625 before the minimum.
    let particle = ParticleShadowBuffer {
        view: &filtered,
        inverse_view_size: [0.5, 1.0],
        distance_fade: [-0.25, 0.25],
    };
    assert_eq!(draw(Some(particle)), [73, 32, 32, 255, 73, 159, 64, 255]);
}
