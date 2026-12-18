use chrono::DateTime;
use uuid::Uuid;

use super::*;
use crate::{
    EditorMarker, EditorSpeedSegment, HlaeCameraStyle, MAX_EDITOR_CLIP_SPEED,
    MIN_EDITOR_CLIP_SPEED, RecordingPresentation, RecordingVoicePolicy, TrackKind, Transform,
};

pub(super) fn capture() -> CaptureIntent {
    CaptureIntent {
        demo_id: Uuid::from_u128(1),
        highlight_id: Some("highlight-1".to_owned()),
        player_id: "76561198041683378".to_owned(),
        start_tick: 100,
        end_tick: 200,
        pre_roll_seconds: 1.0,
        post_roll_seconds: 1.0,
        victim_pov: false,
        camera_style: HlaeCameraStyle::Pov,
        camera_keys: Vec::new(),
        presentation: Some(RecordingPresentation {
            camera_fov: 90.0,
            viewmodel_fov: 68.0,
            flash_alpha: u8::MAX,
            show_hud: true,
            show_radar: true,
            voice: RecordingVoicePolicy::AllPlayers,
        }),
    }
}

#[test]
fn free_camera_keys_validate_and_invalidate_the_capture() {
    let defaults = crate::RecordingDefaults::default();
    let mut intent = capture();
    intent.camera_style = HlaeCameraStyle::Free;
    intent.presentation = None;
    assert!(intent.validate().is_err());
    intent.camera_keys.push(crate::FreeCameraKey {
        tick: 125,
        x: 1.,
        y: 2.,
        z: 3.,
        pitch: 0.,
        yaw: 0.,
        roll: 0.,
        fov: 90.,
        interpolation: None,
    });
    intent.validate().unwrap();
    let before = intent.fingerprint(&defaults).unwrap();
    // Explicit Linear matches omitted interpolation.
    intent.camera_keys[0].interpolation = Some(crate::FreeCameraInterpolation::Linear);
    assert_eq!(before, intent.fingerprint(&defaults).unwrap());
    // Switching to Cubic invalidates the take fingerprint.
    intent.camera_keys[0].interpolation = Some(crate::FreeCameraInterpolation::Cubic);
    let cubic_single = intent.fingerprint(&defaults).unwrap();
    assert_ne!(before, cubic_single);
    // Effective shot-wide interpolation: `[Cubic, Linear]` matches `[Cubic, Cubic]`.
    let mut second_key = intent.camera_keys[0];
    second_key.tick = 175;
    second_key.x = 5.0;
    second_key.interpolation = Some(crate::FreeCameraInterpolation::Linear);
    intent.camera_keys.push(second_key);
    let mixed_cubic = intent.fingerprint(&defaults).unwrap();
    intent.camera_keys[1].interpolation = Some(crate::FreeCameraInterpolation::Cubic);
    let all_cubic = intent.fingerprint(&defaults).unwrap();
    assert_eq!(mixed_cubic, all_cubic);
    intent.camera_keys.pop();
    intent.camera_keys[0].interpolation = None;
    intent.camera_keys[0].roll = 10.;
    assert_ne!(before, intent.fingerprint(&defaults).unwrap());
    let duplicate = intent.camera_keys[0];
    intent.camera_keys.push(duplicate);
    assert!(intent.validate().is_err());
}

