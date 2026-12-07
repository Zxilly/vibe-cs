use axum::http::Method;
use chrono::Utc;
use serde_json::{Value, json};
use uuid::Uuid;
use vibe_cs_domain::{
    ExportJob, JobStatus, ProjectChangeAuthor, ProjectEditOperation, ProjectPatch,
    ProjectPatchScope, TimelineClipMaterial,
};
use vibe_cs_storage::{ExportJobRecord, Storage};

use crate::project_delivery::ProjectDelivery;

use super::{call, clip_json, dispatcher, project_with_asset_clip, put_ready_audio_asset};

#[tokio::test]
async fn consecutive_story_clips_become_one_atomic_nested_project_and_parent_clip() {
    let storage = Storage::open_in_memory().await.expect("storage");
    let media = tempfile::tempdir().unwrap();
    let path = media.path().join("ready.wav");
    std::fs::write(&path, b"RIFF").unwrap();
    let asset_id = put_ready_audio_asset(&storage, &path).await;
    let mut keep = clip_json(Uuid::new_v4(), "Keep", 0.0);
    keep["material"]["asset_id"] = json!(asset_id);
    let (router, _directory) = dispatcher(storage);
    let (_, created) = call(
        &router,
        Method::POST,
        "/api/projects",
        Some(json!({"name":"Parent","width":1920,"height":1080,"fps":60,"source_demo_ids":[]})),
    )
    .await;
    let project_id = created["id"].as_str().expect("project id");
    let story_id = created["document"]["story_track_id"]
        .as_str()
        .expect("story id");
    let first = Uuid::new_v4();
    let second = Uuid::new_v4();
    let (status, patched) = call(
        &router,
        Method::PATCH,
        &format!("/api/projects/{project_id}"),
        Some(json!({
            "project_id":project_id,
            "base_revision":1,
            "scope":{"kind":"project"},
            "author":{"kind":"human"},
            "reverts_change_group_id":null,
            "summary":"Add clips",
            "operations":[{"op":"replace_track_clips","track_id":story_id,"clips":[clip_json(first,"A",0.0),clip_json(second,"B",5.0)]}]
        })),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(patched["project"]["revision"], 2);

    let (status, nested) = call(
        &router,
        Method::POST,
        &format!("/api/projects/{project_id}/nested-sequences"),
        Some(json!({"base_revision":2,"name":"Action core","clip_ids":[first,second]})),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(nested["parent_project"]["revision"], 3);
    assert_eq!(nested["nested_project"]["revision"], 1);
    assert_eq!(
        nested["nested_project"]["document"]["duration_seconds"],
        10.0
    );
    assert_eq!(
        nested["nested_project"]["document"]["tracks"][0]["clips"]
            .as_array()
            .expect("child clips")
            .len(),
        2
    );
    assert_eq!(
        nested["parent_project"]["document"]["tracks"][0]["clips"]
            .as_array()
            .expect("parent clips")
            .len(),
        1
    );
    assert_eq!(
        nested["parent_project"]["document"]["tracks"][0]["clips"][0]["material"]["kind"],
        "sequence"
    );
    assert_eq!(nested["preview_job_id"], Value::Null);
    let nested_id = nested["nested_project"]["id"].as_str().expect("nested id");
    assert_eq!(
        nested["parent_project"]["document"]["tracks"][0]["clips"][0]["material"]["project_id"],
        nested_id
    );

    let (_, media) = call(
        &router,
        Method::GET,
        &format!("/api/projects/{project_id}/nested-sequences"),
        None,
    )
    .await;
    assert_eq!(media[0]["status"], "missing");
    let (_, gate) = call(
        &router,
        Method::GET,
        &format!("/api/projects/{project_id}/delivery-gate"),
        None,
    )
    .await;
    assert_eq!(gate["ready"], false);
    assert_eq!(gate["blockers"][0]["state"], "stale");
    let (_, projects) = call(&router, Method::GET, "/api/projects", None).await;
    assert_eq!(projects.as_array().expect("projects").len(), 2);

    let mut disabled_nested = nested["parent_project"]["document"]["tracks"][0]["clips"][0].clone();
    disabled_nested["placement"]["enabled"] = json!(false);
    disabled_nested["placement"]["start"] = json!(5.0);
    let (status, _) = call(
        &router,
        Method::PATCH,
        &format!("/api/projects/{project_id}"),
        Some(json!({
            "project_id":project_id,
            "base_revision":3,
            "scope":{"kind":"project"},
            "author":{"kind":"human"},
            "reverts_change_group_id":null,
            "summary":"Disable unfinished nested sequence",
            "operations":[{"op":"replace_track_clips","track_id":story_id,"clips":[keep,disabled_nested]}]
        })),
    )
    .await;
    assert_eq!(status, 200);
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

#[tokio::test]
async fn nested_readiness_and_render_input_choose_the_same_existing_preview() {
    let storage = Storage::open_in_memory().await.unwrap();
    let (router, directory) = dispatcher(storage.clone());
    let (nested_id, _) = project_with_asset_clip(&router, Uuid::new_v4()).await;
    let (parent_id, clip_id) = project_with_asset_clip(&router, Uuid::new_v4()).await;
    let nested_id = Uuid::parse_str(&nested_id).unwrap();
    let parent_id = Uuid::parse_str(&parent_id).unwrap();
    let parent = storage.get_project(parent_id).await.unwrap().unwrap();
    let mut clip = parent.document.tracks[0].clips[0].clone();
    clip.material = TimelineClipMaterial::Sequence {
        project_id: nested_id,
        project_revision: 2,
        media_duration_seconds: 5.0,
    };
    let (parent, _) = storage
        .apply_project_patch(
            ProjectPatch {
                project_id: parent_id,
                base_revision: parent.revision,
                scope: ProjectPatchScope::Project,
                author: ProjectChangeAuthor::Human,
                reverts_change_group_id: None,
                summary: "Use nested preview".to_owned(),
                operations: vec![ProjectEditOperation::ReplaceClip {
                    clip_id,
                    clip: Box::new(clip),
                }],
            },
            Uuid::new_v4(),
            Utc::now(),
        )
        .await
        .unwrap();
    let path = directory.path().join("completed.mp4");
    std::fs::write(&path, b"preview").unwrap();
    let now = Utc::now();
    let complete_id = Uuid::new_v4();
    for (id, status, updated_at) in [
        (complete_id, JobStatus::Completed, now),
        (
            Uuid::new_v4(),
            JobStatus::Failed,
            now + chrono::Duration::seconds(1),
        ),
    ] {
        storage
            .put_export_job(ExportJobRecord {
                kind: "project_preview".to_owned(),
                job: ExportJob {
                    id,
                    project_id: nested_id,
                    project_revision: 2,
                    range_start_seconds: 0.0,
                    range_end_seconds: 5.0,
                    status,
                    progress: 1.0,
                    output_path: path.to_string_lossy().into_owned(),
                    error: None,
                    error_code: None,
                    created_at: now,
                    updated_at,
                },
            })
            .await
            .unwrap();
    }
    let (_, media) = call(
        &router,
        Method::GET,
        &format!("/api/projects/{parent_id}/nested-sequences"),
        None,
    )
    .await;
    assert_eq!(media[0]["status"], "ready");
    assert_eq!(media[0]["preview_job_id"], complete_id.to_string());
    let (_, gate) = call(
        &router,
        Method::GET,
        &format!("/api/projects/{parent_id}/delivery-gate"),
        None,
    )
    .await;
    assert_eq!(gate["ready"], true);
    let (_, sources) = ProjectDelivery::resolve(&storage, parent.clone())
        .await
        .unwrap()
        .into_render("test")
        .unwrap()
        .into_parts();
    assert_eq!(sources[&nested_id].path, path);
    std::fs::remove_file(&path).unwrap();
    let (_, gate) = call(
        &router,
        Method::GET,
        &format!("/api/projects/{parent_id}/delivery-gate"),
        None,
    )
    .await;
    assert_eq!(gate["ready"], false);
    assert!(
        ProjectDelivery::resolve(&storage, parent)
            .await
            .unwrap()
            .into_render("test")
            .is_err()
    );
}

#[tokio::test]
async fn render_preview_list_and_cleanup_use_only_the_managed_preview_kind() {
    let storage = Storage::open_in_memory().await.expect("storage");
    let (router, directory) = dispatcher(storage.clone());
    let (_, created) = call(
        &router,
        Method::POST,
        "/api/projects",
        Some(json!({
            "name":"Preview",
            "width":1920,
            "height":1080,
            "fps":60,
            "source_demo_ids":[]
        })),
    )
    .await;
    let project_id =
        Uuid::parse_str(created["id"].as_str().expect("project id")).expect("project uuid");
    let preview_dir = directory.path().join("data").join("previews");
    tokio::fs::create_dir_all(&preview_dir)
        .await
        .expect("preview directory");
    let preview_path = preview_dir.join("project_preview.mp4");
    tokio::fs::write(&preview_path, b"preview")
        .await
        .expect("preview file");
    let preview_id = Uuid::new_v4();
    let now = Utc::now();
    storage
        .put_export_job(ExportJobRecord {
            kind: "project_preview".to_owned(),
            job: ExportJob {
                id: preview_id,
                project_id,
                project_revision: 1,
                range_start_seconds: 1.0,
                range_end_seconds: 3.0,
                status: JobStatus::Completed,
                progress: 1.0,
                output_path: preview_path.to_string_lossy().into_owned(),
                error: None,
                error_code: None,
                created_at: now,
                updated_at: now,
            },
        })
        .await
        .expect("preview record");

    let (status, previews) = call(
        &router,
        Method::GET,
        &format!("/api/projects/{project_id}/render-previews"),
        None,
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(previews[0]["job"]["id"], preview_id.to_string());

    let (status, cleaned) = call(
        &router,
        Method::DELETE,
        &format!("/api/projects/{project_id}/render-previews"),
        None,
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(cleaned, json!({"removed":1,"cancellation_requested":0}));
    assert!(!preview_path.exists());
    assert!(
        storage
            .get_export_job(preview_id)
            .await
            .expect("record read")
            .is_none()
    );
}

#[tokio::test]
async fn render_preview_cleanup_never_removes_an_external_path() {
    let storage = Storage::open_in_memory().await.expect("storage");
    let (router, directory) = dispatcher(storage.clone());
    let (_, created) = call(
        &router,
        Method::POST,
        "/api/projects",
        Some(json!({
            "name":"Preview boundary",
            "width":1920,
            "height":1080,
            "fps":60,
            "source_demo_ids":[]
        })),
    )
    .await;
    let project_id =
        Uuid::parse_str(created["id"].as_str().expect("project id")).expect("project uuid");
    let external = directory.path().join("external.mp4");
    tokio::fs::write(&external, b"keep")
        .await
        .expect("external sentinel");
    let preview_id = Uuid::new_v4();
    let now = Utc::now();
    storage
        .put_export_job(ExportJobRecord {
            kind: "project_preview".to_owned(),
            job: ExportJob {
                id: preview_id,
                project_id,
                project_revision: 1,
                range_start_seconds: 0.0,
                range_end_seconds: 1.0,
                status: JobStatus::Completed,
                progress: 1.0,
                output_path: external.to_string_lossy().into_owned(),
                error: None,
                error_code: None,
                created_at: now,
                updated_at: now,
            },
        })
        .await
        .expect("preview record");

    let (status, _) = call(
        &router,
        Method::DELETE,
        &format!("/api/projects/{project_id}/render-previews"),
        None,
    )
    .await;
    assert_eq!(status, 400);
    assert!(external.exists());
    assert!(
        storage
            .get_export_job(preview_id)
            .await
            .expect("record read")
            .is_some()
    );
}
