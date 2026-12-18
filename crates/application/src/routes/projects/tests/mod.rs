use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Method, Request, header},
};
use chrono::Utc;
use serde_json::{Value, json};
use tower::ServiceExt as _;
use uuid::Uuid;
use vibe_cs_domain::{
    MediaAsset, MediaMetadataStatus, MediaProxyStatus, ProjectChangeAuthor, ProjectEditOperation,
    ProjectPatch, ProjectPatchScope,
};
use vibe_cs_storage::Storage;

use super::delivery::validate_project_export_request;
use super::types::ProjectExportRequest;
use crate::AppState;
use crate::project_delivery::ProjectDelivery;

mod delete;
mod nested_and_previews;

pub(super) fn dispatcher(storage: Storage) -> (Router, tempfile::TempDir) {
    let directory = tempfile::tempdir().expect("temporary directory");
    let state = AppState::new(storage, directory.path().join("data"));
    (crate::build_dispatcher(state), directory)
}

pub(super) async fn call(
    router: &Router,
    method: Method,
    uri: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let mut request = Request::builder().method(method).uri(uri);
    if body.is_some() {
        request = request.header(header::CONTENT_TYPE, "application/json");
    }
    let response = router
        .clone()
        .oneshot(
            request
                .body(body.map_or_else(Body::empty, |value| Body::from(value.to_string())))
                .expect("request"),
        )
        .await
        .expect("response");
    let status = response.status().as_u16();
    let bytes = to_bytes(response.into_body(), 8 * 1024 * 1024)
        .await
        .expect("body");
    let value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).expect("json body")
    };
    (status, value)
}

pub(super) fn clip_json(id: Uuid, name: &str, start: f64) -> Value {
    json!({
        "id":id,
        "name":name,
        "capture_intent":null,
        "material":{"kind":"asset","asset_id":Uuid::new_v4(),"media_duration_seconds":5.0},
        "placement":{"start":start,"duration":5.0,"source_in":0.0,"source_out":5.0,"speed":1.0,"reverse":false,"frame_hold_source_time":null,"volume":1.0,"pan":0.0,"enabled":true},
        "transform":{"x":0.0,"y":0.0,"scale_x":1.0,"scale_y":1.0,"rotation":0.0,"opacity":1.0},
        "effects":[],
        "transitions":{"video_in":null,"video_out":null,"audio_in":null,"audio_out":null},
        "text":null,
        "metadata":{},
        "group_id":null,
        "link_group_id":null,
        "keyframes":[],
        "speed_segments":[]
    })
}

/// A stored audio row that still says `Ready`; whether the file behind it
/// exists is up to the test.
pub(super) async fn put_ready_audio_asset(storage: &Storage, path: &std::path::Path) -> Uuid {
    let asset_id = Uuid::new_v4();
    storage
        .put_asset(MediaAsset {
            id: asset_id,
            project_id: None,
            path: path.to_string_lossy().into_owned(),
            name: "music.wav".to_owned(),
            kind: "audio".to_owned(),
            duration_seconds: Some(5.0),
            width: None,
            height: None,
            file_size: 4,
            has_audio: true,
            proxy_path: None,
            proxy_status: MediaProxyStatus::NotRequested,
            waveform: None,
            metadata_status: MediaMetadataStatus::Ready,
            markers: Vec::new(),
            created_at: Utc::now(),
        })
        .await
        .expect("asset");
    asset_id
}

/// Creates a project whose story track holds one clip over `asset_id`;
/// the project is left at revision 2.
pub(super) async fn project_with_asset_clip(router: &Router, asset_id: Uuid) -> (String, Uuid) {
    let (_, created) = call(
        router,
        Method::POST,
        "/api/projects",
        Some(json!({"name":"Music","width":1920,"height":1080,"fps":60,"source_demo_ids":[]})),
    )
    .await;
    let project_id = created["id"].as_str().expect("project id").to_owned();
    let story_id = created["document"]["story_track_id"]
        .as_str()
        .expect("story id");
    let clip_id = Uuid::new_v4();
    let mut clip = clip_json(clip_id, "Music", 0.0);
    clip["material"]["asset_id"] = json!(asset_id);
    let (status, _) = call(
        router,
        Method::PATCH,
        &format!("/api/projects/{project_id}"),
        Some(json!({
            "project_id":project_id,
            "base_revision":1,
            "scope":{"kind":"project"},
            "author":{"kind":"human"},
            "reverts_change_group_id":null,
            "summary":"Add music",
            "operations":[{"op":"replace_track_clips","track_id":story_id,"clips":[clip]}]
        })),
    )
    .await;
    assert_eq!(status, 200);
    (project_id, clip_id)
}

