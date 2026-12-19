use std::collections::HashMap;

use chrono::Utc;
use uuid::Uuid;
use vibe_cs_domain::{
    EditingDocument, EditorKeyframe, EditorKeyframeInterpolation, EditorKeyframeProperty,
    EditorTransition, EditorTransitionKind, Project, TimelineClip, TimelineClipMaterial,
    TimelineClipTransitions, TimelinePlacement, TimelineTrack, TrackKind, Transform,
};

use super::{
    EditorMediaKind, EditorMediaSource, EditorRenderOptions, EncoderSelection,
    build_project_plan_with_sources,
};

#[test]
fn independent_audio_tracks_mix_with_gain_fades_and_mute_in_final_export() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let first_source = directory.path().join("first.wav");
    let second_source = directory.path().join("second.wav");
    std::fs::write(&first_source, b"first").expect("first source");
    std::fs::write(&second_source, b"second").expect("second source");
    let story_id = Uuid::new_v4();
    let first_asset = Uuid::new_v4();
    let second_asset = Uuid::new_v4();
    let audio_clip =
        |name: &str, asset_id: Uuid, start: f64, volume: f64, fade: bool| TimelineClip {
            id: Uuid::new_v4(),
            name: name.to_owned(),
            capture_intent: None,
            material: TimelineClipMaterial::Asset {
                asset_id,
                media_duration_seconds: 8.0,
            },
            placement: TimelinePlacement {
                start,
                duration: 8.0,
                source_in: 0.0,
                source_out: 8.0,
                speed: 1.0,
                reverse: false,
                frame_hold_source_time: None,
                volume,
                pan: 0.0,
                enabled: true,
            },
            transform: Transform::default(),
            effects: Vec::new(),
            transitions: TimelineClipTransitions {
                video_in: None,
                video_out: None,
                audio_in: fade.then_some(EditorTransition {
                    kind: EditorTransitionKind::Fade,
                    duration_seconds: 1.5,
                }),
                audio_out: fade.then_some(EditorTransition {
                    kind: EditorTransitionKind::Fade,
                    duration_seconds: 1.5,
                }),
            },
            text: None,
            metadata: serde_json::json!({}),
            group_id: None,
            link_group_id: None,
            keyframes: if fade {
                vec![EditorKeyframe {
                    id: Uuid::new_v4(),
                    time: 4.0,
                    property: EditorKeyframeProperty::Volume,
                    value: 0.5,
                    interpolation: EditorKeyframeInterpolation::Linear,
                    in_tangent: 0.0,
                    out_tangent: 0.0,
                }]
            } else {
                Vec::new()
            },
            speed_segments: Vec::new(),
        };
    let mut project = Project {
        id: Uuid::new_v4(),
        name: "Audio-only export".to_owned(),
        revision: 1,
        document: EditingDocument {
            width: 1920,
            height: 1080,
            fps: 60,
            duration_seconds: 12.0,
            story_track_id: story_id,
            tracks: vec![
                TimelineTrack {
                    id: story_id,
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
                    clips: Vec::new(),
                },
                TimelineTrack {
                    id: Uuid::new_v4(),
                    name: "A1".to_owned(),
                    kind: TrackKind::Audio,
                    order: 1,
                    muted: false,
                    solo: false,
                    volume: 1.0,
                    pan: 0.0,
                    keyframes: Vec::new(),
                    locked: false,
                    hidden: false,
                    clips: vec![audio_clip("First", first_asset, 0.0, 1.0, true)],
                },
                TimelineTrack {
                    id: Uuid::new_v4(),
                    name: "A2".to_owned(),
                    kind: TrackKind::Audio,
                    order: 2,
                    muted: false,
                    solo: false,
                    volume: 1.0,
                    pan: 0.0,
                    keyframes: Vec::new(),
                    locked: false,
                    hidden: false,
                    clips: vec![audio_clip("Second", second_asset, 4.0, 0.25, false)],
                },
            ],
            markers: Vec::new(),
            settings: vibe_cs_domain::EditingDocumentSettings::default(),
        },
        created_at: Utc::now(),
        updated_at: Utc::now(),
    };
    let sources = HashMap::from([
        (
            first_asset.to_string(),
            EditorMediaSource {
                path: first_source.clone(),
                kind: EditorMediaKind::Audio,
                has_audio: true,
            },
        ),
        (
            second_asset.to_string(),
            EditorMediaSource {
                path: second_source.clone(),
                kind: EditorMediaKind::Audio,
                has_audio: true,
            },
        ),
    ]);
    let options = EditorRenderOptions {
        encoder: EncoderSelection {
            primary: "libopenh264".to_owned(),
            fallback: None,
        },
        quality: 80,
        range_start: None,
        range_end: None,
    };
    let plan = build_project_plan_with_sources(
        &project,
        &sources,
        &directory.path().join("mixed.mp4"),
        &options,
    )
    .expect("mixed audio plan");
    let filter = plan.job.filter.as_deref().expect("filter graph");

    assert!(filter.contains("volume='") && filter.contains("eval=frame"));
    assert!(filter.contains("afade=t=in:st=0:d=1.500000"));
    assert!(filter.contains("afade=t=out:st=6.500000:d=1.500000"));
    assert!(filter.contains("volume=0.250000"));
    assert!(filter.contains("adelay=delays=192000S:all=1"));
    assert!(filter.contains("amix=inputs=2"));
    assert!(
        plan.job
            .inputs
            .iter()
            .any(|input| input.source == first_source.to_string_lossy())
    );
    assert!(
        plan.job
            .inputs
            .iter()
            .any(|input| input.source == second_source.to_string_lossy())
    );

    project.document.tracks[2].muted = true;
    let muted = build_project_plan_with_sources(
        &project,
        &sources,
        &directory.path().join("muted.mp4"),
        &options,
    )
    .expect("muted audio plan");
    let muted_filter = muted.job.filter.as_deref().expect("muted filter graph");
    assert!(
        !muted
            .job
            .inputs
            .iter()
            .any(|input| input.source == second_source.to_string_lossy())
    );
    assert!(!muted_filter.contains("amix="));
    assert!(muted_filter.contains("afade=t=in"));

    project.document.tracks[2].muted = false;
    project.document.tracks[1].solo = true;
    project.document.tracks[1].volume = 0.5;
    project.document.tracks[1].pan = 0.25;
    project.document.tracks[1].keyframes = vec![
        EditorKeyframe {
            id: Uuid::new_v4(),
            time: 0.0,
            property: EditorKeyframeProperty::Volume,
            value: 0.5,
            interpolation: EditorKeyframeInterpolation::Linear,
            in_tangent: 0.0,
            out_tangent: 0.0,
        },
        EditorKeyframe {
            id: Uuid::new_v4(),
            time: 4.0,
            property: EditorKeyframeProperty::Pan,
            value: 0.5,
            interpolation: EditorKeyframeInterpolation::Linear,
            in_tangent: 0.0,
            out_tangent: 0.0,
        },
    ];
    project.document.tracks[1].clips[0].placement.pan = -0.25;
    project.document.tracks[1].clips[0]
        .keyframes
        .push(EditorKeyframe {
            id: Uuid::new_v4(),
            time: 2.0,
            property: EditorKeyframeProperty::Pan,
            value: -0.5,
            interpolation: EditorKeyframeInterpolation::Linear,
            in_tangent: 0.0,
            out_tangent: 0.0,
        });
    let solo = build_project_plan_with_sources(
        &project,
        &sources,
        &directory.path().join("solo.mp4"),
        &options,
    )
    .expect("solo audio plan");
    let solo_filter = solo.job.filter.as_deref().expect("solo filter graph");
    assert!(
        solo.job
            .inputs
            .iter()
            .any(|input| input.source == first_source.to_string_lossy())
    );
    assert!(
        !solo
            .job
            .inputs
            .iter()
            .any(|input| input.source == second_source.to_string_lossy())
    );
    assert!(!solo_filter.contains("amix="));
    assert!(solo_filter.matches("aeval=").count() >= 2);
    assert!(solo_filter.contains("volume='0.500000':eval=frame"));
}
