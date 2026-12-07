use chrono::DateTime;
use vibe_cs_domain::{
    EditingDocument, EditingDocumentSettings, EditorMarker, EditorMarkerKind, MediaAsset,
    MediaMetadataStatus, MediaProxyStatus, TimelineClip, TimelineClipMaterial,
    TimelineClipTransitions, TimelinePlacement, TimelineTrack, Transform,
};

use super::{alignment::audio_alignment_offset, tracks::switch_clip_at, *};

fn asset(project_id: Uuid, id: Uuid, name: &str, marker_time: f64) -> MediaAsset {
    MediaAsset {
        id,
        project_id: Some(project_id),
        path: format!("C:/media/{id}.mp4"),
        name: name.to_owned(),
        kind: "video".to_owned(),
        duration_seconds: Some(10.0),
        width: Some(1920),
        height: Some(1080),
        file_size: 1,
        has_audio: true,
        proxy_path: None,
        proxy_status: MediaProxyStatus::NotRequested,
        waveform: None,
        metadata_status: MediaMetadataStatus::Ready,
        markers: vec![EditorMarker {
            id: Uuid::new_v4(),
            time: marker_time,
            duration: 0.0,
            label: "Clap".to_owned(),
            color: "#00AAFF".to_owned(),
            kind: EditorMarkerKind::Comment,
            comment: String::new(),
        }],
        created_at: DateTime::UNIX_EPOCH,
    }
}

#[test]
fn audio_sync_recovers_positive_and_negative_offsets() {
    let mut reference = vec![0.0_f32; 500];
    reference[100] = 1.0;
    reference[240] = 0.7;
    let mut delayed = vec![0.0_f32; 500];
    delayed[150] = 1.0;
    delayed[290] = 0.7;
    assert!((audio_alignment_offset(&reference, &delayed, 100).expect("delay") + 0.5).abs() < 1e-6);
    assert!((audio_alignment_offset(&delayed, &reference, 100).expect("lead") - 0.5).abs() < 1e-6);
}

#[test]
fn switching_splits_source_truth_and_changes_only_the_new_segment() {
    let clip = TimelineClip {
        id: Uuid::from_u128(1),
        name: "Angle 1".to_owned(),
        capture_intent: None,
        material: TimelineClipMaterial::Asset {
            asset_id: Uuid::from_u128(2),
            media_duration_seconds: 10.0,
        },
        placement: TimelinePlacement {
            start: 0.0,
            duration: 10.0,
            source_in: 0.0,
            source_out: 10.0,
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
        metadata: serde_json::json!({"multicam":{"group_id":Uuid::from_u128(3),"angle":1,"angle_name":"One","sync_method":"marker","switch_audio":true}}),
        group_id: None,
        link_group_id: None,
        keyframes: Vec::new(),
        speed_segments: Vec::new(),
    };
    let switched = switch_clip_at(&clip, 4.0, false, 60);
    assert_eq!(switched.len(), 2);
    assert_eq!(
        (
            switched[0].placement.source_out,
            switched[1].placement.source_in
        ),
        (4.0, 4.0)
    );
    assert!(switched[0].placement.enabled);
    assert!(!switched[1].placement.enabled);
}

#[tokio::test]
async fn marker_sync_and_live_switch_commit_one_project_change_each() {
    let storage = vibe_cs_storage::Storage::open_in_memory()
        .await
        .expect("storage");
    let data = tempfile::tempdir().expect("data");
    let project_id = Uuid::new_v4();
    let story_id = Uuid::new_v4();
    storage
        .create_project(Project {
            id: project_id,
            name: "Multicam".to_owned(),
            revision: 1,
            document: EditingDocument {
                width: 1920,
                height: 1080,
                fps: 60,
                duration_seconds: 0.0,
                story_track_id: story_id,
                tracks: vec![TimelineTrack {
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
                }],
                markers: Vec::new(),
                settings: EditingDocumentSettings::default(),
            },
            created_at: DateTime::UNIX_EPOCH,
            updated_at: DateTime::UNIX_EPOCH,
        })
        .await
        .expect("project");
    let first_id = Uuid::new_v4();
    let second_id = Uuid::new_v4();
    storage
        .put_asset(asset(project_id, first_id, "One", 2.0))
        .await
        .expect("first");
    storage
        .put_asset(asset(project_id, second_id, "Two", 3.0))
        .await
        .expect("second");
    let state = AppState::new(storage, data.path().to_path_buf());

    let created = create_multicam(
        State(state.clone()),
        Path(project_id),
        ApiJson(CreateMulticamRequest {
            base_revision: 1,
            asset_ids: vec![first_id, second_id],
            sync_method: MulticamSyncMethod::Marker,
            marker_label: Some("Clap".to_owned()),
            switch_audio: false,
        }),
    )
    .await
    .expect("create multicam")
    .0;
    assert_eq!(created.project.revision, 2);
    assert_eq!(created.project.document.tracks.len(), 3);
    assert!(
        (created.project.document.tracks[1].clips[0]
            .placement
            .source_in
            - 1.0)
            .abs()
            < f64::EPSILON
    );
    assert!(
        !created.project.document.tracks[1].clips[0]
            .placement
            .enabled
    );
    assert_eq!(created.project.document.tracks[2].kind, TrackKind::Audio);

    let switched = switch_multicam_angle(
        State(state),
        Path(project_id),
        ApiJson(SwitchMulticamAngleRequest {
            base_revision: 2,
            group_id: created.group_id,
            angle: 2,
            timeline_time: 4.0,
        }),
    )
    .await
    .expect("switch angle")
    .0;
    assert_eq!(switched.project.revision, 3);
    let story = &switched.project.document.tracks[0];
    let angle_two = &switched.project.document.tracks[1];
    assert_eq!(story.clips.len(), 2);
    assert!(!story.clips[1].placement.enabled);
    assert_eq!(angle_two.clips.len(), 2);
    assert!(angle_two.clips[1].placement.enabled);
    assert_eq!(switched.project.document.tracks[2].clips.len(), 1);
}
