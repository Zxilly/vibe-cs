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
        let world = depth_fixture(&gpu, &mut encoder, samples, world_clip, [45.0, 38.0], 22);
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
        for (image, contact, clear) in [(&world, 22..31, 87..96), (&vm, 87..96, 22..31)] {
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
            assert!(contact_min < 249, "{samples}x SAO contact");
            // XeGTAO's `mix(projected_len, 1.0, 0.05)` keeps off-axis flat planes near the FOV edge
            // at ~0.982 (248/255 under viewmodel strength=0.85, exp ~1.545), with zero cross-layer bleed.
            assert!(
                clear_min >= 247 && clear_min > contact_min + 20,
                "{samples}x independent SAO layers: clear={clear_min} contact={contact_min}"
            );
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
    // Valve `_20418` / `_13436` = screen AO * g_tAmbientOcclusion occludes the baked/indirect diffuse, direct
    // specular and the cubemap, never direct diffuse (w10d1a2_env_lm_vrf.vfx:1675-1722, actor `_13436` tail).
    assert!(map.contains("if (!is_sky && frame.render_params.z < 0.5)"));
    assert!(map.contains("let lm_ao = screen_sao * ao;"));
    assert!(map.contains("var color = (direct_diffuse + indirect_diffuse * lm_ao) * diffuse_albedo"));
    assert!(map.contains("+ select(vec3<f32>(0.0), direct_spec, direct_specular) * lm_ao"));
    assert!(map.contains("+ env_spec * lm_ao;"));
    assert!(actor.contains("let indirect_ao = ao * sample_screen_sao(in.clip_pos.xy);"));
    assert!(actor.contains("base_diffuse * diffuse_weight * diffuse_irradiance * indirect_ao"));
    assert!(actor.contains("spec_boost, is_weapon) * indirect_ao;"));
    assert!(actor.contains("var outgoing = indirect + direct + spec_sum * spec_tail + base_diffuse * dyn_pt_light"));
    // The composite pass never re-applies SAO on top of the scene shaders.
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
        assert!(
            key(z, world_inv) < 0.999,
            "world key at {z} collides with sky"
        );
    }
    assert!(weight(key(1000.0, world_inv), key(1001.0, world_inv), world_scale) > 0.5);
    assert!(weight(key(1000.0, world_inv), key(1003.0, world_inv), world_scale) < 1e-6);
    let (vm_scale, vm_inv) = sao_depth_key_params(SaoLayer::Viewmodel);
    // Hand at 10u over gun at 11u must not bleed; same-surface 0.1u steps must blend.
    assert!(weight(key(10.0, vm_inv), key(11.0, vm_inv), vm_scale) < 1e-6);
    assert!(weight(key(10.0, vm_inv), key(10.1, vm_inv), vm_scale) > 0.8);
    assert!(key(40.0, vm_inv) < 0.999);
}

/// CPU mirror of one `sao.wgsl` GTAO slice (VRF `xegtao.comp.slang:297-356`). `deltas[0]` are view-space
/// sample deltas found along `+dir`, `deltas[1]` along `-dir`; `view` points from the surface to the eye.
fn gtao_slice(
    normal: glam::Vec3,
    view: glam::Vec3,
    dir: glam::Vec3,
    deltas: [&[glam::Vec3]; 2],
) -> f32 {
    let (radius, _, _) = super::sao::sao_gtao_params(SaoLayer::World);
    let range = 0.615 * radius;
    let (fall_mul, fall_add) = (-1.0 / range, radius * (1.0 - 0.615) / range + 1.0);
    let ortho = dir - view * dir.dot(view);
    let axis = ortho.cross(view).normalize();
    let proj = normal - axis * normal.dot(axis);
    let proj_len = proj.length();
    let cos_norm = (proj.dot(view) / proj_len.max(1e-6)).clamp(0.0, 1.0);
    let n = ortho.dot(proj).signum() * cos_norm.acos();
    let half_pi = std::f32::consts::FRAC_PI_2;
    let low = [(n + half_pi).cos(), (n - half_pi).cos()];
    let mut horizon = low;
    for ((horizon, side_deltas), low) in horizon.iter_mut().zip(deltas).zip(low) {
        for d in side_deltas {
            let dist = glam::Vec3::new(d.x, d.y, d.z * 1.5).length();
            let weight = (dist * fall_mul + fall_add).clamp(0.0, 1.0);
            let cos = d.normalize().dot(view);
            *horizon = horizon.max(low + (cos - low) * weight);
        }
    }
    let h0 = -horizon[1].clamp(-1.0, 1.0).acos();
    let h1 = horizon[0].clamp(-1.0, 1.0).acos();
    let arc = |h: f32| (cos_norm + 2.0 * h * n.sin() - (2.0 * h - n).cos()) * 0.25;
    (proj_len + (1.0 - proj_len) * 0.05) * (arc(h0) + arc(h1))
}

