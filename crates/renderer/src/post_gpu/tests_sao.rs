use crate::{
    actor_cosmetics_gpu::ActorPbrPipelines,
    camera::perspective_rh,
    gpu::GpuContext,
    map_lighting_gpu::MapFullPipelines,
    pipelines::DEPTH_FORMAT,
    shadows_gpu::{SHADOW_SAMPLE_WGSL, ShadowSystem, create_shadow_sample_bgl},
};

use super::{
    PostProcessStack, SaoInputs, SaoLayer, pass_helpers::create_fs_pipeline, tests::readback_rgba8,
};

const WIDTH: u32 = 129;
const HEIGHT: u32 = 97;
const VIEWPORT: [u32; 4] = [13, 11, 103, 75];
const TRIANGLE: &str = r"
    fn triangle(i: u32, z: f32) -> vec4<f32> {
        let p = array(vec2(-1.0, -1.0), vec2(3.0, -1.0), vec2(-1.0, 3.0));
        return vec4(p[i % 3u], z, 1.0);
    }
";

fn depth_fixture(
    gpu: &GpuContext,
    encoder: &mut wgpu::CommandEncoder,
    samples: u32,
    clip: [f32; 2],
    distances: [f32; 2],
    occluder_x: u32,
) -> wgpu::TextureView {
    let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("sao-test-depth"),
        size: wgpu::Extent3d {
            width: WIDTH,
            height: HEIGHT,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: samples,
        dimension: wgpu::TextureDimension::D2,
        format: DEPTH_FORMAT,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let depth_view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    let [near, far] = clip;
    let [back, front] = distances.map(|z| (1.0 - near / z) / (1.0 - near / far));
    let src = format!(
        "{TRIANGLE}
        @vertex fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {{
            return triangle(i, select({back}, {front}, i >= 3u));
        }}"
    );
    let shader = gpu
        .device
        .create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("sao-test-depth"),
            source: wgpu::ShaderSource::Wgsl(src.into()),
        });
    let pipeline = gpu
        .device
        .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("sao-test-depth"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            fragment: None,
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState {
                count: samples,
                ..Default::default()
            },
            multiview_mask: None,
            cache: None,
        });
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        let [x, y, w, h] = VIEWPORT;
        pass.set_viewport(x as f32, y as f32, w as f32, h as f32, 0.0, 1.0);
        pass.set_scissor_rect(x, y, w, h);
        pass.set_pipeline(&pipeline);
        pass.draw(0..3, 0..1);
        pass.set_scissor_rect(occluder_x, y + 16, 9, h - 32);
        pass.draw(3..6, 0..1);
    }
    depth_view
}

