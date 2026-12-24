use crate::{
    camera::CameraMode,
    gpu::pollster_block_on,
    scene::{
        RenderCameraSample, RenderPlayerState, RenderUtilityState, SceneFrameSnapshot,
        build_dynamic_primitives,
    },
};

use super::{
    super::super::{types::compute_aperture_rect, uniforms_stage::FrameDrawPrep},
    DEFAULT_VIEWPORT_ID, NativeSceneEngine, Pixel, quality, read_scene, supported_samples,
};

#[test]
fn fire_gpu_native_scene_copies_opaque_hdr_for_active_heat_haze() {
    let mut engine = NativeSceneEngine::new_headless(None).expect("headless GPU");
    let viewport = DEFAULT_VIEWPORT_ID;
    let edge = 384;
    let snapshot = SceneFrameSnapshot {
        tick: 128.0,
        tick_rate: 64.0,
        mode: Some(CameraMode::Camera),
        camera_aspect_ratio: Some(1.0),
        camera_pose: Some(RenderCameraSample {
            tick: 128.0,
            position: [0.0, 0.0, 55.0],
            quaternion: None,
            yaw: 0.0,
            pitch: 0.0,
            fov: 90.0,
            has_issue: false,
        }),
        show_players: true,
        players: vec![RenderPlayerState {
            id: "background".into(),
            team: "ct".into(),
            alive: true,
            position: [270.0, 0.0, 26.0],
            ..Default::default()
        }],
        show_utilities: true,
        ..Default::default()
    };
    let opaque_vert_count = build_dynamic_primitives(&snapshot, CameraMode::Camera, false)
        .0
        .len() as u32;
    for samples in supported_samples(&engine.gpu) {
        let scope = engine
            .gpu
            .device
            .push_error_scope(wgpu::ErrorFilter::Validation);
        engine.set_quality_for(viewport, quality(samples));
        engine.set_snapshot_for(viewport, snapshot.clone());
        let (encoder, ..) = engine.encode_full_frame_for(viewport, edge, edge, 0.0);
        let targets = engine.sessions[viewport].targets.as_ref().unwrap();
        assert_eq!(targets.sample_count, samples);
        let bare = read_scene(
            &engine.gpu,
            encoder,
            &targets.resolve_hdr_view,
            targets.sampled_depth_view(),
        );
        assert!(
            bare.iter().any(|p| p.depth < 1.0),
            "opaque backdrop geometry is visible"
        );

        for kind in ["molotov", "incendiary"] {
            engine.set_snapshot_for(
                viewport,
                SceneFrameSnapshot {
                    utilities: vec![RenderUtilityState {
                        id: Some("test-fire".into()),
                        kind: kind.into(),
                        position: [170.0, 0.0, 0.0],
                        fire_cells: [[170.0, 0.0, 0.0]]
                            .into_iter()
                            .map(|position| crate::RenderFireCell {
                                position,
                                birth_sec: 0.0,
                            })
                            .collect(),
                        radius: 95.0,
                        age_sec: 2.0,
                        alpha: 1.0,
                        ..Default::default()
                    }],
                    ..snapshot.clone()
                },
            );
            let (encoder, ..) = engine.encode_full_frame_for(viewport, edge, edge, 0.0);
            let session = &engine.sessions[viewport];
            assert!(
                session.fire_system.has_heat_haze(),
                "{samples}x {kind} plume is active"
            );
            let targets = session.targets.as_ref().unwrap();
            let scene = read_scene(
                &engine.gpu,
                encoder,
                &targets.resolve_hdr_view,
                targets.sampled_depth_view(),
            );
            let encoder = engine
                .gpu
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
            let opaque = read_scene(
                &engine.gpu,
                encoder,
                &targets.opaque_color_view,
                targets.sampled_depth_view(),
            );
            assert!(
                opaque.iter().zip(&bare).all(|(a, b)| a.color == b.color),
                "{samples}x {kind} copied the opaque background before Pass 3",
            );
            let flames_only = render_flames_without_haze(&engine, edge, samples, opaque_vert_count);
            assert!(
                scene
                    .iter()
                    .zip(&flames_only)
                    .any(|(with_haze, without_haze)| {
                        (0..3).any(|channel| {
                            (with_haze.color[channel] - without_haze.color[channel]).abs() > 0.001
                        })
                    }),
                "{samples}x {kind} refracted the opaque scene under the flames",
            );
        }
        let validation = pollster_block_on(scope.pop());
        assert!(
            validation.is_none(),
            "{samples}x fire validation: {validation:?}"
        );
    }
}

