use glam::Vec3;

use super::*;
use crate::{
    decals_gpu::{CollisionTriangle, SurfaceMaterialKind, WorldCollisionBvh},
    fx_gpu::FxRenderParams,
    pipelines::{DEPTH_FORMAT, HDR_FORMAT},
    smoke_gpu::{SmokeCloudInput, SmokeTeam, VolumetricSmokeSystem},
};

fn floor_and_wall_bvh() -> WorldCollisionBvh {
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
    molotov.flames_source = vec![[0.0, 0.0, 0.0], [15.0, 3.0, 5.0]];
    let mut incendiary = GroundFireInput::new(2, FireKind::Incendiary, [-20.0, 4.0, 0.0], 6.7);
    incendiary.flames_source = vec![incendiary.origin_source];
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
        fire.update(&fires, None, None, 2.0);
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
        fire.update(&fires[2..], None, None, 2.0);
        assert!(!fire.has_heat_haze());
        assert!(fire.heat_haze.instances.is_empty());
    }
    gpu.device
        .poll(wgpu::PollType::wait_indefinitely())
        .unwrap();
}

#[test]
fn molotov_vs_incendiary_wall_climbing_smoke_extinguish_and_vulkan_render() {
    let gpu = GpuContext::new(None).expect("headless Vulkan GPU context");
    let bvh = floor_and_wall_bvh();
    let mut fire_sys = GroundFireSystem::new_procedural(&gpu, 1);

    // 1) CT Incendiary at t=0.15s produces ignition burst, cyan outline trails, & blue-tinted point light.
    let ct_fire = GroundFireInput::new(1, FireKind::Incendiary, [0.0, 0.0, 4.0], 0.85);
    fire_sys.update(&[ct_fire], Some(&bvh), None, 0.85);

    let ct_burst = fire_sys
        .particles()
        .iter()
        .find(|p| p.sheet == FireSheetId::CtIgnitionBurst)
        .expect("CT incendiary should emit CtIgnitionBurst sheet");
    assert!(
        ct_burst.color[2] > ct_burst.color[0],
        "CT ignition burst should carry blue-white tint: {:?}",
        ct_burst.color
    );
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
    fire_sys.update(&[ct_fresh], Some(&bvh), None, 0.15);
    assert!(
        fire_sys.dynamic_point_lights().is_empty(),
        "fire should not invent fake flickering dynamic point lights"
    );

    // 2) T Molotov at t=2.0s produces warm core + blackbody-red outline trails + projected inferno field.
    let t_fire = GroundFireInput::new(2, FireKind::Molotov, [0.0, 0.0, 4.0], 2.0);
    fire_sys.update(std::slice::from_ref(&t_fire), Some(&bvh), None, 2.0);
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

    // 3) Active smoke populates `bloom_smoke_slots` for `fireBloomSmoke.ts` optical attenuation.
    let mut smoke_sys = VolumetricSmokeSystem::new_procedural(&gpu);
    smoke_sys.update_clouds(
        &gpu.queue,
        &[SmokeCloudInput::procedural(
            10,
            [0.0, 0.0, 0.0],
            3.0,
            SmokeTeam::Ct,
        )],
    );
    fire_sys.update(&[t_fire], Some(&bvh), Some(&smoke_sys), 2.0);
    assert_eq!(
        fire_sys.bloom_smoke_slots.len(),
        1,
        "active smoke must populate bloom_smoke_slots for fire bloom transmission"
    );

    // 4) Render ground fire (field + additive core + alpha outline) onto headless Vulkan HDR target.
    let ct_render = GroundFireInput::new(3, FireKind::Molotov, [0.0, 0.0, 4.0], 2.0);
    fire_sys.update(&[ct_render], Some(&bvh), None, 2.0);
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
    fire_sys.prepare_with_smoke(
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
        Some(smoke_sys.noise_3d_view()),
        Some(smoke_sys.atlas_view()),
    );

    let mut enc = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("test-fire-enc"),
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
        fire_sys.render(&mut pass);
        fire_sys.render_bloom(&mut pass);
    }
    // Also execute the isolated single-sample bloom pass with smoke occlusion bound.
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
    fire_sys.set_bloom_smoke_slots(&smoke_sys.smoke_slots_for_fire_bloom());
    fire_sys.prepare_with_smoke(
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
        Some(smoke_sys.noise_3d_view()),
        Some(smoke_sys.atlas_view()),
    );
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

#[test]
fn molotov_outline_ramp_is_blackbody_without_blue_or_violet_stops() {
    let src = include_str!("../shaders/fire.wgsl");
    let body = &src[src.find("fn outline_gradient(").expect("outline_gradient")..];
    let body = &body[..body.find("\n}\n").expect("end of outline_gradient")];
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