#[test]
fn global_recording_spec_changes_deterministically_invalidate_takes() {
    let base = crate::RecordingDefaults::default();
    let mut inheriting_pov = clip(100);
    inheriting_pov.capture_intent.as_mut().unwrap().presentation = None;
    let recorded_pov = inheriting_pov
        .with_recorded_take(Uuid::from_u128(40), Uuid::from_u128(41), 8.0, &base)
        .expect("attach POV take");
    assert_eq!(
        recorded_pov.materialization_state(&base).unwrap(),
        TimelineClipMaterializationState::Recorded
    );

    // Resolution and FPS changes invalidate every clip (both inheriting and explicit).
    let mut lower_res = base.clone();
    lower_res.resolution = "1280x720".to_owned();
    assert_eq!(
        recorded_pov.materialization_state(&lower_res).unwrap(),
        TimelineClipMaterializationState::Stale
    );

    let mut lower_fps = base.clone();
    lower_fps.fps = 30;
    assert_eq!(
        recorded_pov.materialization_state(&lower_fps).unwrap(),
        TimelineClipMaterializationState::Stale
    );

    // Changing global presentation flags invalidates clips inheriting defaults.
    for mutated in [
        {
            let mut cfg = base.clone();
            cfg.show_hud = false;
            cfg
        },
        {
            let mut cfg = base.clone();
            cfg.show_radar = false;
            cfg
        },
        {
            let mut cfg = base.clone();
            cfg.flash_alpha = 128;
            cfg
        },
        {
            let mut cfg = base.clone();
            cfg.voice = RecordingVoicePolicy::Muted;
            cfg
        },
        {
            let mut cfg = base.clone();
            cfg.camera_fov = 105.0;
            cfg
        },
        {
            let mut cfg = base.clone();
            cfg.viewmodel_fov = 60.0;
            cfg
        },
    ] {
        assert_eq!(
            recorded_pov.materialization_state(&mutated).unwrap(),
            TimelineClipMaterializationState::Stale
        );
    }

    // A clip with explicit presentation override ignores global presentation changes
    // but is still invalidated by global resolution / fps changes.
    let explicit_pov = clip(101)
        .with_recorded_take(Uuid::from_u128(42), Uuid::from_u128(43), 8.0, &base)
        .expect("attach explicit POV take");
    let mut hud_off = base.clone();
    hud_off.show_hud = false;
    assert_eq!(
        explicit_pov.materialization_state(&hud_off).unwrap(),
        TimelineClipMaterializationState::Recorded
    );
    assert_eq!(
        explicit_pov.materialization_state(&lower_res).unwrap(),
        TimelineClipMaterializationState::Stale
    );
    assert_eq!(
        explicit_pov.materialization_state(&lower_fps).unwrap(),
        TimelineClipMaterializationState::Stale
    );

    // Non-POV shots inheriting defaults ignore POV-only FOV tweaks,
    // while still invalidating on scene-level flags (HUD/radar/flash/voice/res/fps).
    let mut observer = clip(102);
    let observer_intent = observer.capture_intent.as_mut().unwrap();
    observer_intent.camera_style = HlaeCameraStyle::Orbit;
    observer_intent.presentation = None;
    let recorded_observer = observer
        .with_recorded_take(Uuid::from_u128(44), Uuid::from_u128(45), 8.0, &base)
        .expect("attach observer take");
    let mut pov_fov_changed = base.clone();
    pov_fov_changed.camera_fov = 110.0;
    pov_fov_changed.viewmodel_fov = 58.0;
    assert_eq!(
        recorded_observer
            .materialization_state(&pov_fov_changed)
            .unwrap(),
        TimelineClipMaterializationState::Recorded
    );
    assert_eq!(
        recorded_observer.materialization_state(&hud_off).unwrap(),
        TimelineClipMaterializationState::Stale
    );
}

pub(super) fn clip(id: u128) -> TimelineClip {
    TimelineClip {
        id: Uuid::from_u128(id),
        name: format!("clip-{id}"),
        capture_intent: Some(capture()),
        material: TimelineClipMaterial::Planned,
        placement: TimelinePlacement {
            start: 0.0,
            duration: 5.0,
            source_in: 0.0,
            source_out: 5.0,
            speed: 1.0,
            reverse: false,
            frame_hold_source_time: None,
            volume: 1.0,
            pan: 0.0,
            enabled: true,
        },
        transform: Transform::default(),
        effects: Vec::new(),
        transitions: TimelineClipTransitions::default(),
        text: None,
        metadata: serde_json::json!({}),
        group_id: None,
        link_group_id: None,
        keyframes: Vec::new(),
        speed_segments: Vec::new(),
    }
}

pub(super) fn project() -> Project {
    let track_id = Uuid::from_u128(10);
    Project {
        id: Uuid::from_u128(20),
        name: "NiKo reel".to_owned(),
        revision: 1,
        document: EditingDocument {
            width: 1920,
            height: 1080,
            fps: 60,
            duration_seconds: 5.0,
            story_track_id: track_id,
            tracks: vec![TimelineTrack {
                id: track_id,
                name: "Story".to_owned(),
                kind: TrackKind::Video,
                order: 0,
                muted: false,
                solo: false,
                volume: 1.0,
                pan: 0.0,
                keyframes: Vec::new(),
                locked: false,
                hidden: false,
                clips: vec![clip(100), clip(101)],
            }],
            markers: Vec::new(),
            settings: EditingDocumentSettings::default(),
        },
        created_at: DateTime::UNIX_EPOCH,
        updated_at: DateTime::UNIX_EPOCH,
    }
}