#[tokio::test]
async fn project_head_patch_and_revert_use_one_route_family() {
    let storage = Storage::open_in_memory().await.expect("storage");
    let (router, _directory) = dispatcher(storage);
    let (status, created) = call(
        &router,
        Method::POST,
        "/api/projects",
        Some(json!({
            "name":"Unified",
            "width":1920,
            "height":1080,
            "fps":60,
            "source_demo_ids":["00000000-0000-0000-0000-000000000001"]
        })),
    )
    .await;
    assert_eq!(status, 201);
    let project_id = created["id"].as_str().expect("project id");
    assert_eq!(
        created["document"]["settings"]["source_demo_ids"],
        json!(["00000000-0000-0000-0000-000000000001"])
    );

    let (status, patched) = call(
        &router,
        Method::PATCH,
        &format!("/api/projects/{project_id}"),
        Some(json!({
            "project_id": project_id,
            "base_revision": 1,
            "scope": {"kind":"project"},
            "author": {"kind":"human"},
            "reverts_change_group_id": null,
            "summary": "Rename",
            "operations": [{"op":"rename_project","name":"Renamed"}]
        })),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(patched["project"]["name"], "Renamed");
    let group_id = patched["change_group"]["id"]
        .as_str()
        .expect("change group id");

    let (status, reverted) = call(
        &router,
        Method::POST,
        &format!("/api/projects/{project_id}/change-groups/{group_id}/revert"),
        Some(json!({"expected_revision":2})),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(reverted["project"]["name"], "Unified");
    assert_eq!(reverted["project"]["revision"], 3);
}

#[tokio::test]
async fn recording_and_export_confirmation_reject_a_stale_project_revision() {
    let storage = Storage::open_in_memory().await.expect("storage");
    let (router, _directory) = dispatcher(storage);
    let (_, created) = call(
        &router,
        Method::POST,
        "/api/projects",
        Some(json!({"name":"Consent","width":1920,"height":1080,"fps":60,"source_demo_ids":[]})),
    )
    .await;
    let project_id = created["id"].as_str().expect("project id");

    let (recording_status, _) = call(
        &router,
        Method::POST,
        &format!("/api/projects/{project_id}/recording-plan"),
        Some(json!({"expected_revision":2,"clip_ids":[]})),
    )
    .await;
    assert_eq!(recording_status, 409);

    let (export_status, _) = call(
        &router,
        Method::POST,
        &format!("/api/projects/{project_id}/export"),
        Some(json!({"expected_revision":2,"confirm":true,"encoder":"auto","quality":80})),
    )
    .await;
    assert_eq!(export_status, 409);
}

#[tokio::test]
async fn an_empty_sequence_is_not_ready_to_deliver() {
    let storage = Storage::open_in_memory().await.expect("storage");
    let (router, _directory) = dispatcher(storage);
    let (_, created) = call(
        &router,
        Method::POST,
        "/api/projects",
        Some(json!({"name":"Empty","width":1920,"height":1080,"fps":60,"source_demo_ids":[]})),
    )
    .await;
    let project_id = created["id"].as_str().expect("project id");
    let (_, gate) = call(
        &router,
        Method::GET,
        &format!("/api/projects/{project_id}/delivery-gate"),
        None,
    )
    .await;
    assert_eq!(gate["ready"], false);
    assert_eq!(gate["blockers"], json!([]));
}

#[tokio::test]
async fn text_only_delivery_and_render_preparation_share_enabled_content_readiness() {
    let storage = Storage::open_in_memory().await.expect("storage");
    let (router, _directory) = dispatcher(storage.clone());
    let (project_id, clip_id) = project_with_asset_clip(&router, Uuid::new_v4()).await;
    let project_id = Uuid::parse_str(&project_id).unwrap();
    let mut project = storage.get_project(project_id).await.unwrap().unwrap();
    let mut title = clip_json(clip_id, "Title", 0.0);
    title["material"] = json!({"kind":"planned"});
    title["text"] = json!({
        "content":"Only a title", "font_family":"Arial", "font_asset_id":null,
        "font_size":36.0, "color":"#ffffff", "background":null, "align":"center"
    });
    let title: vibe_cs_domain::TimelineClip = serde_json::from_value(title).unwrap();
    let mut disabled = title.clone();
    disabled.placement.enabled = false;

    for (clips, ready) in [
        (vec![title], true),
        (vec![disabled], false),
        (vec![], false),
    ] {
        (project, _) = storage
            .apply_project_patch(
                ProjectPatch {
                    project_id,
                    base_revision: project.revision,
                    scope: ProjectPatchScope::Project,
                    author: ProjectChangeAuthor::Human,
                    reverts_change_group_id: None,
                    summary: "Set title content".to_owned(),
                    operations: vec![ProjectEditOperation::ReplaceTrackClips {
                        track_id: project.document.story_track_id,
                        clips,
                    }],
                },
                Uuid::new_v4(),
                Utc::now(),
            )
            .await
            .unwrap();
        let (status, gate) = call(
            &router,
            Method::GET,
            &format!("/api/projects/{project_id}/delivery-gate"),
            None,
        )
        .await;
        assert_eq!(status, 200);
        assert_eq!(gate["ready"], ready);
        assert_eq!(gate["blockers"], json!([]));
        assert_eq!(
            ProjectDelivery::resolve(&storage, project.clone())
                .await
                .unwrap()
                .into_render("project_delivery_gate_failed")
                .is_ok(),
            ready
        );
    }
}

#[tokio::test]
async fn an_imported_asset_whose_file_exists_is_ready_to_deliver() {
    let storage = Storage::open_in_memory().await.expect("storage");
    let media = tempfile::tempdir().expect("media directory");
    let path = media.path().join("music.wav");
    std::fs::write(&path, b"RIFF").expect("fixture");
    let asset_id = put_ready_audio_asset(&storage, &path).await;
    let (router, _directory) = dispatcher(storage);
    let (project_id, _) = project_with_asset_clip(&router, asset_id).await;

    let (_, gate) = call(
        &router,
        Method::GET,
        &format!("/api/projects/{project_id}/delivery-gate"),
        None,
    )
    .await;
    assert_eq!(gate["ready"], true);
    assert_eq!(gate["blockers"], json!([]));
}

/// The media panel reads availability from the file system, not from the
/// stored status: a row that still says `Ready` after its file was
/// deleted shows 「不可用」. The gate and the export route must agree.
#[tokio::test]
async fn an_imported_asset_whose_file_is_missing_blocks_delivery_and_export() {
    let storage = Storage::open_in_memory().await.expect("storage");
    let media = tempfile::tempdir().expect("media directory");
    let asset_id = put_ready_audio_asset(&storage, &media.path().join("music.wav")).await;
    let (router, _directory) = dispatcher(storage);
    let (project_id, clip_id) = project_with_asset_clip(&router, asset_id).await;

    let (_, gate) = call(
        &router,
        Method::GET,
        &format!("/api/projects/{project_id}/delivery-gate"),
        None,
    )
    .await;
    assert_eq!(gate["ready"], false);
    assert_eq!(
        gate["blockers"],
        json!([{"clip_id":clip_id,"state":"stale"}])
    );

    let (status, body) = call(
        &router,
        Method::POST,
        &format!("/api/projects/{project_id}/export"),
        Some(json!({"expected_revision":2,"confirm":true,"encoder":"auto","quality":80})),
    )
    .await;
    assert_eq!(status, 412);
    assert_eq!(body["code"], "project_delivery_gate_failed");
}

#[test]
fn export_settings_are_validated_before_a_job_is_created() {
    let valid = ProjectExportRequest {
        expected_revision: 1,
        confirm: true,
        encoder: "auto".to_owned(),
        quality: 80,
        range_start_seconds: Some(1.0),
        range_end_seconds: Some(5.0),
    };
    assert!(validate_project_export_request(&valid, 10.0).is_ok());

    assert!(
        validate_project_export_request(
            &ProjectExportRequest {
                quality: 0,
                ..valid.clone()
            },
            10.0,
        )
        .is_err()
    );
    assert!(
        validate_project_export_request(
            &ProjectExportRequest {
                encoder: "unknown".to_owned(),
                ..valid.clone()
            },
            10.0,
        )
        .is_err()
    );
    assert!(
        validate_project_export_request(
            &ProjectExportRequest {
                range_start_seconds: Some(8.0),
                range_end_seconds: Some(12.0),
                ..valid
            },
            10.0,
        )
        .is_err()
    );
}

#[tokio::test]
async fn project_export_chains_can_be_listed_and_cancelled() {
    let storage = Storage::open_in_memory().await.expect("storage");
    let (router, _directory) = dispatcher(storage.clone());
    let (_, created) = call(
        &router,
        Method::POST,
        "/api/projects",
        Some(json!({"name":"Chained","width":1920,"height":1080,"fps":60,"source_demo_ids":[]})),
    )
    .await;
    let project_id = Uuid::parse_str(created["id"].as_str().unwrap()).unwrap();
    let recording_job_id = Uuid::new_v4();
    let now = Utc::now();
    storage
        .put_pending_export_chain(vibe_cs_domain::PendingExportChain {
            recording_job_id,
            project_id,
            base_revision: 1,
            encoder: "auto".to_owned(),
            quality: 80,
            range_start_seconds: None,
            range_end_seconds: None,
            status: vibe_cs_domain::PendingExportChainStatus::WaitingForRecording,
            export_job_id: None,
            error: None,
            created_at: now,
            updated_at: now,
        })
        .await
        .expect("store chain");

    let (status, listed) = call(
        &router,
        Method::GET,
        &format!("/api/projects/{project_id}/export-chains"),
        None,
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(listed.as_array().unwrap().len(), 1);
    assert_eq!(listed[0]["status"], "waiting_for_recording");

    let (status, cancelled) = call(
        &router,
        Method::DELETE,
        &format!("/api/projects/{project_id}/export-chains/{recording_job_id}"),
        None,
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(cancelled["status"], "cancelled");

    // Cancelling an already-terminal chain returns 409 conflict.
    let (status, _) = call(
        &router,
        Method::DELETE,
        &format!("/api/projects/{project_id}/export-chains/{recording_job_id}"),
        None,
    )
    .await;
    assert_eq!(status, 409);
}
