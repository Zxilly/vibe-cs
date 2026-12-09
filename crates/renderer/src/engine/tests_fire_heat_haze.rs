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
                        fire_cells: vec![[170.0, 0.0, 0.0]],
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
        false,
        None,
        None,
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
        session.fire_system.render(&mut pass);
    }
    targets.resolve_msaa_hdr(&mut encoder);
    read_scene(
        &engine.gpu,
        encoder,
        &targets.resolve_hdr_view,
        targets.sampled_depth_view(),
    )
}