// Reuse the same opaque MSAA samples and prepared sprites as the full frame to
// isolate haze from the flames and projected ground field.
fn render_flames_without_haze(
    engine: &NativeSceneEngine,
    edge: u32,
    samples: u32,
    opaque_vert_count: u32,
) -> Vec<Pixel> {
    let viewport = DEFAULT_VIEWPORT_ID;
    let session = &engine.sessions[viewport];
    let targets = session.targets.as_ref().unwrap();
    let mut encoder = engine
        .gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    engine.encode_shadow_and_opaque_passes(
        &mut encoder,
        viewport,
        compute_aperture_rect(CameraMode::Camera, edge, edge, Some(1.0)),
        edge,
        edge,
        samples,
        false,
        &[],
        &[],
        &FrameDrawPrep {
            opaque_vert_count,
            alpha_vert_count: 0,
            has_water_bg: false,
        },
    );
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: targets
                    .msaa_hdr_view
                    .as_ref()
                    .unwrap_or(&targets.resolve_hdr_view),
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &targets.depth_view,
                depth_ops: None,
                stencil_ops: None,
            }),
            ..Default::default()
        });
        session.fire_system.render_field(&mut pass);
    }
    targets.resolve_msaa_hdr(&mut encoder);
    session.fire_system.encode_sprites(
        &engine.gpu.device,
        &mut encoder,
        &targets.inferno_influence_view,
        &targets.resolve_hdr_view,
        [0, 0, edge, edge],
    );
    read_scene(
        &engine.gpu,
        encoder,
        &targets.resolve_hdr_view,
        targets.sampled_depth_view(),
    )
}

#[test]
fn smoke_hides_distant_fire_but_preserves_nearby_fire_and_bloom() {
    let mut engine = NativeSceneEngine::new_headless(None).expect("headless GPU");
    let viewport = DEFAULT_VIEWPORT_ID;
    let smoke = RenderUtilityState {
        id: Some("cloud".into()),
        kind: "smoke".into(),
        position: [420., 0., 55.],
        radius: 155.,
        age_sec: 4.,
        alpha: 1.,
        ..Default::default()
    };
    let flame = |distance| {
        let position = [distance, 0., 40.];
        RenderUtilityState {
            id: Some("fire".into()),
            kind: "molotov".into(),
            position,
            fire_cells: vec![crate::RenderFireCell {
                position,
                birth_sec: 0.,
            }],
            radius: 95.,
            age_sec: 2.,
            alpha: 1.,
            ..Default::default()
        }
    };
    for samples in supported_samples(&engine.gpu) {
        let mut settings = quality(samples);
        settings.bloom_enabled = true;
        engine.set_quality_for(viewport, settings);
        let mut render = |utilities| {
            engine.set_snapshot_for(
                viewport,
                SceneFrameSnapshot {
                    tick: 256.,
                    tick_rate: 64.,
                    mode: Some(CameraMode::Camera),
                    camera_aspect_ratio: Some(1.),
                    camera_pose: Some(RenderCameraSample {
                        tick: 256.,
                        position: [0., 0., 55.],
                        quaternion: None,
                        yaw: 0.,
                        pitch: 0.,
                        fov: 90.,
                        has_issue: false,
                    }),
                    show_utilities: true,
                    utilities,
                    ..Default::default()
                },
            );
            let (encoder, ..) = engine.encode_full_frame_for(viewport, 256, 256, 0.);
            let targets = engine.sessions[viewport].targets.as_ref().unwrap();
            let probe = |encoder, view: &wgpu::TextureView| {
                let pixels = read_scene(&engine.gpu, encoder, view, targets.sampled_depth_view());
                let n = view.texture().width() as usize;
                // Restrict both readbacks to the same central rays traversing
                // the dense part of the cloud, away from the rolling fringe.
                let center = n * 7 / 16..n * 9 / 16;
                center
                    .clone()
                    .flat_map(|row| &pixels[row * n + center.start..row * n + center.end])
                    .map(|pixel| pixel.color[0])
                    .fold(0_f32, f32::max)
            };
            let direct = probe(encoder, &targets.resolve_hdr_view);
            let bloom = probe(
                engine
                    .gpu
                    .device
                    .create_command_encoder(&wgpu::CommandEncoderDescriptor::default()),
                &targets.fire_bloom_view,
            );
            [direct, bloom]
        };
        let far = render(vec![flame(760.)]);
        let hidden = render(vec![flame(760.), smoke.clone()]);
        let near = render(vec![flame(150.)]);
        let visible = render(vec![flame(150.), smoke.clone()]);
        let cloud = render(vec![smoke.clone()])[0];
        eprintln!(
            "{samples}x far {far:?}, behind {hidden:?}, near {near:?}, ahead {visible:?}, cloud {cloud}"
        );
        assert!(far[0] > cloud + 1. && far[1] > 1.);
        assert!(near[0] > cloud + 1. && near[1] > 1.);
        assert!((hidden[0] - cloud).abs() < 0.05 && hidden[1] < 0.05);
        assert!(visible[0] > near[0] * 0.9);
        assert_eq!(visible[1], near[1]);
    }
}