pub(super) fn patch(project: &Project, operations: Vec<ProjectEditOperation>) -> ProjectPatch {
    ProjectPatch {
        project_id: project.id,
        base_revision: project.revision,
        scope: ProjectPatchScope::Project,
        author: ProjectChangeAuthor::Agent {
            session_id: Uuid::from_u128(30),
            turn_id: Uuid::from_u128(31),
        },
        summary: "Replan story".to_owned(),
        reverts_change_group_id: None,
        operations,
    }
}

#[test]
fn placement_edits_keep_a_take_compatible_but_capture_edits_make_it_stale() {
    let defaults = crate::RecordingDefaults::default();
    let mut timeline_clip = clip(100);
    let fingerprint = timeline_clip
        .capture_intent
        .as_ref()
        .expect("capture")
        .fingerprint(&defaults)
        .expect("fingerprint");
    timeline_clip.material = TimelineClipMaterial::Take {
        take_id: Uuid::from_u128(40),
        asset_id: Uuid::from_u128(41),
        capture_fingerprint: fingerprint,
        media_duration_seconds: 8.0,
    };
    timeline_clip.placement.start = 30.0;
    timeline_clip.placement.source_in = 1.0;
    timeline_clip.placement.source_out = 4.0;
    assert_eq!(
        timeline_clip
            .materialization_state(&defaults)
            .expect("state"),
        TimelineClipMaterializationState::Recorded
    );

    timeline_clip
        .capture_intent
        .as_mut()
        .expect("capture")
        .start_tick += 1;
    assert_eq!(
        timeline_clip
            .materialization_state(&defaults)
            .expect("state"),
        TimelineClipMaterializationState::Stale
    );
}

#[test]
fn a_few_missing_frames_never_retime_the_authored_clip() {
    let defaults = crate::RecordingDefaults::default();
    let current = clip(100);
    let recorded = current
        .with_recorded_take(Uuid::from_u128(40), Uuid::from_u128(41), 4.98, &defaults)
        .expect("attach Take");

    assert_eq!(recorded.placement, current.placement);
    assert_eq!(
        recorded.materialization_state(&defaults).expect("state"),
        TimelineClipMaterializationState::Stale
    );
}

#[test]
fn materially_short_take_preserves_the_authored_placement_and_stays_stale() {
    let defaults = crate::RecordingDefaults::default();
    let mut current = clip(100);
    current.placement.duration = 14.0;
    current.placement.source_out = 14.0;
    let recorded = current
        .with_recorded_take(
            Uuid::from_u128(40),
            Uuid::from_u128(41),
            9.740_746_3,
            &defaults,
        )
        .expect("attach short Take");

    assert_eq!(recorded.placement, current.placement);
    assert_eq!(
        recorded.materialization_state(&defaults).expect("state"),
        TimelineClipMaterializationState::Stale
    );
}

#[test]
fn short_recorded_take_preserves_uncovered_and_segmented_source_ranges() {
    let defaults = crate::RecordingDefaults::default();
    let mut current = clip(100);
    current.placement.source_in = 2.0;
    current.placement.source_out = 7.0;
    let recorded = current
        .with_recorded_take(Uuid::from_u128(40), Uuid::from_u128(41), 2.0, &defaults)
        .expect("keep insufficient media evidence");
    assert_eq!(recorded.placement, current.placement);
    assert_eq!(
        recorded.materialization_state(&defaults).unwrap(),
        TimelineClipMaterializationState::Stale
    );

    current.speed_segments.push(EditorSpeedSegment {
        id: Uuid::from_u128(42),
        start: 0.0,
        end: 5.0,
        speed: 1.0,
    });
    let recorded = current
        .with_recorded_take(Uuid::from_u128(40), Uuid::from_u128(41), 6.0, &defaults)
        .expect("keep segmented placement");
    assert_eq!(recorded.placement, current.placement);
    assert_eq!(recorded.speed_segments, current.speed_segments);
    assert_eq!(
        recorded.materialization_state(&defaults).unwrap(),
        TimelineClipMaterializationState::Stale
    );
}

#[test]
fn constant_speed_placement_requires_renderer_and_timeline_to_share_one_duration() {
    let mut current = project();
    current.document.tracks[0].clips[0].placement.speed = MIN_EDITOR_CLIP_SPEED / 2.0;
    assert!(current.validate().is_err());

    current.document.tracks[0].clips[0].placement.speed = MAX_EDITOR_CLIP_SPEED + 1.0;
    assert!(current.validate().is_err());

    current.document.tracks[0].clips[0].placement.speed = 2.0;
    assert!(current.validate().is_err());

    current.document.tracks[0].clips[0].placement.duration = 2.5;
    assert!(current.validate().is_ok());
}

