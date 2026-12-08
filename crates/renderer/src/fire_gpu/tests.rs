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
    let ct_light = fire_sys.dynamic_point_lights()[0];
    assert!(
        ct_light.color[2] > 0.5,
        "fresh CT fire light should carry blue-white component"
    );

    // 2) T Molotov at t=2.0s produces warm core + blue-purple outline trails + projected inferno field.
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
        "T molotov should emit MolotovOutline trails for CS2 blue-purple perimeter"
    );
    assert_eq!(
        fire_sys.active_fields.len(),
        1,
        "T molotov should populate projected GroundFireField"
    );
    let t_light = fire_sys.dynamic_point_lights()[0];
    assert!(
        t_light.color[0] > t_light.color[2] * 3.0,
        "T molotov light should be warm orange: {:?}",
        t_light.color
    );
    let unsmoked_count = fire_sys.particles().len();

    // 3) Smoke cloud directly over the fire attenuates/extinguishes flames!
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
    assert!(
        fire_sys.particles().len() < unsmoked_count / 2,
        "active smoke should extinguish/attenuate ground fire: before={unsmoked_count} after={}",
        fire_sys.particles().len()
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
    let opaque_tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("test-fire-opaque-copy"),
        size: hdr_tex.size(),
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: HDR_FORMAT,
        usage: wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let opaque_view = opaque_tex.create_view(&wgpu::TextureViewDescriptor::default());
    assert!(fire_sys.has_heat_haze(), "burning inferno must drive the heat-haze column");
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
        Some(&opaque_view),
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
        None,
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
