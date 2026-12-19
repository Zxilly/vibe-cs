mod delete_tests;

use chrono::{DateTime, Utc};
use uuid::Uuid;
use vibe_cs_domain::{
    DomainError, EditingDocument, Project, ProjectChangeAuthor, ProjectChangeGroup,
    ProjectChangeGroupStatus, ProjectEditOperation, ProjectPatch, ProjectPatchScope, TimelineClip,
    TimelineClipMaterial, TimelineClipTransitions, TimelinePlacement, TimelineTrack, TrackKind,
    Transform,
};

use crate::{Storage, StorageError};

pub(super) fn project() -> Project {
    let project_id = Uuid::from_u128(100);
    let story_track_id = Uuid::from_u128(101);
    Project {
        id: project_id,
        name: "Unified project".to_owned(),
        revision: 1,
        document: EditingDocument {
            width: 1920,
            height: 1080,
            fps: 60,
            duration_seconds: 5.0,
            story_track_id,
            tracks: vec![TimelineTrack {
                id: story_track_id,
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
                    id: Uuid::from_u128(102),
                    name: "Imported clip".to_owned(),
                    capture_intent: None,
                    material: TimelineClipMaterial::Asset {
                        asset_id: Uuid::from_u128(103),
                        media_duration_seconds: 10.0,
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
        created_at: DateTime::UNIX_EPOCH,
        updated_at: DateTime::UNIX_EPOCH,
    }
}

#[tokio::test]
async fn project_patch_and_revert_share_one_revisioned_head() {
    let storage = Storage::open_in_memory().await.expect("storage");
    let created = storage.create_project(project()).await.expect("create");
    let group_id = Uuid::from_u128(110);
    let (updated, group) = storage
        .apply_project_patch(
            ProjectPatch {
                project_id: created.id,
                base_revision: 1,
                scope: ProjectPatchScope::Project,
                author: ProjectChangeAuthor::Human,
                reverts_change_group_id: None,
                summary: "Rename project".to_owned(),
                operations: vec![ProjectEditOperation::RenameProject {
                    name: "Renamed".to_owned(),
                }],
            },
            group_id,
            DateTime::UNIX_EPOCH + chrono::Duration::seconds(1),
        )
        .await
        .expect("patch");
    assert_eq!(updated.revision, 2);
    assert_eq!(updated.name, "Renamed");
    assert_eq!(group.status, ProjectChangeGroupStatus::Completed);

    let (reverted, inverse) = storage
        .revert_project_change_group(
            created.id,
            group_id,
            2,
            ProjectChangeAuthor::Human,
            Uuid::from_u128(111),
            DateTime::UNIX_EPOCH + chrono::Duration::seconds(2),
        )
        .await
        .expect("revert");
    assert_eq!(reverted.revision, 3);
    assert_eq!(reverted.name, "Unified project");
    assert_eq!(inverse.reverts_change_group_id, Some(group_id));
}

#[tokio::test]
async fn selective_revert_preserves_later_markers_and_redoes_the_agent_edit() {
    let storage = Storage::open_in_memory().await.expect("storage");
    let original = storage.create_project(project()).await.expect("create");
    let mut edited_clips = original.document.tracks[0].clips.clone();
    edited_clips[0].name = "Agent opening".to_owned();
    let (edited, agent_group) = apply_revert_test_edit(
        &storage,
        &original,
        ProjectEditOperation::ReplaceTrackClips {
            track_id: original.document.story_track_id,
            clips: edited_clips.clone(),
        },
    )
    .await;
    let markers = vec![vibe_cs_domain::EditorMarker {
        id: Uuid::new_v4(),
        time: 1.0,
        duration: 0.0,
        label: "Keep my marker".to_owned(),
        color: "#FFFFFF".to_owned(),
        kind: vibe_cs_domain::EditorMarkerKind::Comment,
        comment: String::new(),
    }];
    let (marked, _) = apply_revert_test_edit(
        &storage,
        &edited,
        ProjectEditOperation::ReplaceMarkers {
            markers: markers.clone(),
        },
    )
    .await;
    let (reverted, inverse) = storage
        .revert_project_change_group(
            original.id,
            agent_group.id,
            marked.revision,
            ProjectChangeAuthor::Human,
            Uuid::new_v4(),
            Utc::now(),
        )
        .await
        .expect("safe targeted undo");
    assert_eq!(
        reverted.document.tracks[0].clips,
        original.document.tracks[0].clips
    );
    assert_eq!(reverted.document.markers, markers);
    let (redone, _) = storage
        .revert_project_change_group(
            original.id,
            inverse.id,
            reverted.revision,
            ProjectChangeAuthor::Human,
            Uuid::new_v4(),
            Utc::now(),
        )
        .await
        .expect("redo");
    assert_eq!(redone.document.tracks[0].clips, edited_clips);
    assert_eq!(redone.document.markers, markers);
}

#[tokio::test]
async fn selective_revert_rejects_overwriting_later_story_edits_without_a_write() {
    let storage = Storage::open_in_memory().await.expect("storage");
    let original = storage.create_project(project()).await.expect("create");
    let mut edited_clips = original.document.tracks[0].clips.clone();
    edited_clips[0].name = "Agent opening".to_owned();
    let (edited, agent_group) = apply_revert_test_edit(
        &storage,
        &original,
        ProjectEditOperation::ReplaceTrackClips {
            track_id: original.document.story_track_id,
            clips: edited_clips,
        },
    )
    .await;
    let mut later_clip = edited.document.tracks[0].clips[0].clone();
    later_clip.placement.volume = 0.5;
    let (later, _) = apply_revert_test_edit(
        &storage,
        &edited,
        ProjectEditOperation::ReplaceClip {
            clip_id: later_clip.id,
            clip: Box::new(later_clip),
        },
    )
    .await;
    let result = storage
        .revert_project_change_group(
            original.id,
            agent_group.id,
            later.revision,
            ProjectChangeAuthor::Human,
            Uuid::new_v4(),
            Utc::now(),
        )
        .await;
    assert!(matches!(
        result,
        Err(StorageError::Domain(DomainError::Conflict(_)))
    ));
    assert_eq!(
        storage.get_project(original.id).await.expect("read"),
        Some(later)
    );
    assert_eq!(
        storage
            .list_project_change_groups(original.id, 100)
            .await
            .expect("history")
            .len(),
        2
    );
}

async fn apply_revert_test_edit(
    storage: &Storage,
    current: &Project,
    operation: ProjectEditOperation,
) -> (Project, ProjectChangeGroup) {
    storage
        .apply_project_patch(
            ProjectPatch {
                project_id: current.id,
                base_revision: current.revision,
                scope: ProjectPatchScope::Project,
                author: ProjectChangeAuthor::Human,
                reverts_change_group_id: None,
                summary: "Review edit".to_owned(),
                operations: vec![operation],
            },
            Uuid::new_v4(),
            Utc::now(),
        )
        .await
        .expect("edit")
}
