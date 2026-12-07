use std::path::PathBuf;

use axum::{
    extract::{Path, State},
    http::StatusCode,
};
use chrono::Utc;
use tempfile::TempDir;
use tokio::fs;
use uuid::Uuid;
use vibe_cs_domain::RecordedClip;

use crate::{ApiError, ApiJson, AppState};

use super::{
    EXPORTS_DIRECTORY, RECORDINGS_DIRECTORY,
    cleanup::CleanupMissingRequest,
    filesystem::{
        ManagedRoots, delete_managed_file_with_rollback, inspect_output_path,
        move_file_without_overwrite, validate_output_file_name,
    },
    load_output,
    mutations::{
        BatchDeleteRequest, DeleteOutputQuery, RenameOutputRequest, delete_stored_output,
        rename_output,
    },
    persist_output,
    types::{OutputKind, OutputListQuery},
};

#[test]
fn output_requests_reject_fields_outside_the_current_contract() {
    assert!(
        serde_json::from_value::<RenameOutputRequest>(serde_json::json!({
            "file_name": "renamed.mp4",
            "unexpected": true
        }))
        .is_err()
    );
    assert!(
        serde_json::from_value::<OutputListQuery>(serde_json::json!({
            "page": 1,
            "unexpected": true
        }))
        .is_err()
    );
    assert!(
        serde_json::from_value::<DeleteOutputQuery>(serde_json::json!({
            "delete_file": true,
            "unexpected": true
        }))
        .is_err()
    );
    assert!(serde_json::from_value::<DeleteOutputQuery>(serde_json::json!({})).is_err());
    assert!(
        serde_json::from_value::<BatchDeleteRequest>(serde_json::json!({
            "items": [],
            "delete_files": false,
            "unexpected": true
        }))
        .is_err()
    );
    assert!(
        serde_json::from_value::<BatchDeleteRequest>(serde_json::json!({
            "items": []
        }))
        .is_err()
    );
    assert!(
        serde_json::from_value::<CleanupMissingRequest>(serde_json::json!({
            "kind": null,
            "unexpected": true
        }))
        .is_err()
    );
}

#[test]
fn output_file_names_reject_escape_and_reserved_names() {
    for unsafe_name in [
        "../round.mp4",
        "folder/round.mp4",
        r"folder\round.mp4",
        "CON.mp4",
        "round.mp4.",
        "round?.mp4",
    ] {
        assert!(
            validate_output_file_name(unsafe_name).is_err(),
            "{unsafe_name}"
        );
    }
    assert!(validate_output_file_name("round-12 ace.mp4").is_ok());
}

#[tokio::test]
async fn managed_rename_updates_file_and_record() {
    let fixture = Fixture::new().await;
    let clip = fixture.recorded_clip("opening.mp4").await;
    let roots = ManagedRoots::discover(fixture.root.path())
        .await
        .expect("managed roots");
    let mut output = load_output(&fixture.state, OutputKind::Recording, clip.id)
        .await
        .expect("load output");
    let source = inspect_output_path(output.path(), &roots)
        .await
        .canonical_path
        .expect("source path");
    let destination = source.parent().expect("parent").join("renamed.mp4");
    move_file_without_overwrite(&source, &destination)
        .await
        .expect("rename file");
    output.set_path(destination.to_string_lossy().into_owned());
    persist_output(&fixture.state, output)
        .await
        .expect("persist rename");

    assert!(!source.exists());
    assert_eq!(
        std::fs::read(&destination).expect("renamed bytes"),
        b"video"
    );
    let stored = fixture
        .state
        .storage
        .get_recorded_clip(clip.id)
        .await
        .expect("storage")
        .expect("stored clip");
    assert_eq!(PathBuf::from(stored.path), destination);
}

#[tokio::test]
async fn physical_delete_preserves_external_files_and_removes_their_records() {
    let fixture = Fixture::new().await;
    let external = fixture.root.path().join("external.mp4");
    fs::write(&external, b"source")
        .await
        .expect("external file");
    let clip = fixture
        .put_clip(external.to_string_lossy().into_owned(), "External")
        .await;

    let result = delete_stored_output(&fixture.state, OutputKind::Recording, clip.id, true)
        .await
        .expect("delete record");

    assert_eq!(result.file_action, "external_file_preserved");
    assert!(external.exists());
    assert!(
        fixture
            .state
            .storage
            .get_recorded_clip(clip.id)
            .await
            .expect("storage")
            .is_none()
    );
}

#[tokio::test]
async fn physical_delete_removes_only_a_managed_regular_file() {
    let fixture = Fixture::new().await;
    let clip = fixture.recorded_clip("managed.mp4").await;
    let path = PathBuf::from(&clip.path);

    let result = delete_stored_output(&fixture.state, OutputKind::Recording, clip.id, true)
        .await
        .expect("delete managed output");

    assert!(result.file_deleted);
    assert_eq!(result.file_action, "managed_file_deleted");
    assert!(!path.exists());
    assert!(
        fixture
            .state
            .storage
            .get_recorded_clip(clip.id)
            .await
            .expect("storage")
            .is_none()
    );
}

