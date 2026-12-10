use crate::{actor_cosmetics_gpu::ActorPbrPipelines, gpu::GpuContext};

use super::*;

#[test]
fn compiles_pov_overlay_and_viewmodel_self_shadow_on_vulkan() {
    let gpu = GpuContext::new(None).expect("headless GPU context");
    let shadow_bgl = crate::shadows_gpu::create_shadow_sample_bgl(&gpu.device);
    let actor_pipes = ActorPbrPipelines::new(&gpu, &shadow_bgl);
    let vm = ViewmodelRenderer::new(&gpu, &actor_pipes);
    assert_eq!(
        vm.shadow_map_dimensions(),
        (VIEWMODEL_SHADOW_EDGE, VIEWMODEL_SHADOW_EDGE)
    );

    let mut overlay = PovOverlayRenderer::new(&gpu, wgpu::TextureFormat::Rgba8Unorm);

    // Execute a real render pass for rifle sight + flash overlay to validate Vulkan bindings.
    let target_tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("pov-test-target"),
        size: wgpu::Extent3d {
            width: 64,
            height: 64,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let target_view = target_tex.create_view(&wgpu::TextureViewDescriptor::default());
    let mut encoder = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("pov-overlay-test-encoder"),
        });
    overlay.render(
        &mut encoder,
        &gpu.device,
        &gpu.queue,
        &target_tex,
        &target_view,
        64,
        64,
        wgpu::TextureFormat::Rgba8Unorm,
        &PovOverlayState {
            weapon_item: Some(ITEM_AUG),
            zoom_level: 1,
            scope_inaccuracy: 0.2,
            movement: 0.4,
            flash_remaining: 1.5,
            flash_max_alpha: 255.0,
            flash_duration: Some(3.0),
            flash_mode: PovFlashMode::InEye,
            flash_capture_onset_tick: Some(500.0),
            // Every screen state at once so the screen-FX copy/bind/draw path is validated too.
            screen: super::PovScreenState {
                health: 10,
                damage: Some(super::PovDamageHit { view_yaw_rad: 1.2, age_sec: 0.3 }),
                underwater: true,
                smoke_density: 0.6,
                time_sec: 2.5,
            },
            ..PovOverlayState::default()
        },
    );
    gpu.queue.submit(Some(encoder.finish()));
}

#[test]
fn viewmodel_left_hand_bob_sway_scope_fov_and_flash_math_match_cs2() {
    // 1. Left-hand mirror flips determinant to -1, right-hand keeps +1.
    let mut motion = ViewmodelMotionState::default();
    let mut input = ViewmodelMotionInput {
        player_id: "p1",
        tick: 100.0,
        tick_rate: 64.0,
        wall_dt_sec: 0.0,
        yaw_deg: 0.0,
        pitch_deg: 0.0,
        horizontal_speed: 250.0,
        vertical_speed: 0.0,
        on_ground: true,
        duck: 0.0,
    };
    let _ = motion.step(&input);
    input.tick = 110.0;
    input.yaw_deg = 20.0;
    let bob = motion.step(&input);
    assert!(bob.x.abs() > 0.05, "{bob:?}");
    assert!(bob.yaw_deg < 0.0, "{bob:?}");
    let rh = build_viewmodel_root_matrix(false, [2.0, -1.0, 0.5], CLASSIC_VIEWMODEL_PROFILE, bob);
    let lh = build_viewmodel_root_matrix(true, [2.0, -1.0, 0.5], CLASSIC_VIEWMODEL_PROFILE, bob);
    assert!(rh.determinant() > 0.99);
    assert!(lh.determinant() < -0.99);

    // 2. Scope FOV & zoom transitions match CS2 VData (AWP 40 / 10, SSG08 40 / 15, AUG 45).
    assert_eq!(pov_zoom_fov(ITEM_AWP, 0, None), 90.0);
    assert_eq!(pov_zoom_fov(ITEM_AWP, 1, None), 40.0);
    assert_eq!(pov_zoom_fov(ITEM_AWP, 2, None), 10.0);
    assert_eq!(pov_zoom_fov(ITEM_SSG08, 2, None), 15.0);
    assert_eq!(pov_zoom_fov(ITEM_AUG, 1, None), 45.0);
    assert!(should_hide_viewmodel_for_zoom(Some(ITEM_AWP), 1));
    assert!(!should_hide_viewmodel_for_zoom(Some(ITEM_AUG), 1));

    let mid_zoom = pov_zoom_fov(
        ITEM_AWP,
        1,
        Some(PovZoomTransition {
            item_def: ITEM_AWP,
            from_level: 0,
            to_level: 1,
            elapsed_sec: 0.025,
        }),
    );
    assert!((mid_zoom - 65.0).abs() < 0.1, "mid_zoom={mid_zoom}");

    // 3. Flashbang observer vs in-eye alpha curves.
    let in_eye = pov_flash_alphas(&PovOverlayState {
        flash_remaining: 2.8,
        flash_max_alpha: 255.0,
        flash_duration: Some(3.0),
        flash_mode: PovFlashMode::InEye,
        ..PovOverlayState::default()
    });
    let observer = pov_flash_alphas(&PovOverlayState {
        flash_remaining: 2.8,
        flash_max_alpha: 255.0,
        flash_duration: Some(3.0),
        flash_mode: PovFlashMode::Observer,
        ..PovOverlayState::default()
    });
    assert!(in_eye.0 > 0.95, "in_eye full blind={in_eye:?}");
    assert!(observer.0 > 0.05 && observer.0 < 0.15, "observer={observer:?}");
}