/// Four noise-rotated slices, averaged, floored at 0.03 and saturated like `fs_estimate`.
fn gtao_visibility(
    normal: glam::Vec3,
    phase: f32,
    deltas: impl Fn(glam::Vec3) -> [Vec<glam::Vec3>; 2],
) -> f32 {
    let sum: f32 = (0..4)
        .map(|slice| {
            let phi = (slice as f32 + phase) * std::f32::consts::PI / 4.0;
            let dir = glam::Vec3::new(phi.cos(), phi.sin(), 0.0);
            let d = deltas(dir);
            gtao_slice(normal, glam::Vec3::Z, dir, [&d[0], &d[1]])
        })
        .sum();
    (sum / 4.0).clamp(0.03, 1.0)
}

#[test]
fn gtao_keeps_flat_planes_unoccluded_at_every_tilt_and_slice_phase() {
    for tilt_deg in [0.0_f32, 30.0, 60.0, 75.0] {
        let t = tilt_deg.to_radians();
        let normal = glam::Vec3::new(t.sin(), 0.0, t.cos());
        // Samples on the plane itself, seen from the origin pulled 0.08% toward the eye at 500u.
        let on_plane = |dir: glam::Vec3| {
            let hit = |s: f32| {
                let lateral = dir * s;
                let along_view = -normal.dot(lateral) / normal.z;
                lateral + glam::Vec3::Z * (along_view - 0.4)
            };
            [vec![hit(4.0), hit(14.0)], vec![hit(-4.0), hit(-14.0)]]
        };
        for phase in (0..8).map(|i| i as f32 / 8.0) {
            let vis = gtao_visibility(normal, phase, on_plane);
            assert!(
                vis > 0.99,
                "tilt {tilt_deg} phase {phase}: flat plane darkened to {vis}"
            );
        }
    }
}

#[test]
fn gtao_darkens_wall_floor_corner_but_rejects_far_foreground_silhouettes() {
    let floor = glam::Vec3::Z;
    let wall = |dir: glam::Vec3| {
        [
            vec![],
            vec![
                -dir * 0.5 + glam::Vec3::Z * 6.0,
                -dir + glam::Vec3::Z * 12.0,
            ],
        ]
    };
    let corner = gtao_visibility(floor, 0.3, wall);
    assert!(
        (0.45..0.55).contains(&corner),
        "90-degree corner visibility {corner}"
    );
    let near = |dir: glam::Vec3| [vec![dir * 2.0 + glam::Vec3::Z * 8.0], vec![]];
    assert!(
        gtao_visibility(floor, 0.3, near) < 0.7,
        "contact occluder must darken"
    );
    let silhouette = |dir: glam::Vec3| [vec![dir * 2.0 + glam::Vec3::Z * 200.0], vec![]];
    let halo = gtao_visibility(floor, 0.3, silhouette);
    assert!(
        halo > 0.99,
        "foreground silhouette 200u in front left a halo: {halo}"
    );
}

#[test]
fn sao_wgsl_and_sky_wgsl_keep_vrf_contracts() {
    let sao = include_str!("../shaders/sao.wgsl");
    for needle in [
        "cross(dpdy(center), dpdx(center))",
        "const GTAO_SLICE_COUNT: i32 = 4;",
        "const GTAO_STEPS_PER_SLICE: i32 = 2;",
        "let direction_vec = vec3<f32>(dir2.x, -dir2.y, 0.0);",
        "let dist0 = length(vec3<f32>(delta0.xy, delta0.z * thin_factor));",
        "let h0 = -acos(clamp(horizon_cos1, -1.0, 1.0));",
        "let h1 = acos(clamp(horizon_cos0, -1.0, 1.0));",
        "projected_len = mix(projected_len, 1.0, 0.05);",
        "let center_key = select(1.0, depth_key(z), raw < 1.0);",
    ] {
        assert!(sao.contains(needle), "sao.wgsl lost `{needle}`");
    }
    // VRF core/sky.frag.slang:70-76 (texel * exposure * tint, ClampToPositive) then :78-93 sky fog.
    let sky = include_str!("../shaders/sky.wgsl");
    assert!(sky.contains("max(sampled * sky.intensity.rgb * sky.params.z, vec3<f32>(0.0))"));
    assert!(sky.contains("return vec4<f32>(apply_horizon_fog(lit, dir), 1.0);"));
    let (world_r, world_thin, _) = super::sao::sao_gtao_params(SaoLayer::World);
    let (vm_r, vm_thin, _) = super::sao::sao_gtao_params(SaoLayer::Viewmodel);
    assert!((world_thin - 0.5).abs() < 1e-6 && (vm_thin - 0.5).abs() < 1e-6);
    assert!(world_r >= 24.0 && vm_r > 3.0 * 1.5);
}