#[tokio::test]
async fn rename_refuses_overwrite_and_preserves_both_files() {
    let fixture = Fixture::new().await;
    let clip = fixture.recorded_clip("source.mp4").await;
    let source = PathBuf::from(&clip.path);
    let destination = source.parent().expect("parent").join("existing.mp4");
    fs::write(&destination, b"existing")
        .await
        .expect("existing file");

    assert!(
        move_file_without_overwrite(&source, &destination)
            .await
            .is_err()
    );
    assert_eq!(std::fs::read(source).expect("source bytes"), b"video");
    assert_eq!(
        std::fs::read(destination).expect("destination bytes"),
        b"existing"
    );
}

#[tokio::test]
async fn managed_delete_restores_the_file_when_record_deletion_fails() {
    let fixture = Fixture::new().await;
    let clip = fixture.recorded_clip("rollback.mp4").await;
    let source = PathBuf::from(&clip.path);
    let roots = ManagedRoots::discover(fixture.root.path())
        .await
        .expect("managed roots");

    let result = delete_managed_file_with_rollback(&fixture.state, &roots, &source, || async {
        Err(ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "injected",
            "failure",
        ))
    })
    .await;

    assert!(result.is_err());
    assert_eq!(std::fs::read(&source).expect("restored bytes"), b"video");
    assert!(
        fixture
            .state
            .storage
            .get_recorded_clip(clip.id)
            .await
            .expect("storage")
            .is_some()
    );
}

#[tokio::test]
async fn concurrent_rename_and_delete_cannot_resurrect_an_output() {
    let fixture = Fixture::new().await;
    let clip = fixture.recorded_clip("concurrent.mp4").await;
    let source = PathBuf::from(&clip.path);
    let renamed = source.parent().expect("parent").join("renamed.mp4");
    let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(3));

    let rename_state = fixture.state.clone();
    let rename_barrier = barrier.clone();
    let rename_id = clip.id;
    let rename = tokio::spawn(async move {
        rename_barrier.wait().await;
        rename_output(
            State(rename_state),
            Path(("recording".to_owned(), rename_id.to_string())),
            ApiJson(RenameOutputRequest {
                file_name: "renamed.mp4".to_owned(),
            }),
        )
        .await
    });

    let delete_state = fixture.state.clone();
    let delete_barrier = barrier.clone();
    let delete_id = clip.id;
    let delete = tokio::spawn(async move {
        delete_barrier.wait().await;
        delete_stored_output(&delete_state, OutputKind::Recording, delete_id, true).await
    });

    barrier.wait().await;
    let _rename_result = rename.await.expect("rename task");
    delete.await.expect("delete task").expect("delete output");

    assert!(
        fixture
            .state
            .storage
            .get_recorded_clip(clip.id)
            .await
            .expect("storage")
            .is_none()
    );
    assert!(!source.exists());
    assert!(!renamed.exists());
}

pub(super) struct Fixture {
    pub(super) root: TempDir,
    pub(super) state: AppState,
}

impl Fixture {
    pub(super) async fn new() -> Self {
        let root = tempfile::tempdir().expect("temporary directory");
        fs::create_dir_all(root.path().join(RECORDINGS_DIRECTORY))
            .await
            .expect("recordings directory");
        fs::create_dir_all(root.path().join(EXPORTS_DIRECTORY))
            .await
            .expect("exports directory");
        let storage = vibe_cs_storage::Storage::open_in_memory()
            .await
            .expect("storage");
        let state = AppState::new(storage, root.path().to_path_buf());
        Self { root, state }
    }

    pub(super) async fn recorded_clip(&self, file_name: &str) -> RecordedClip {
        let path = self.root.path().join(RECORDINGS_DIRECTORY).join(file_name);
        fs::write(&path, b"video").await.expect("recorded file");
        self.put_clip(path.to_string_lossy().into_owned(), "Opening")
            .await
    }

    pub(super) async fn put_clip(&self, path: String, title: &str) -> RecordedClip {
        let clip = RecordedClip {
            id: Uuid::new_v4(),
            path,
            title: title.to_owned(),
            duration_seconds: 5.0,
            demo_id: None,
            player_name: None,
            category: "highlight".to_owned(),
            tags: Vec::new(),
            metadata: serde_json::Value::Null,
            created_at: Utc::now(),
        };
        self.state
            .storage
            .put_recorded_clip(clip.clone())
            .await
            .expect("put clip");
        clip
    }

    pub(super) async fn project(&self) -> Uuid {
        let now = Utc::now();
        let id = Uuid::new_v4();
        let track_id = Uuid::new_v4();
        self.state
            .storage
            .create_project(vibe_cs_domain::Project {
                id,
                name: "Output owner".to_owned(),
                revision: 1,
                document: vibe_cs_domain::EditingDocument {
                    width: 1920,
                    height: 1080,
                    fps: 60,
                    duration_seconds: 0.0,
                    story_track_id: track_id,
                    tracks: vec![vibe_cs_domain::TimelineTrack {
                        id: track_id,
                        name: "Story".to_owned(),
                        kind: vibe_cs_domain::TrackKind::Video,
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
                    settings: vibe_cs_domain::EditingDocumentSettings::default(),
                },
                created_at: now,
                updated_at: now,
            })
            .await
            .expect("output Project");
        id
    }
}
