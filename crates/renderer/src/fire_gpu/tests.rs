use glam::Vec3;

use super::*;
use crate::{
    decals_gpu::{CollisionTriangle, SurfaceMaterialKind, WorldCollisionBvh},
    fx_gpu::FxRenderParams,
    pipelines::{DEPTH_FORMAT, HDR_FORMAT},
};

pub(super) fn floor_and_wall_bvh() -> WorldCollisionBvh {
    WorldCollisionBvh::from_triangles(vec![
        CollisionTriangle::new(
            Vec3::new(-300.0, 0.0, -300.0),
            Vec3::new(-300.0, 0.0, 300.0),
            Vec3::new(300.0, 0.0, 300.0),
            false,
            SurfaceMaterialKind::Concrete,
        ),
        CollisionTriangle::new(
            Vec3::new(-300.0, 0.0, -300.0),
            Vec3::new(300.0, 0.0, 300.0),
            Vec3::new(300.0, 0.0, -300.0),
            false,
            SurfaceMaterialKind::Concrete,
        ),
        // Adjacent wall at z = -22 so fire climbs it!
        CollisionTriangle::new(
            Vec3::new(-200.0, 0.0, -22.0),
            Vec3::new(200.0, 0.0, -22.0),
            Vec3::new(200.0, 120.0, -22.0),
            false,
            SurfaceMaterialKind::Concrete,
        ),
        CollisionTriangle::new(
            Vec3::new(-200.0, 0.0, -22.0),
            Vec3::new(200.0, 120.0, -22.0),
            Vec3::new(-200.0, 120.0, -22.0),
            false,
            SurfaceMaterialKind::Concrete,
        ),
    ])
}

#[test]
fn heat_haze_draws_active_sites_with_read_only_depth() {
    let gpu = GpuContext::new(None).expect("headless Vulkan GPU context");
    let mut molotov = GroundFireInput::new(1, FireKind::Molotov, [0.0; 3], 2.0);
    molotov.flames_source = vec![
        crate::RenderFireCell {
            position: [0.0; 3],
            birth_sec: 0.0,
        },
        crate::RenderFireCell {
            position: [15.0, 3.0, 5.0],
            birth_sec: 0.25,
        },
    ];
    let mut incendiary = GroundFireInput::new(2, FireKind::Incendiary, [-20.0, 4.0, 0.0], 6.7);
    incendiary.flames_source = vec![crate::RenderFireCell {
        position: incendiary.origin_source,
        birth_sec: 0.0,
    }];
    let expired = GroundFireInput::new(3, FireKind::Molotov, [0.0; 3], 7.0);
    let future = GroundFireInput::new(4, FireKind::Incendiary, [0.0; 3], -1.0);
    let fires = [molotov, incendiary, expired, future];

    let edge = 128;
    let make_view = |format, sample_count, usage| {
        gpu.device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("test-haze-target"),
                size: wgpu::Extent3d {
                    width: edge,
                    height: edge,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage,
                view_formats: &[],
                texture_binding_view_dimension: None,
            })
            .create_view(&wgpu::TextureViewDescriptor::default())
    };
    let opaque = make_view(HDR_FORMAT, 1, wgpu::TextureUsages::TEXTURE_BINDING);
    let eye = Vec3::new(0.0, 75.0, 180.0);
    let view = crate::camera::look_at_rh(eye, Vec3::new(0.0, 30.0, 0.0), Vec3::Y);
    let vp = crate::camera::perspective_rh(60_f32.to_radians(), 1.0, 4.0, 2000.0) * view;
    let params = FxRenderParams {
        view_proj: vp,
        eye_pos: eye,
        camera_right: Vec3::X,
        camera_up: Vec3::Y,
        sun_dir: Vec3::Y,
        sun_color: Vec3::ONE,
        sky_color: Vec3::ONE,
        ground_color: Vec3::ONE,
        clip_plane: [0.0, -1.0, 0.0, 1e9],
        z_near: 4.0,
        z_far: 2000.0,
        viewport_width: edge,
        viewport_height: edge,
        time_sec: 2.0,
        soft_depth_enabled: false,
    };

    for requested_samples in [1, 2, 4] {
        let samples = gpu.resolve_sample_count(requested_samples);
        let mut fire = GroundFireSystem::new_procedural(&gpu, requested_samples);
        let hdr = make_view(HDR_FORMAT, samples, wgpu::TextureUsages::RENDER_ATTACHMENT);
        let depth = make_view(
            DEPTH_FORMAT,
            samples,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        );
        fire.update(&fires, None, 2.0);
        assert!(fire.has_heat_haze());
        fire.prepare(
            &gpu.device,
            &gpu.queue,
            &params,
            vp.inverse(),
            [0.0, 0.0, edge as f32, edge as f32],
            None,
            None,
        );
        fire.prepare_heat_haze(&gpu.device, &gpu.queue, &opaque, &depth);
        let instances = &fire.heat_haze.instances;
        assert_eq!(instances.len(), 3);
        assert_eq!(instances[0].origin, [0.0; 3]);
        assert_eq!(instances[1].origin, [15.0, 5.0, -3.0]);
        assert_eq!(instances[2].origin, [-20.0, 0.0, -4.0]);
        assert_eq!(instances[0].strength, 1.0);
        assert!((0.0..0.25).contains(&instances[2].strength));

        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        drop(encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &depth,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        }));
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &hdr,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &depth,
                    depth_ops: None,
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            fire.render_heat_haze(&mut pass);
        }
        gpu.queue.submit(Some(encoder.finish()));
        fire.update(&fires[2..], None, 2.0);
        assert!(!fire.has_heat_haze());
        assert!(fire.heat_haze.instances.is_empty());
    }
    gpu.device
        .poll(wgpu::PollType::wait_indefinitely())
        .unwrap();
}