#[test]
fn reverse_and_frame_hold_are_explicit_constant_speed_modes() {
    let mut reversed = project();
    reversed.document.tracks[0].clips[0].placement.reverse = true;
    assert!(reversed.validate().is_ok());

    let mut held = project();
    held.document.tracks[0].clips[0].placement.duration = 12.0;
    held.document.tracks[0].clips[0]
        .placement
        .frame_hold_source_time = Some(2.5);
    held.document.duration_seconds = 12.0;
    assert!(held.validate().is_ok());

    held.document.tracks[0].clips[0]
        .placement
        .frame_hold_source_time = Some(6.0);
    assert!(held.validate().is_err());

    let mut incompatible = project();
    incompatible.document.tracks[0].clips[0].placement.reverse = true;
    incompatible.document.tracks[0].clips[0]
        .speed_segments
        .push(EditorSpeedSegment {
            id: Uuid::from_u128(42),
            start: 0.0,
            end: 5.0,
            speed: 1.0,
        });
    assert!(incompatible.validate().is_err());
}

#[test]
fn sequence_markers_require_current_typed_properties_and_valid_geometry() {
    let marker = EditorMarker {
        id: Uuid::from_u128(90),
        time: 1.0,
        duration: 2.0,
        label: "Retake".to_owned(),
        color: "#2F6FED".to_owned(),
        kind: crate::EditorMarkerKind::Segmentation,
        comment: "Round-deciding retake".to_owned(),
    };
    let mut current = project();
    current.document.markers.push(marker.clone());
    assert!(current.validate().is_ok());

    let mut duplicate = current.clone();
    duplicate.document.markers.push(marker);
    assert!(duplicate.validate().is_err());

    let mut invalid = current;
    invalid.document.markers[0].duration = -1.0;
    assert!(invalid.validate().is_err());

    assert!(
        serde_json::from_value::<EditorMarker>(serde_json::json!({
            "id": Uuid::from_u128(91),
            "time": 1.0,
            "label": "old marker",
            "color": "#2F6FED"
        }))
        .is_err()
    );
}

#[test]
fn transition_channels_have_independent_typed_duration_invariants() {
    let mut value = project();
    {
        let clip = &mut value.document.tracks[0].clips[0];
        clip.transitions.video_in = Some(EditorTransition {
            kind: EditorTransitionKind::Fade,
            duration_seconds: 1.0,
        });
        clip.transitions.audio_in = Some(EditorTransition {
            kind: EditorTransitionKind::ConstantPower,
            duration_seconds: 0.5,
        });
    }
    assert!(value.validate().is_ok());

    value.document.tracks[0].clips[0].transitions.video_in = Some(EditorTransition {
        kind: EditorTransitionKind::ConstantPower,
        duration_seconds: 1.0,
    });
    assert!(value.validate().is_err());

    value.document.tracks[0].clips[0].transitions.video_in = None;
    value.document.tracks[0].clips[0].transitions.audio_out = Some(EditorTransition {
        kind: EditorTransitionKind::Fade,
        duration_seconds: 4.5,
    });
    assert!(value.validate().is_err());
}

#[test]
fn speed_segments_must_cover_one_contiguous_timeline_and_source_range() {
    let mut current = project();
    let clip = &mut current.document.tracks[0].clips[0];
    clip.speed_segments = vec![
        EditorSpeedSegment {
            id: Uuid::from_u128(41),
            start: 0.0,
            end: 2.0,
            speed: 0.5,
        },
        EditorSpeedSegment {
            id: Uuid::from_u128(42),
            start: 2.0,
            end: 4.0,
            speed: 1.5,
        },
        EditorSpeedSegment {
            id: Uuid::from_u128(43),
            start: 4.0,
            end: 5.0,
            speed: 1.0,
        },
    ];
    assert!(current.validate().is_ok());

    let mut gap = current.clone();
    gap.document.tracks[0].clips[0].speed_segments[1].start = 2.5;
    assert!(gap.validate().is_err());

    let mut duplicate = current.clone();
    duplicate.document.tracks[0].clips[0].speed_segments[1].id = Uuid::from_u128(41);
    assert!(duplicate.validate().is_err());

    let mut wrong_source = current;
    wrong_source.document.tracks[0].clips[0].speed_segments[1].speed = 1.0;
    assert!(wrong_source.validate().is_err());
}
