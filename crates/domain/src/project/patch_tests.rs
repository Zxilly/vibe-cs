use chrono::DateTime;
use uuid::Uuid;

use super::tests::{clip, patch, project};
use super::*;
use crate::{EditorKeyframe, TextStyle, TrackKind};

#[test]
fn whole_story_replan_commits_once_and_its_inverse_restores_the_head() {
    let mut current = project();
    let original = current.clone();
    let track_id = current.document.story_track_id;
    let mut replacement = clip(102);
    replacement.placement.start = 12.0;
    let group = current
        .apply_patch(
            patch(
                &current,
                vec![ProjectEditOperation::ReplaceTrackClips {
                    track_id,
                    clips: vec![replacement],
                }],
            ),
            Uuid::from_u128(50),
            DateTime::UNIX_EPOCH + chrono::Duration::seconds(1),
        )
        .expect("replan");
    assert_eq!(current.revision, 2);
    assert_eq!(current.document.tracks[0].clips.len(), 1);
    assert!((current.document.duration_seconds - 17.0).abs() < f64::EPSILON);
    assert_eq!(group.from_revision, 1);
    assert_eq!(group.to_revision, 2);

    current
        .apply_patch(
            ProjectPatch {
                project_id: current.id,
                base_revision: current.revision,
                scope: ProjectPatchScope::Project,
                author: ProjectChangeAuthor::Human,
                reverts_change_group_id: Some(group.id),
                summary: "Undo Agent replan".to_owned(),
                operations: group.inverse_operations,
            },
            Uuid::from_u128(51),
            DateTime::UNIX_EPOCH + chrono::Duration::seconds(2),
        )
        .expect("undo");
    assert_eq!(current.document, original.document);
    assert_eq!(current.revision, 3);
}

#[test]
fn invalid_staged_result_never_changes_the_project_head() {
    let mut current = project();
    let original = current.clone();
    let duplicate = current.document.tracks[0].clips[0].clone();
    let result = current.apply_patch(
        patch(
            &current,
            vec![ProjectEditOperation::InsertClip {
                track_id: current.document.story_track_id,
                index: 2,
                clip: Box::new(duplicate),
            }],
        ),
        Uuid::from_u128(52),
        DateTime::UNIX_EPOCH,
    );
    assert!(result.is_err());
    assert_eq!(current, original);
}

#[test]
fn delivery_gate_names_only_enabled_unresolved_clips() {
    let defaults = crate::RecordingDefaults::default();
    let mut current = project();
    current.document.tracks[0].clips[1].placement.enabled = false;
    assert_eq!(
        current.unresolved_delivery_clips(&defaults).expect("gate"),
        vec![Uuid::from_u128(100)]
    );

    current.document.tracks[0].clips[0].text = Some(TextStyle {
        content: "Title".to_owned(),
        font_family: "Arial".to_owned(),
        font_asset_id: None,
        font_size: 64.0,
        color: "white".to_owned(),
        background: None,
        align: "center".to_owned(),
    });
    assert_eq!(
        current
            .unresolved_delivery_clips(&defaults)
            .expect("text delivery gate")
            .len(),
        0
    );
}

#[test]
fn project_document_rejects_a_non_video_story_track() {
    let mut current = project();
    current.document.tracks[0].kind = TrackKind::Audio;
    assert!(current.validate().is_err());
}

#[test]
fn caption_tracks_are_generated_text_only() {
    let mut current = project();
    let mut caption = clip(102);
    caption.capture_intent = None;
    caption.name = "Watch connector".to_owned();
    caption.text = Some(TextStyle {
        content: "Watch connector".to_owned(),
        font_family: "Arial".to_owned(),
        font_asset_id: None,
        font_size: 48.0,
        color: "#FFFFFF".to_owned(),
        background: Some("#000000".to_owned()),
        align: "center".to_owned(),
    });
    current.document.tracks.push(TimelineTrack {
        id: Uuid::from_u128(11),
        name: "English".to_owned(),
        kind: TrackKind::Caption,
        order: 1,
        muted: false,
        solo: false,
        volume: 1.0,
        pan: 0.0,
        keyframes: Vec::new(),
        locked: false,
        hidden: false,
        clips: vec![caption.clone()],
    });
    current.validate().expect("caption document");

    current.document.tracks[1].clips[0].material = TimelineClipMaterial::Asset {
        asset_id: Uuid::from_u128(12),
        media_duration_seconds: 5.0,
    };
    assert!(current.validate().is_err());
    current.document.tracks[1].clips[0] = caption;
    current.document.tracks[1].clips[0].text = None;
    assert!(current.validate().is_err());
}

#[test]
fn project_document_validates_clip_and_track_audio_automation() {
    let mut current = project();
    current.document.tracks[0].volume = 0.75;
    current.document.tracks[0].pan = -0.25;
    current.document.tracks[0].keyframes = vec![EditorKeyframe {
        id: Uuid::from_u128(990),
        time: 1.0,
        property: crate::EditorKeyframeProperty::Pan,
        value: 0.5,
        interpolation: crate::EditorKeyframeInterpolation::Linear,
        in_tangent: 0.0,
        out_tangent: 0.0,
    }];
    current.document.tracks[0].clips[0].placement.pan = 0.25;
    current.document.tracks[0].clips[0]
        .keyframes
        .push(EditorKeyframe {
            id: Uuid::from_u128(991),
            time: 1.0,
            property: crate::EditorKeyframeProperty::Pan,
            value: -0.5,
            interpolation: crate::EditorKeyframeInterpolation::Linear,
            in_tangent: 0.0,
            out_tangent: 0.0,
        });
    assert!(current.validate().is_ok());

    current.document.tracks[0].keyframes[0].value = 1.1;
    assert!(current.validate().is_err());
    current.document.tracks[0].keyframes[0].value = 0.5;
    current.document.tracks[0].clips[0]
        .keyframes
        .last_mut()
        .expect("pan keyframe")
        .value = -1.1;
    assert!(current.validate().is_err());
}

#[test]
fn project_source_demos_are_explicit_bounded_unique_inputs() {
    let mut current = project();
    current.document.settings.source_demo_ids = vec![Uuid::from_u128(1), Uuid::from_u128(2)];
    assert!(current.validate().is_ok());

    current.document.settings.source_demo_ids = vec![Uuid::from_u128(1), Uuid::from_u128(1)];
    assert!(current.validate().is_err());

    current.document.settings.source_demo_ids = (1..=13).map(Uuid::from_u128).collect();
    assert!(current.validate().is_err());
}

#[test]
fn media_asset_references_follow_every_timeline_track_material() {
    let mut current = project();
    let asset_id = Uuid::from_u128(800);
    current.document.tracks[0].clips[0].material = TimelineClipMaterial::Asset {
        asset_id,
        media_duration_seconds: 10.0,
    };

    assert!(current.references_media_asset(asset_id));
    assert!(!current.references_media_asset(Uuid::from_u128(801)));
}
