mod audio_mix;

use std::{collections::HashMap, path::PathBuf};

use chrono::Utc;
use uuid::Uuid;
use vibe_cs_domain::{
    EditingDocument, EditorKeyframe, EditorKeyframeInterpolation, EditorKeyframeProperty, Project,
    TimelineClip, TimelineClipMaterial, TimelineClipTransitions, TimelinePlacement, TimelineTrack,
    TrackKind, Transform,
};

use crate::CommandSpec;

use super::{
    audio::build_audio_filter,
    keyframes::keyframe_expression_from,
    model::{PreparedEditorClip, RenderClip, RenderProject},
    project::prepare_speed_sections,
    visual::build_visual_filter,
    *,
};

#[test]
fn canonical_project_is_the_only_export_document() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let source = directory.path().join("take.mp4");
    std::fs::write(&source, b"video").expect("source");
    let asset_id = Uuid::new_v4();
    let track_id = Uuid::new_v4();
    let project = Project {
        id: Uuid::new_v4(),
        name: "Canonical".to_owned(),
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
                clips: vec![TimelineClip {
                    id: Uuid::new_v4(),
                    name: "Take".to_owned(),
                    capture_intent: None,
                    material: TimelineClipMaterial::Asset {
                        asset_id,
                        media_duration_seconds: 5.0,
                    },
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
                }],
            }],
            markers: Vec::new(),
            settings: vibe_cs_domain::EditingDocumentSettings::default(),
        },
        created_at: Utc::now(),
        updated_at: Utc::now(),
    };
    let sources = HashMap::from([(
        asset_id.to_string(),
        EditorMediaSource {
            path: source.clone(),
            kind: EditorMediaKind::Video,
            has_audio: true,
        },
    )]);
    let output = directory.path().join("final.mp4");
    let plan = build_project_plan_with_sources(
        &project,
        &sources,
        &output,
        &EditorRenderOptions {
            encoder: EncoderSelection {
                primary: "libopenh264".to_owned(),
                fallback: None,
            },
            quality: 80,
            range_start: None,
            range_end: None,
        },
    )
    .expect("Project render plan");

    assert!((plan.duration_seconds - 5.0).abs() < f64::EPSILON);
    assert!(plan.command.args.contains(&source.into_os_string()));
    let graph = filter_graph(&plan.command).unwrap();
    assert!(graph.contains("shortest=0:format=rgb:"));
    assert!(graph.contains("scale=out_color_matrix=bt709:out_range=tv,format=yuv420p,setparams=range=limited:colorspace=bt709:color_primaries=bt709:color_trc=bt709[outv]"));
    for (key, value) in [
        ("-colorspace", "bt709"),
        ("-color_primaries", "bt709"),
        ("-color_trc", "bt709"),
        ("-color_range", "tv"),
    ] {
        assert!(
            plan.command
                .args
                .windows(2)
                .any(|pair| pair[0] == key && pair[1] == value)
        );
    }
}

