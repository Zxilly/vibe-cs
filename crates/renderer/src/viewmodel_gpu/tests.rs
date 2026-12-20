use crate::{actor_cosmetics_gpu::ActorPbrPipelines, gpu::GpuContext};

use super::*;

#[test]
fn compiles_viewmodel_and_renders_pov_overlay_on_vulkan() {
    let gpu = GpuContext::new(None).expect("headless GPU context");
    let shadow_bgl = crate::shadows_gpu::create_shadow_sample_bgl(&gpu.device);
    let actor_pipes = ActorPbrPipelines::new(&gpu, &shadow_bgl);
    let _viewmodel = ViewmodelRenderer::new(&gpu, &actor_pipes);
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
                underwater: true,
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
        frame_sec: 0.0,
        yaw_deg: 0.0,
        pitch_deg: 0.0,
        packet_turn_deg: None,
        horizontal_velocity: [250.0, 0.0],
        left_handed: false,
        stride_phase: None,
        vertical_speed: 0.0,
        on_ground: true,
    };
    let _ = motion.step(&input);
    input.tick = 110.0;
    input.yaw_deg = 20.0;
    let bob = motion.step(&input);
    assert!(bob.offset.x.abs() > 0.05, "{bob:?}");
    assert!(bob.rotation.y > 0.0, "{bob:?}");
    let rh = build_viewmodel_root_matrix(
        false,
        weapon_kick([2., -1.], 0.5),
        CLASSIC_VIEWMODEL_PROFILE,
        bob,
    );
    let lh = build_viewmodel_root_matrix(
        true,
        weapon_kick([2., -1.], 0.5),
        CLASSIC_VIEWMODEL_PROFILE,
        bob,
    );
    assert!(rh.determinant() > 0.99);
    assert!(lh.determinant() < -0.99);
    // Reflect the entire tangent frame, including the normal map's green axis.
    // Flipping the triangle winding alone leaves that axis inside out.
    for (root, handedness) in [(rh, 1.), (lh, -1.)] {
        let normal = root.transform_vector3(glam::Vec3::Z);
        let tangent = root.transform_vector3(glam::Vec3::X);
        let bitangent = root.transform_vector3(glam::Vec3::Y);
        assert!((normal.cross(tangent) * handedness).abs_diff_eq(bitangent, 1e-5));
    }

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
    assert!((observer.0 - 0.6 * (2.8_f32 / 3.0).powi(2)).abs() < 1e-5);
    assert!((observer.1 - 0.56).abs() < 1e-5);
}

#[test]
fn observer_flash_tracks_packet_rise_and_separate_afterimage_tail() {
    let sample = |ticks: u32, duration: f32| {
        pov_flash_alphas(&PovOverlayState {
            flash_remaining: duration - ticks as f32 / 64.,
            flash_max_alpha: 255.0,
            flash_duration: Some(duration),
            flash_mode: PovFlashMode::Observer,
            ..Default::default()
        })
    };
    for tick in 0..8 {
        let (white, shot) = sample(tick, 0.866_33);
        assert!((white - 0.1 * tick.min(6) as f32).abs() < 1e-5);
        assert_eq!(white, shot);
    }
    for (duration, expected_white, expected_image) in [(0.866_33, 9., 131.), (0.959_406, 12., 133.)]
    {
        let (white, shot) = sample(8, duration);
        assert!((white * 255. - expected_white).abs() < 0.6);
        assert!((shot * 255. - expected_image).abs() < 0.6);
    }
}

#[test]
fn observer_flash_holds_the_peak_through_the_first_packet_past_buildup() {
    // Mirage observer captures at three frame rates. A repeated packet
    // at 120 Hz holds its phase, while a 30 Hz frame can skip tick seven.
    for (duration, fps, peak, tail) in [
        (0.864_060_7, 30, 8.968_75, 11.093_75),
        (0.864_060_7, 60, 7.093_75, 8.156_25),
        (0.864_060_7, 120, 7.890_625, 8.421_875),
        (2.134_139, 30, 8.062_5, 10.187_5),
        (2.134_139, 30, 7.187_5, 9.312_5),
    ] {
        let sample = |age: f64| {
            pov_flash_alphas(&PovOverlayState {
                flash_remaining: duration - age.floor() as f32 / 64.,
                flash_max_alpha: 255.,
                flash_duration: Some(duration),
                flash_packet_step_sec: Some(PovOverlayState::flash_packet_step(age, 64., fps)),
                ..Default::default()
            })
        };
        assert_eq!(sample(peak), (0.6, 0.6), "{fps} fps at tick {peak}");
        let (white, image) = sample(tail);
        assert!(white < image && image < 0.6, "{fps} fps at tick {tail}");
    }
}

#[test]
fn viewmodel_ibl_shares_the_world_actor_probe_normalization() {
    // Viewmodel weapons, gloves and knives take the same env-map normalisation and specular occlusion
    // as third-person actors (csgo_weapon PS b7dec050 :1845-1964 and :2022).
    let src = include_str!("../shaders/actor_pbr.wgsl");
    assert!(!src.contains("is_viewmodel && ibl_params.ibl_flags.x > 0.5 && box_count > 0u"));
    assert_eq!(
        src.matches("sample_actor_local_ibl(probe_pos, ray, r, env_n, ambient_luma, is_viewmodel)")
            .count(),
        1
    );
    assert!(!src.contains("sample_actor_local_ibl(world_pos, shade_n,"));
    assert_eq!(
        src.matches("indirect = indirect + env_spec * indirect_ao;")
            .count(),
        1
    );
    assert!(!src.contains("compute_specular_ao"));
    assert!(!src.contains("indirect_fresnel * reflected"));
}

#[test]
fn viewmodel_recoil_rotates_about_the_grip_and_follows_camera_pitch() {
    let flat = weapon_kick([0., 4.], 0.);
    let elevated = weapon_kick([0., 4.], 30_f32.to_radians());
    assert!(flat.z.abs() < 1e-6);
    assert!((elevated.z - flat.y * 0.5).abs() < 1e-5);
    for left in [false, true] {
        let root = |kick| {
            build_viewmodel_root_matrix(
                left,
                kick,
                CLASSIC_VIEWMODEL_PROFILE,
                ViewmodelBobAndSway::default(),
            )
        };
        assert_eq!(root(flat).w_axis, root(elevated).w_axis);
    }
}