#[test]
fn molotov_vs_incendiary_wall_climbing_and_vulkan_render() {
    let gpu = GpuContext::new(None).expect("headless Vulkan GPU context");
    let bvh = floor_and_wall_bvh();
    let mut fire_sys = GroundFireSystem::new_procedural(&gpu, 1);

    // The impact precedes the 250 ms ground-fire ramp. Two groups of
    // four sparks straddle 100 ms, with no repetition on a paused frame.
    let mut impact = GroundFireInput::new(1, FireKind::Incendiary, [0.0, 0.0, 4.0], 0.0);
    for (age, count) in [(0.0, 4), (0.08, 4), (0.10, 8), (0.10, 8)] {
        impact.age_sec = age;
        fire_sys.update(std::slice::from_ref(&impact), Some(&bvh), age);
        let particles = fire_sys.particles();
        assert_eq!(
            particles
                .iter()
                .filter(|p| p.sheet == FireSheetId::CtIgnitionBurst)
                .count(),
            6
        );
        assert_eq!(
            particles
                .iter()
                .filter(|p| p.shader_kind == FireShaderKind::CtIgnitionSparks)
                .count(),
            count
        );
        let sprays: Vec<_> = particles
            .iter()
            .filter(|p| p.shader_kind == FireShaderKind::CtIgnitionSpray)
            .collect();
        assert_eq!(sprays.len(), 10);
        assert!(sprays.iter().all(|p| p.sheet == FireSheetId::IncendiaryGas
            && (0.0..1.0).contains(&p.extra)
            && p.color[0] < p.color[2]));
        assert!(sprays.iter().any(|p| p.color[3] > 0.0));
        let debris: Vec<_> = particles
            .iter()
            .filter(|p| p.shader_kind == FireShaderKind::ImpactDebris)
            .collect();
        assert!((2..=8).contains(&debris.len()));
        assert!(debris.iter().all(|p| p.sheet == FireSheetId::ImpactFlecks
            && (1.0..=2.0).contains(&p.width)
            && p.shader_kind.cover() == 1.0));
    }
    // Sprays start at different animation ages, but share both lookup
    // weights. A seek back into the transition must yield the same mix.
    for (age, warm) in [(0.475, 0.5), (0.6, 1.0), (0.35, 0.0), (0.475, 0.5)] {
        impact.age_sec = age;
        fire_sys.update(std::slice::from_ref(&impact), Some(&bvh), age);
        let mut sprays = fire_sys
            .particles()
            .iter()
            .filter(|p| p.shader_kind == FireShaderKind::CtIgnitionSpray)
            .peekable();
        assert!(sprays.peek().is_some());
        assert!(
            sprays
                .all(|p| (p.color[0] - warm).abs() < 1e-6
                    && (p.color[2] - (1.0 - warm)).abs() < 1e-6)
        );
    }
    impact.age_sec = 1.5;
    fire_sys.update(&[impact], Some(&bvh), 1.5);
    assert!(!fire_sys.particles().iter().any(|p| matches!(
        p.shader_kind,
        FireShaderKind::CtIgnitionSpray
            | FireShaderKind::CtIgnitionBurst
            | FireShaderKind::CtIgnitionSparks
            | FireShaderKind::ImpactDebris
    )));

    let ct_fire = GroundFireInput::new(1, FireKind::Incendiary, [0.0, 0.0, 4.0], 0.85);
    fire_sys.update(&[ct_fire], Some(&bvh), 0.85);

    let has_climb = fire_sys
        .particles()
        .iter()
        .any(|p| matches!(p.orientation, FireOrientation::WallClimb { .. }));
    assert!(
        has_climb,
        "fire near wall at z=-22 should emit climbing wall flames"
    );
    let has_outline_trail = fire_sys
        .particles()
        .iter()
        .any(|p| matches!(p.orientation, FireOrientation::Trail { .. }));
    assert!(
        has_outline_trail,
        "fire should emit outward-tilted rising perimeter outline trails"
    );

    let ct_fresh = GroundFireInput::new(1, FireKind::Incendiary, [0.0, 0.0, 4.0], 0.15);
    fire_sys.update(&[ct_fresh], Some(&bvh), 0.15);
    assert!(
        fire_sys.dynamic_point_lights().is_empty(),
        "fire should not invent fake flickering dynamic point lights"
    );

    // 2) T Molotov at t=2.0s produces warm core + blackbody-red outline trails + projected inferno field.
    let t_fire = GroundFireInput::new(2, FireKind::Molotov, [0.0, 0.0, 4.0], 2.0);
    fire_sys.update(std::slice::from_ref(&t_fire), Some(&bvh), 2.0);
    assert!(
        !fire_sys
            .particles()
            .iter()
            .any(|p| p.sheet == FireSheetId::CtIgnitionBurst)
    );
    assert!(
        fire_sys
            .particles()
            .iter()
            .any(|p| p.shader_kind == FireShaderKind::MolotovOutline),
        "T molotov should emit MolotovOutline trails for CS2 blackbody-red perimeter"
    );
    assert_eq!(
        fire_sys.active_fields.len(),
        1,
        "T molotov should populate projected GroundFireField"
    );

    // 3) Render ground fire (field + additive core + alpha outline) onto headless Vulkan HDR target.
    let ct_render = GroundFireInput::new(3, FireKind::Molotov, [0.0, 0.0, 4.0], 2.0);
    fire_sys.update(&[ct_render], Some(&bvh), 2.0);
    let (w, h) = (128u32, 128u32);
    let hdr_tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("test-fire-hdr"),
        size: wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: HDR_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let depth_tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("test-fire-depth"),
        size: wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: DEPTH_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let hdr_view = hdr_tex.create_view(&wgpu::TextureViewDescriptor::default());
    let depth_view = depth_tex.create_view(&wgpu::TextureViewDescriptor::default());

    let eye = Vec3::new(0.0, 75.0, 180.0);
    let view = crate::camera::look_at_rh(eye, Vec3::new(0.0, 15.0, 0.0), Vec3::Y);
    let proj = crate::camera::perspective_rh(60_f32.to_radians(), 1.0, 2.0, 2000.0);
    let vp = proj * view;
    fire_sys.prepare(
        &gpu.device,
        &gpu.queue,
        &FxRenderParams {
            view_proj: vp,
            eye_pos: eye,
            camera_right: Vec3::X,
            camera_up: Vec3::Y,
            sun_dir: Vec3::new(0.3, 0.8, 0.4).normalize(),
            sun_color: Vec3::splat(1.8),
            sky_color: Vec3::new(0.4, 0.55, 0.8),
            ground_color: Vec3::new(0.2, 0.18, 0.16),
            clip_plane: [0.0, -1.0, 0.0, 1e9],
            z_near: 2.0,
            z_far: 2000.0,
            viewport_width: w,
            viewport_height: h,
            time_sec: 2.0,
            soft_depth_enabled: false,
        },
        vp.inverse(),
        [0.0, 0.0, w as f32, h as f32],
        None,
        None,
    );

    let mut enc = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("test-fire-enc"),
        });
    let half = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("test-fire-half"),
        size: wgpu::Extent3d {
            width: w.div_ceil(2),
            height: h.div_ceil(2),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: HDR_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    {
        let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("test-fire-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &hdr_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        fire_sys.render_field(&mut pass);
        fire_sys.render_bloom(&mut pass);
    }
    fire_sys.encode_sprites(
        &gpu.device,
        &mut enc,
        &half.create_view(&wgpu::TextureViewDescriptor::default()),
        &hdr_view,
        [0, 0, w, h],
    );
    // Also execute the isolated single-sample bloom pass.
    let bloom_tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("test-fire-bloom-isolated"),
        size: wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: HDR_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let bloom_view = bloom_tex.create_view(&wgpu::TextureViewDescriptor::default());
    {
        let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("test-fire-bloom-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &bloom_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        fire_sys.render_bloom_isolated(&mut pass);
    }
    gpu.queue.submit(Some(enc.finish()));
    let _ = gpu.device.poll(wgpu::PollType::wait_indefinitely());
}

fn render_test_bloom(gpu: &GpuContext, fire: &mut GroundFireSystem) -> Vec<[u16; 4]> {
    render_test_cards(gpu, fire, None, true)
}

fn render_test_cards(
    gpu: &GpuContext,
    fire: &mut GroundFireSystem,
    smoke: Option<&wgpu::TextureView>,
    bloom: bool,
) -> Vec<[u16; 4]> {
    use crate::gpu::test_textures::{read_texture, texture};
    let params = FxRenderParams {
        view_proj: glam::Mat4::IDENTITY,
        eye_pos: Vec3::Z,
        camera_right: Vec3::X,
        camera_up: Vec3::Y,
        sun_dir: Vec3::Y,
        sun_color: Vec3::ONE,
        sky_color: Vec3::ONE,
        ground_color: Vec3::ONE,
        clip_plane: [0.0, 0.0, 0.0, 1.0],
        z_near: 0.1,
        z_far: 10.0,
        viewport_width: 32,
        viewport_height: 32,
        time_sec: 0.0,
        soft_depth_enabled: false,
    };
    let device = &gpu.device;
    fire.prepare(
        device,
        &gpu.queue,
        &params,
        glam::Mat4::IDENTITY,
        [0.0, 0.0, 32.0, 32.0],
        None,
        smoke,
    );
    let tex = texture(
        gpu,
        "fire-card-test",
        [32, 32],
        1,
        HDR_FORMAT,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &tex.create_view(&wgpu::TextureViewDescriptor::default()),
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        if bloom {
            fire.render_bloom_isolated(&mut pass);
        }
    }
    if !bloom {
        let half = texture(
            gpu,
            "fire-card-half",
            [16, 16],
            1,
            HDR_FORMAT,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        );
        fire.encode_sprites(
            device,
            &mut encoder,
            &half.create_view(&wgpu::TextureViewDescriptor::default()),
            &tex.create_view(&wgpu::TextureViewDescriptor::default()),
            [0, 0, 32, 32],
        );
    }
    gpu.queue.submit(Some(encoder.finish()));
    read_texture(gpu, &tex)
}

#[test]
fn fire_and_bloom_share_the_raymarched_smoke_interval() {
    use crate::gpu::test_textures::texture;
    use crate::smoke_gpu::f16_to_f32;
    use vibe_cs_source_assets::{Encoding, NativeMip, NativeTexture};

    let gpu = GpuContext::new(None).expect("headless GPU");
    let mut fire = GroundFireSystem::new_procedural(&gpu, 1);
    let white = NativeTexture {
        encoding: Encoding::Rgba8,
        linear: true,
        mips: vec![NativeMip {
            width: 1,
            height: 1,
            data: vec![255; 4],
        }],
    };
    let view = upload_native_texture_2d(&gpu.device, &gpu.queue, &white, false, false).unwrap();
    fire.sheet_bgs[FireSheetId::MainFire as usize] = create_sheet_bind_group(
        &gpu.device,
        &fire.pipelines.sheet_bgl,
        [&view; 3],
        "fire-card-white",
    );
    fire.particles.push(FireParticle {
        pos_world: Vec3::new(0., 0., 0.5),
        width: 1.,
        height: 1.,
        roll_rad: 0.,
        color: [1.; 4],
        sheet: FireSheetId::MainFire,
        shader_kind: FireShaderKind::MolotovWarm,
        frame: fire.seq_pool.incendiary_outline[0].single(0.),
        orientation: FireOrientation::Billboard,
        extra: 0.,
        angular_radius: 0.,
    });

    // Identity projection places the card at view depth 1 in all four
    // quadrants: in front of smoke, behind, halfway through, through a hole.
    let rays = [
        [3_f32, 2., 1.2, 1.],
        [3., 0.8, 0.4, 1.],
        [3., 1.5, 0.5, 0.75],
        [3., 0.8, 0.4, 0.],
    ];
    let pixels: Vec<_> = (0..256)
        .map(|i| rays[(i / 128) * 2 + (i % 16) / 8])
        .collect();
    let smoke = texture(
        &gpu,
        "fire-smoke-intervals",
        [16, 16],
        1,
        wgpu::TextureFormat::Rgba32Float,
        wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
    );
    gpu.queue.write_texture(
        smoke.as_image_copy(),
        bytemuck::cast_slice(&pixels),
        wgpu::TexelCopyBufferLayout {
            bytes_per_row: Some(256),
            ..Default::default()
        },
        smoke.size(),
    );
    let moments = smoke.create_view(&wgpu::TextureViewDescriptor::default());
    for bloom in [false, true] {
        let render = |fire: &mut GroundFireSystem, smoke| {
            let image = render_test_cards(&gpu, fire, smoke, bloom);
            [(8, 8), (24, 8), (8, 24), (24, 24)].map(|(x, y)| f16_to_f32(image[y * 32 + x][0]))
        };
        let lit = render(&mut fire, Some(&moments));
        let dry = render(&mut fire, None);
        assert!(dry[0] > 0.);
        assert_eq!(dry, [dry[0]; 4]);
        assert_eq!(lit, [dry[0], 0., dry[0] * 0.5, dry[0]], "bloom {bloom}");
    }
}

#[test]
fn incendiary_fallback_bloom_is_masked_at_the_card_edges() {
    let gpu = GpuContext::new(None).expect("headless GPU");
    let mut fire = GroundFireSystem::new_procedural(&gpu, 1);
    let kinds = [
        FireShaderKind::IncendiaryCenter,
        FireShaderKind::IncendiaryOutline,
        FireShaderKind::IncendiaryFlame,
        FireShaderKind::CtIgnitionBurst,
    ];
    // Four 16x16 cards in one 32x32 RGBA16F readback (256 bytes per row).
    for (i, kind) in kinds.into_iter().enumerate() {
        fire.particles.push(FireParticle {
            pos_world: Vec3::new((i % 2) as f32 - 0.5, 0.5 - (i / 2) as f32, 0.5),
            width: 0.5,
            height: 0.5,
            roll_rad: 0.0,
            color: [1.0; 4],
            sheet: if kind == FireShaderKind::CtIgnitionBurst {
                FireSheetId::CtIgnitionBurst
            } else {
                FireSheetId::IncendiaryOutline
            },
            shader_kind: kind,
            frame: fire.seq_pool.incendiary_outline[0].single(0.),
            orientation: FireOrientation::Billboard,
            extra: 0.0,
            angular_radius: 0.0,
        });
    }
    let pixels = render_test_bloom(&gpu, &mut fire);
    let lit = |x: usize, y: usize| pixels[y * 32 + x][..3].iter().any(|&v| v != 0);
    for (i, kind) in kinds.into_iter().enumerate() {
        let (x, y) = ((i % 2) * 16, (i / 2) * 16);
        assert!(lit(x + 8, y + 8), "{kind:?} center");
        for dx in [0, 15] {
            for dy in [0, 15] {
                assert!(!lit(x + dx, y + dy), "{kind:?} corner ({dx},{dy})");
            }
        }
    }
}

fn two_frame_sequence(tiles: [[f32; 4]; 2]) -> vibe_cs_source_assets::NativeSpriteSequence {
    use vibe_cs_source_assets::{NativeSpriteFrame, NativeSpriteSequence};
    NativeSpriteSequence {
        id: 0,
        clamp: true,
        total_time: 2.,
        frames: tiles
            .into_iter()
            .map(|rect| NativeSpriteFrame {
                duration: 1.,
                cropped: rect,
                uncropped: rect,
            })
            .collect(),
    }
}

#[test]
fn ground_sparks_linearly_blend_frames_at_the_projected_mip() {
    use crate::smoke_gpu::f16_to_f32;
    use vibe_cs_source_assets::{Encoding, NativeMip, NativeTexture};

    let gpu = GpuContext::new(None).expect("headless GPU");
    let mut fire = GroundFireSystem::new_procedural(&gpu, 1);
    let sheet = FireSheetId::IncendiarySparks;
    let frames = two_frame_sequence([[0., 0., 0.5, 1.], [0.5, 0., 1., 1.]]);
    // The base level alternates black and white cards. Both lower-resolution
    // cards are white so we can distinguish the authored mip from supersampling.
    let tex = NativeTexture {
        encoding: Encoding::R8,
        linear: true,
        mips: vec![
            NativeMip {
                width: 64,
                height: 32,
                data: (0..64 * 32)
                    .map(|i| if i % 64 < 32 { 0 } else { 255 })
                    .collect(),
            },
            NativeMip {
                width: 32,
                height: 16,
                data: vec![255; 32 * 16],
            },
        ],
    };
    let view =
        upload_native_texture_2d(&gpu.device, &gpu.queue, &tex, false, gpu.has_bc_compression)
            .unwrap();
    fire.sheet_bgs[sheet as usize] = create_sheet_bind_group(
        &gpu.device,
        &fire.pipelines.sheet_bgl,
        [&view; 3],
        "fire-test-spark",
    );
    fire.particles.push(FireParticle {
        pos_world: Vec3::new(0., -1., 0.5),
        width: 1.,
        height: 1.,
        roll_rad: 0.,
        color: [1.; 4],
        sheet,
        shader_kind: FireShaderKind::IncendiarySparks,
        frame: animation::FireSequence::new(frames, None).sample(0.25),
        orientation: FireOrientation::Billboard,
        extra: 0.,
        angular_radius: 0.,
    });
    let center =
        |fire: &mut GroundFireSystem| render_test_bloom(&gpu, fire)[16 * 32 + 16].map(f16_to_f32);
    // RALPHA uses the linearly mixed value for both radiance and opacity.
    assert_eq!(center(&mut fire), [3., 3., 3., 0.]);
    fire.particles[0].width = 0.5;
    fire.particles[0].pos_world.y = -0.5;
    assert_eq!(center(&mut fire), [12., 12., 12., 0.]);
}

#[test]
fn motion_samples_both_frames_in_independent_atlases() {
    use crate::smoke_gpu::f16_to_f32;
    use vibe_cs_source_assets::{
        Encoding, NativeMip, NativeSpriteMotion, NativeSpriteSheet, NativeTexture,
    };

    let gpu = GpuContext::new(None).expect("headless GPU");
    let mut fire = GroundFireSystem::new_procedural(&gpu, 1);
    let sheet = |tiles: [[f32; 4]; 2], pixel: fn(usize, usize) -> [u8; 4]| NativeSpriteSheet {
        texture: NativeTexture {
            linear: true,
            encoding: Encoding::Rgba8,
            mips: vec![NativeMip {
                width: 32,
                height: 32,
                data: (0..1024).flat_map(|i| pixel(i % 32, i / 32)).collect(),
            }],
        },
        sequences: vec![two_frame_sequence(tiles)],
    };
    // Color tiles are side by side. Their centers are black. Only the correct
    // signed warp reaches the red and blue patches at (12,24) and (28,8).
    let base = sheet([[0., 0., 0.5, 1.], [0.5, 0., 1., 1.]], |x, y| {
        match (x, y) {
            (10..=14, 22..=26) => [255, 0, 0, 255],
            (26..=30, 6..=10) => [0, 0, 255, 255],
            _ => [0, 0, 0, 255],
        }
    });
    // Motion tiles are stacked. G changes sign between frames, A stays positive.
    let motion = NativeSpriteMotion {
        sheet: sheet([[0., 0., 1., 0.5], [0., 0.5, 1., 1.]], |_, y| {
            [0, if y < 16 { 255 } else { 0 }, 0, 255]
        }),
        uv_scale: [-0.25, -0.5],
    };
    let upload = |s: &NativeSpriteSheet| {
        upload_native_texture_2d(
            &gpu.device,
            &gpu.queue,
            &s.texture,
            false,
            gpu.has_bc_compression,
        )
        .unwrap()
    };
    let base_view = upload(&base);
    let motion_view = upload(&motion.sheet);
    fire.sheet_bgs[FireSheetId::MainFire as usize] = create_sheet_bind_group(
        &gpu.device,
        &fire.pipelines.sheet_bgl,
        [&base_view, &motion_view, &base_view],
        "fire-test-motion",
    );
    let seq = animation::FireSequence::new(base.sequences[0].clone(), Some(&motion));
    fire.particles.push(FireParticle {
        pos_world: Vec3::new(0., 0., 0.5),
        width: 1.,
        height: 1.,
        roll_rad: 0.,
        color: [1.; 4],
        sheet: FireSheetId::MainFire,
        shader_kind: FireShaderKind::MolotovWarm,
        frame: seq.sample(0.25),
        orientation: FireOrientation::Billboard,
        extra: 0.,
        angular_radius: 0.,
    });
    let center =
        |fire: &mut GroundFireSystem| render_test_bloom(&gpu, fire)[16 * 32 + 16].map(f16_to_f32);
    // The bloom pass multiplies the 50/50 blend by four.
    assert_eq!(center(&mut fire), [2., 0., 2., 0.]);
    fire.particles[0].frame = seq.single(0.25);
    assert_eq!(center(&mut fire), [0.; 4]);
}

#[test]
fn molotov_outline_ramp_is_blackbody_without_blue_or_violet_stops() {
    let src = include_str!("../shaders/fire.wgsl");
    let body = &src[src.find("fn outline_gradient(").expect("outline_gradient")..];
    let body = &body[..body.find("\n}").expect("end of outline_gradient")];
    let molotov = &body[body
        .find("return srgb_to_linear(color / 255.0);")
        .expect("incendiary branch")..];
    let mut stops = 0;
    for chunk in molotov.split("vec3<f32>(").skip(1) {
        let args: Vec<f32> = chunk
            .split(')')
            .next()
            .unwrap_or("")
            .split(',')
            .filter_map(|v| v.trim().parse().ok())
            .collect();
        if args.len() == 3 {
            stops += 1;
            assert!(
                args[2] <= args[1] && args[1] <= args[0],
                "non-blackbody Molotov outline stop {args:?}"
            );
        }
    }
    assert!(
        stops >= 7,
        "expected the full Molotov ramp, found {stops} stops"
    );
    assert!(!src.contains("21.0, 21.0, 199.0") && !src.contains("108.0, 10.0, 128.0"));
}