/// Mirrors `evaluate_dynamic_point_lights_pbr` diffuse gating (N·L, radius, falloff).
fn muzzle_diffuse(light_pos: glam::Vec3, radius: f32, p: glam::Vec3, n: glam::Vec3) -> f32 {
    let to_light = light_pos - p;
    let d2 = to_light.length_squared();
    if d2 >= radius * radius {
        return 0.0;
    }
    let ndotl = n.normalize().dot(to_light) / d2.max(0.01).sqrt();
    let radial = (1.0 - d2 / (radius * radius)).max(0.0);
    ndotl.max(0.0) * radial * radial / (1.0 + d2 * 0.002)
}

#[test]
fn pov_muzzle_light_reaches_camera_visible_receiver_and_glove_faces() {
    use glam::Vec3;
    // Eye-space layout (Y-up): forward +X, right +Z; rifle muzzle ~28u ahead, 6u right, 6u down.
    let eye = Vec3::new(0.0, 64.0, 0.0);
    let (fwd, right, up) = (Vec3::X, Vec3::Z, Vec3::Y);
    let muzzle = eye + fwd * 28.0 + right * 6.0 - up * 6.0;
    let light = pov_muzzle_flash_light(muzzle, eye, 0.005, false, false).expect("fresh shot light");

    // Camera-visible faces: receiver top, left flank, support-glove back.
    let faces = [
        (
            "receiver_top",
            eye + fwd * 14.0 + right * 6.0 - up * 4.6,
            up,
        ),
        (
            "receiver_flank",
            eye + fwd * 14.0 + right * 4.8 - up * 6.0,
            -right,
        ),
        (
            "glove_back",
            eye + fwd * 20.0 + right * 5.0 - up * 7.5,
            up - right * 0.5,
        ),
    ];
    for (name, p, n) in faces {
        assert!(n.dot(eye - p) > 0.0, "{name} must face the camera");
        let lit = muzzle_diffuse(light.position, light.radius, p, n);
        assert!(
            lit > 0.15,
            "{name} must catch the POV muzzle flash, got {lit}"
        );
    }

    // The previous on-axis placement (0.6u toward eye, 0.8u up) left the receiver unlit.
    let old = muzzle + (eye - muzzle).normalize() * 0.6 + up * 0.8;
    assert!(muzzle_diffuse(old, light.radius, faces[0].1, faces[0].2) <= 0.0);
    assert!(muzzle_diffuse(old, light.radius, faces[1].1, faces[1].2) <= 0.0);

    // Light stays between muzzle and eye (still muzzle-anchored, never behind the camera).
    assert!(light.position.distance(eye) < muzzle.distance(eye));
    assert!((light.position - eye).dot(fwd) > 10.0);
}

#[test]
fn viewmodel_ibl_shares_the_vrf_world_actor_path() {
    // Viewmodel weapons, gloves and knives take the same env-map normalisation and specular occlusion
    // as third-person actors (VRF lighting.slang:761-805, envmap.slang:83-99): no viewmodel-only gain.
    let src = include_str!("../shaders/actor_pbr.wgsl");
    assert!(!src.contains("is_viewmodel && ibl_params.ibl_flags.x > 0.5 && box_count > 0u"));
    assert_eq!(
        src.matches("env_map_normalization(roughness, captured, probe.rgb)")
            .count(),
        1
    );
    assert_eq!(
        src.matches("let spec_occlusion = compute_specular_ao(")
            .count(),
        1
    );
    assert!(!src.contains("indirect_fresnel * reflected"));
}
