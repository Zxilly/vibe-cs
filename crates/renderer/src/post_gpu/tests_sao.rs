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

pub(super) const WIDTH: u32 = 129;
pub(super) const HEIGHT: u32 = 97;
const VIEWPORT: [u32; 4] = [13, 11, 103, 75];
pub(super) const TRIANGLE: &str = r"
    fn triangle(i: u32, z: f32) -> vec4<f32> {
        let p = array(vec2(-1.0, -1.0), vec2(3.0, -1.0), vec2(-1.0, 3.0));
        return vec4(p[i % 3u], z, 1.0);
    }
";

pub(super) fn depth_fixture(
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
    let shadows = ShadowSystem::new(&gpu, &maps.depth_material_bgl, &actors.material_bgl);
    let mut stack = PostProcessStack::new(&gpu);
    let mut proxies = super::AoProxies::new(
        &gpu,
        Some(&vibe_cs_source_assets::NativeAoLut {
            dims: [1; 3],
            red: vec![0],
        }),
    );
    proxies.push(
        &[vibe_cs_source_assets::NativeAoCapsule {
            bone: 0,
            radius: 2.0,
            points: [[0.0, 1.0, -45.0], [0.0, 2.0, -45.0]],
        }],
        glam::Mat4::IDENTITY,
        &[glam::Mat4::IDENTITY],
    );
    let source = format!(
        "{SHADOW_SAMPLE_WGSL}
        {TRIANGLE}
        @vertex fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {{
            return triangle(i, 0.0);
        }}
        @fragment fn fs_main(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {{
            return vec4(sample_screen_sao(pos.xy), sample_dynamic_ao(pos, vec3(0.0, 1.0, 0.0)), 0.75, 1.0);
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
        let world = depth_fixture(&gpu, &mut encoder, samples, world_clip, [45.0, 38.0], 22);
        let vm = depth_fixture(&gpu, &mut encoder, 1, vm_clip, [14.0, 12.0], 87);
        let make_inputs = |depth, [z_near, z_far]: [f32; 2]| SaoInputs {
            depth,
            proxies: None,
            projection: perspective_rh(1.1, VIEWPORT[2] as f32 / VIEWPORT[3] as f32, z_near, z_far),
            z_near,
            z_far,
            viewport: VIEWPORT,
        };
        let mut world_inputs = make_inputs(&world, world_clip);
        world_inputs.proxies = Some((&proxies, world_inputs.projection));
        stack.prepare_sao(&gpu.queue, &shadows, SaoLayer::World, Some(world_inputs));
        stack.prepare_sao(
            &gpu.queue,
            &shadows,
            SaoLayer::Viewmodel,
            Some(make_inputs(&vm, vm_clip)),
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
        // Up-facing plane selects the second cone. Fully occluded visibility = 1/(1+1/sqrt(3)).
        let center = ((48 * WIDTH + 64) * 4) as usize;
        let expected = (255.0 / (1.0 + 1.0 / 3.0_f32.sqrt())).round() as u8;
        assert_eq!(world[center + 1], expected, "{samples}x AO proxy");
        assert_eq!(world[center + 4 * 24 + 1], 255);
        assert_eq!(vm[center + 1], 255);
        assert_eq!(off[center + 1], 255);
        // Width-scaled vertical FOV and the two bilateral passes give 215/253 for
        // the world depth step (45 -> 38) and 246/255 for the shallower
        // viewmodel step (14 -> 12). Allow rounding at tap boundaries.
        for (image, contact, clear, expected_contact, expected_clear) in [
            (&world, 22..31, 87..96, 215, 253),
            (&vm, 87..96, 22..31, 246, 255),
        ] {
            let row_min = |xs: std::ops::Range<u32>| {
                (30..67)
                    .flat_map(|y| {
                        xs.clone()
                            .map(move |x| image[((y * WIDTH + x) * 4) as usize])
                    })
                    .min()
                    .unwrap()
            };
            let contact_min = row_min(contact.start - 6..contact.end + 6);
            let clear_min = row_min(clear);
            assert!(
                contact_min.abs_diff(expected_contact) <= 3
                    && clear_min.abs_diff(expected_clear) <= 3
                    && clear_min > contact_min,
                "{samples}x independent SAO layers: clear={clear_min} contact={contact_min}"
            );
            assert_eq!(image[0], 255, "{samples}x letterbox is unoccluded");
            assert!(
                image
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .zip(off.as_chunks::<4>().0)
                    .all(|(a, b)| a[2..] == b[2..])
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
    // Valve `_20418` / `_13436` = screen AO * g_tAmbientOcclusion occludes the baked/indirect diffuse, direct
    // specular and the cubemap, never direct diffuse (w10d1a2_env_lm_vrf.vfx:1675-1722, actor `_13436` tail).
    assert!(map.contains("if (!is_sky && frame.render_params.z < 0.5)"));
    assert!(map.contains("let lm_ao = screen_sao * ao;"));
    assert!(
        map.contains("var color = (direct_diffuse + indirect_diffuse * lm_ao) * diffuse_albedo")
    );
    assert!(map.contains("+ select(vec3<f32>(0.0), direct_spec, direct_specular) * lm_ao"));
    assert!(map.contains("+ env_spec * lm_ao;"));
    assert!(map.contains("screen_sao = sample_dynamic_ao(in.clip_pos, base_n);"));
    assert!(!map.contains("sample_local_shadow_indirect_occlusion"));
    assert!(
        actor
            .contains("sample_dynamic_ao(in.clip_pos, geom_n) * sample_screen_sao(in.clip_pos.xy)")
    );
    assert!(actor.contains("base_diffuse * diffuse_weight * diffuse_irradiance * indirect_ao"));
    assert!(actor.contains("spec_boost, is_weapon) * indirect_ao;"));
    assert!(actor.contains(
        "var outgoing = indirect + direct + spec_sum * spec_tail + base_diffuse * dyn_pt_light"
    ));
    // The composite pass never re-applies SAO on top of the scene shaders.
    assert!(!composite.contains("sao_tex"));
}

#[test]
fn sao_and_sky_shader_contracts() {
    let sao = include_str!("../shaders/sao.wgsl");
    for needle in [
        "cross(dpdy(center), dpdx(center))",
        "1.0 / pow(radius, 2.4)",
        "3.996364116668701",
        "1.0 - 2000.0 * abs(tap.y - center.y)",
    ] {
        assert!(sao.contains(needle), "sao.wgsl lost `{needle}`");
    }
    let sky = include_str!("../shaders/sky.wgsl");
    assert!(sky.contains("max(sampled * sky.intensity.rgb * sky.params.z, vec3<f32>(0.0))"));
    assert!(sky.contains("return vec4<f32>(apply_horizon_fog(lit, dir), 1.0);"));
}

#[test]
fn sao_uniforms_scale_screen_width_by_vertical_fov_and_rebuild_view_space() {
    use glam::{Vec2, Vec3};

    // scenesystem.dll 0x182596..0x1825c8 feeds `ProjScale = ScreenWidth / tan(fov / 2)` into
    // `g_vRadiusConsts.w = ProjScale * Radius`. Native captures matched `fov` = our vertical FOV,
    // so on 16:9 this is 16/9 of the horizontal-FOV scale (2133 vs 1200 here).
    let viewport = [13, 11, 1600, 900];
    let aspect = 1600.0 / 900.0;
    let fov_y = 73.74_f32.to_radians();
    let projection = perspective_rh(fov_y, aspect, 4.0, 24_000.0);
    let uniforms = super::sao::sao_uniforms(projection, 4.0, 24_000.0, viewport);
    let native_scale = 1600.0 / (fov_y * 0.5).tan();
    assert!(
        (uniforms.depth_proj[2] - native_scale).abs() <= native_scale * 1e-5,
        "ProjScale {} != {native_scale}",
        uniforms.depth_proj[2]
    );

    // CPU copy of `position_at` in sao.wgsl.
    let rebuild = |coord: Vec2, raw: f32| {
        let z = uniforms.depth_proj[0] / (1.0 - uniforms.depth_proj[1] * raw);
        let [x, y, width, height] = uniforms.viewport;
        let ndc = (coord - Vec2::new(x, y)) / Vec2::new(width, height) * Vec2::new(2.0, -2.0)
            + Vec2::new(-1.0, 1.0);
        let [rx, ry, ox, oy] = uniforms.view_ray;
        (ndc * Vec2::new(rx, ry) + Vec2::new(ox, oy)).extend(-1.0) * z
    };
    let project = |view: Vec3| {
        let clip = projection * view.extend(1.0);
        let ndc = clip.truncate() / clip.w;
        let coord = Vec2::new(
            viewport[0] as f32 + (ndc.x * 0.5 + 0.5) * viewport[2] as f32,
            viewport[1] as f32 + (0.5 - ndc.y * 0.5) * viewport[3] as f32,
        );
        (coord, ndc.z)
    };
    for view in [
        Vec3::new(0.0, 0.0, -100.0),
        Vec3::new(-35.0, 18.0, -140.0),
        Vec3::new(60.0, -42.0, -900.0),
    ] {
        let (coord, raw) = project(view);
        let rebuilt = rebuild(coord, raw);
        assert!(
            (rebuilt - view).length() <= view.length() * 1e-3,
            "{view} -> {rebuilt}"
        );
    }

    // `cross(dpdy, dpdx)` on a camera-facing plane must point back at the viewer (+Z here), the
    // same physical orientation as native `cross(dFdx, dFdy)` in its +depth view space.
    let (coord, raw) = project(Vec3::new(5.0, -3.0, -200.0));
    let center = rebuild(coord, raw);
    let dx = rebuild(coord + Vec2::X, raw) - center;
    let dy = rebuild(coord + Vec2::Y, raw) - center;
    let normal = dy.cross(dx).normalize();
    assert!(normal.z > 0.999, "SAO face normal {normal}");
}