#[test]
fn pre_shading_sao_samples_independent_world_and_viewmodel_depth_with_white_fallback() {
    let gpu = GpuContext::new(None).expect("gpu context");
    let shadow_layout = create_shadow_sample_bgl(&gpu.device);
    let mut actors = ActorPbrPipelines::new(&gpu, &shadow_layout);
    let maps = MapFullPipelines::new(&gpu, &shadow_layout);
    let shadows = ShadowSystem::new(&gpu, &maps.material_bgl, &actors.material_bgl);
    let mut stack = PostProcessStack::new(&gpu);
    let source = format!(
        "{SHADOW_SAMPLE_WGSL}
        {TRIANGLE}
        @vertex fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {{
            return triangle(i, 0.0);
        }}
        @fragment fn fs_main(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {{
            return vec4(sample_screen_sao(pos.xy), 0.5, 0.75, 1.0);
        }}"
    );
    let shader = gpu
        .device
        .create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("sao-test-lighting"),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let pipeline = create_fs_pipeline(
        &gpu.device,
        None,
        "sao-test-lighting",
        &[None, None, None, Some(shadows.bind_group_layout())],
        &shader,
        "fs_main",
        format,
    );
    let outputs: [_; 3] = std::array::from_fn(|_| {
        gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("sao-test-output"),
            size: wgpu::Extent3d {
                width: WIDTH,
                height: HEIGHT,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        })
    });
    for samples in [1, 2, 4]
        .into_iter()
        .filter(|&n| gpu.resolve_sample_count(n) == n)
    {
        actors.ensure_variant(&gpu, samples);
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        let world_clip = [4.0, 24_000.0];
        let vm_clip = [0.5, 128.0];
        let world = depth_fixture(&gpu, &mut encoder, samples, world_clip, [45.0, 38.0], 38);
        let vm = depth_fixture(&gpu, &mut encoder, 1, vm_clip, [14.0, 12.0], 87);
        let make_inputs = |depth, [z_near, z_far]: [f32; 2], strength| SaoInputs {
            depth,
            projection: perspective_rh(1.1, VIEWPORT[2] as f32 / VIEWPORT[3] as f32, z_near, z_far),
            z_near,
            z_far,
            viewport: VIEWPORT,
            strength,
        };
        stack.prepare_sao(
            &gpu.queue,
            &shadows,
            SaoLayer::World,
            Some(make_inputs(&world, world_clip, 0.55)),
        );
        stack.prepare_sao(
            &gpu.queue,
            &shadows,
            SaoLayer::Viewmodel,
            Some(make_inputs(&vm, vm_clip, 0.85)),
        );
        let world_bg = stack
            .run_sao(&mut encoder, SaoLayer::World)
            .expect("world SAO");
        let vm_bg = stack
            .run_sao(&mut encoder, SaoLayer::Viewmodel)
            .expect("viewmodel SAO");
        for (texture, bg) in outputs.iter().zip([world_bg, vm_bg, shadows.bind_group()]) {
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(3, bg, &[]);
            pass.draw(0..3, 0..1);
        }
        gpu.queue.submit([encoder.finish()]);
        let [world, vm, off] = outputs
            .each_ref()
            .map(|tex| readback_rgba8(&gpu, tex, WIDTH, HEIGHT));
        for (image, contact, clear) in [(&world, 38..47, 87..96), (&vm, 87..96, 38..47)] {
            let row_min = |xs: std::ops::Range<u32>| {
                (30..67)
                    .flat_map(|y| {
                        xs.clone()
                            .map(move |x| image[((y * WIDTH + x) * 4) as usize])
                    })
                    .min()
                    .unwrap()
            };
            assert!(
                row_min(contact.start - 6..contact.end + 6) < 249,
                "{samples}x SAO contact"
            );
            assert_eq!(row_min(clear), 255, "{samples}x independent SAO layers");
            assert_eq!(image[0], 255, "{samples}x letterbox is unoccluded");
            assert!(
                image
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .zip(off.as_chunks::<4>().0)
                    .all(|(a, b)| a[1..] == b[1..])
            );
        }
        assert!(off.as_chunks::<4>().0.iter().all(|pixel| pixel[0] == 255));
        stack.prepare_sao(&gpu.queue, &shadows, SaoLayer::World, None);
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        assert!(stack.run_sao(&mut encoder, SaoLayer::World).is_none());
    }
}

#[test]
fn scene_shaders_consume_sao_only_in_indirect_lighting() {
    let map = include_str!("../shaders/map_full.wgsl");
    let actor = include_str!("../shaders/actor_pbr.wgsl");
    let composite = include_str!("../shaders/post.wgsl");
    assert!(map.contains("if (!is_sky && frame.render_params.z < 0.5 && !is_glass)"));
    assert!(map.contains("diffuse_albedo * indirect_light * indirect_ao * energy_keep"));
    assert!(map.contains("ibl_spec * spec_ao\n        + (diffuse_albedo + sun_spec)"));
    assert!(actor.contains("base_diffuse * diffuse_weight * probe.rgb * indirect_ao"));
    assert!(actor.contains("indirect_fresnel * radiance * indirect_ao"));
    assert!(actor.contains("compute_specular_ao(ndotv, indirect_ao, roughness)"));
    assert!(actor.contains("outgoing = indirect + direct + base_diffuse * dyn_pt_light + dyn_pt_spec + local_lighting + sticker_self_illum"));
    assert!(!composite.contains("sao_tex"));
}

#[test]
fn sao_depth_keys_stay_below_sky_sentinel_and_separate_viewmodel_edges() {
    use super::sao::sao_depth_key_params;
    use crate::post_gpu::SaoLayer;
    let key = |z: f32, inv: f32| (z.abs() * inv).clamp(0.0, 0.999);
    let weight = |a: f32, b: f32, scale: f32| (1.0 - (a - b).abs() * scale).max(0.0);
    let (world_scale, world_inv) = sao_depth_key_params(SaoLayer::World);
    // Far world geometry (old 0.0002 key clamped to 1.0 at 5000u == sky sentinel).
    for z in [5_000.0_f32, 8_000.0, 20_000.0] {
        assert!(key(z, world_inv) < 0.999, "world key at {z} collides with sky");
    }
    assert!(weight(key(1000.0, world_inv), key(1001.0, world_inv), world_scale) > 0.5);
    assert!(weight(key(1000.0, world_inv), key(1003.0, world_inv), world_scale) < 1e-6);
    let (vm_scale, vm_inv) = sao_depth_key_params(SaoLayer::Viewmodel);
    // Hand at 10u over gun at 11u must not bleed; same-surface 0.1u steps must blend.
    assert!(weight(key(10.0, vm_inv), key(11.0, vm_inv), vm_scale) < 1e-6);
    assert!(weight(key(10.0, vm_inv), key(10.1, vm_inv), vm_scale) > 0.8);
    assert!(key(40.0, vm_inv) < 0.999);
}