#[test]
fn reverse_and_frame_hold_generate_distinct_ffmpeg_timing_filters() {
    let source = EditorMediaSource {
        path: PathBuf::from("take.mp4"),
        kind: EditorMediaKind::Video,
        has_audio: true,
    };
    let project = RenderProject {
        width: 1920,
        height: 1080,
        fps: 60,
        duration_seconds: 4.0,
        tracks: Vec::new(),
    };
    let mut clip = RenderClip {
        id: Uuid::new_v4(),
        asset_id: Some(Uuid::new_v4()),
        start: 0.0,
        duration: 4.0,
        source_in: 1.0,
        source_out: 5.0,
        speed: 1.0,
        reverse: true,
        frame_hold_source_time: None,
        volume: 1.0,
        pan: 0.0,
        transform: Transform::default(),
        effects: Vec::new(),
        video_transition_in: None,
        video_transition_out: None,
        audio_transition_in: None,
        audio_transition_out: None,
        text: None,
        keyframes: Vec::new(),
        speed_segments: Vec::new(),
    };
    let reverse_sections = prepare_speed_sections(&clip, 0.0, 4.0, 60).expect("reverse sections");
    let reverse_item = PreparedEditorClip {
        track_kind: TrackKind::Video,
        track_muted: false,
        track_solo: false,
        track_volume: 1.0,
        track_pan: 0.0,
        track_keyframes: &[],
        clip: &clip,
        source: Some(&source),
        input_index: Some(0),
        timeline_start: 0.0,
        sequence_start: 0.0,
        duration: 4.0,
        local_start: 0.0,
        speed_sections: reverse_sections,
    };
    let reverse_video =
        build_visual_filter(&project, &reverse_item, 0, "reverse").expect("reverse video filter");
    let reverse_audio =
        build_audio_filter(&reverse_item, 0, "reverse").expect("reverse audio filter");
    assert!(reverse_video.contains("trim=start=1.000000:end=5.000000,reverse"));
    assert!(
        reverse_audio.contains("atrim=start=1.000000:end=5.000000,asetpts=PTS-STARTPTS,areverse")
    );
    drop(reverse_item);

    clip.reverse = false;
    clip.duration = 7.0;
    clip.frame_hold_source_time = Some(3.0);
    let hold_sections = prepare_speed_sections(&clip, 0.0, 7.0, 60).expect("hold section");
    let hold_item = PreparedEditorClip {
        track_kind: TrackKind::Video,
        track_muted: false,
        track_solo: false,
        track_volume: 1.0,
        track_pan: 0.0,
        track_keyframes: &[],
        clip: &clip,
        source: Some(&source),
        input_index: Some(0),
        timeline_start: 0.0,
        sequence_start: 0.0,
        duration: 7.0,
        local_start: 0.0,
        speed_sections: hold_sections,
    };
    let hold_video =
        build_visual_filter(&project, &hold_item, 0, "hold").expect("hold video filter");
    assert!(hold_video.contains("trim=start=3.000000:end=3.016667"));
    assert!(hold_video.contains("select='eq(n,0)',setpts=PTS-STARTPTS"));
    assert!(
        hold_video.contains("tpad=stop_mode=clone:stop_duration=7.000000,trim=duration=7.000000")
    );
}

#[test]
fn keyframe_expression_uses_hold_bezier_and_ease_segments() {
    let mut points = vec![
        EditorKeyframe {
            id: Uuid::new_v4(),
            time: 0.0,
            property: EditorKeyframeProperty::X,
            value: 0.0,
            interpolation: EditorKeyframeInterpolation::Bezier,
            in_tangent: 0.0,
            out_tangent: 2.0,
        },
        EditorKeyframe {
            id: Uuid::new_v4(),
            time: 1.0,
            property: EditorKeyframeProperty::X,
            value: 1.0,
            interpolation: EditorKeyframeInterpolation::Linear,
            in_tangent: 0.0,
            out_tangent: 0.0,
        },
    ];
    let bezier = keyframe_expression_from(&points, EditorKeyframeProperty::X, "t", 0.0);
    assert!(bezier.contains("pow(") && bezier.contains("2.000000000"));
    points[0].interpolation = EditorKeyframeInterpolation::Hold;
    let held = keyframe_expression_from(&points, EditorKeyframeProperty::X, "t", 0.0);
    assert!(held.contains("if(lt((t),1.000000),0.000000"));
    points[0].interpolation = EditorKeyframeInterpolation::EaseInOut;
    let eased = keyframe_expression_from(&points, EditorKeyframeProperty::X, "t", 0.0);
    assert!(eased.contains("pow(") && eased.contains("*0.000000000"));
}

fn filter_graph(command: &CommandSpec) -> Option<String> {
    command
        .args
        .windows(2)
        .find(|pair| pair[0] == "-filter_complex")
        .map(|pair| pair[1].to_string_lossy().into_owned())
}
