use serde_json::{Value, json};
use tower::ServiceExt as _;
use vibe_cs_application::ProjectDelivery;

use super::*;

/// Changes the Head at the application/runtime handoff, before the real
/// runtime prepares its native filter plan. No encoder process is started.
#[derive(Debug)]
struct EditAtExportHandoff(Arc<RuntimeExportPort>);

#[async_trait]
impl ExportPort for EditAtExportHandoff {
    async fn start(
        &self,
        kind: &str,
        input: PreparedProjectRender,
        options: ProjectRenderOptions,
    ) -> Result<ExportJob, DomainError> {
        let confirmed = input.project();
        let confirmed_revision = confirmed.revision;
        self.0
            .storage
            .apply_project_patch(
                vibe_cs_domain::ProjectPatch {
                    project_id: confirmed.id,
                    base_revision: confirmed.revision,
                    scope: vibe_cs_domain::ProjectPatchScope::Project,
                    author: vibe_cs_domain::ProjectChangeAuthor::Human,
                    reverts_change_group_id: None,
                    summary: "Clear Story after export confirmation".to_owned(),
                    operations: vec![vibe_cs_domain::ProjectEditOperation::ReplaceTrackClips {
                        track_id: confirmed.document.story_track_id,
                        clips: Vec::new(),
                    }],
                },
                Uuid::new_v4(),
                Utc::now(),
            )
            .await
            .map_err(|error| storage_error(&error))?;
        let (record, plan) = self.0.prepare(kind, input, &options).await?;
        assert_eq!(record.job.project_revision, confirmed_revision);
        assert!((plan.duration_seconds - 5.0).abs() < f64::EPSILON);
        Ok(record.job)
    }

    async fn cancel(&self, _job_id: Uuid) -> Result<ExportJob, DomainError> {
        unreachable!("this test never starts a render")
    }

    async fn encoders(&self) -> Vec<String> {
        Vec::new()
    }
}

#[tokio::test]
async fn export_handoff_keeps_confirmed_revision_and_enabled_dependencies() {
    let storage = vibe_cs_storage::Storage::open_in_memory()
        .await
        .expect("storage");
    let directory = tempfile::tempdir().expect("temporary directory");
    let runtime = Arc::new(RuntimeExportPort::new(
        storage.clone(),
        directory.path().to_owned(),
    ));
    let text = json!({
        "content":"Keep this title", "font_family":"Arial", "font_asset_id":null,
        "font_size":36.0, "color":"#ffffff", "background":null, "align":"center"
    });
    let make_clip = |material: Value, text: Value, enabled: bool| {
        json!({
            "id":Uuid::new_v4(), "name":"Source", "capture_intent":null, "material":material,
            "placement":{"start":0.0,"duration":5.0,"source_in":0.0,"source_out":5.0,
                "speed":1.0,"reverse":false,"frame_hold_source_time":null,"volume":1.0,"pan":0.0,"enabled":enabled},
            "transform":{"x":0.0,"y":0.0,"scale_x":1.0,"scale_y":1.0,"rotation":0.0,"opacity":1.0},
            "effects":[],"transitions":{"video_in":null,"video_out":null,"audio_in":null,"audio_out":null},
            "text":text,"metadata":{},"group_id":null,"link_group_id":null,"keyframes":[],"speed_segments":[]
        })
    };
    let missing_asset =
        json!({"kind":"asset","asset_id":Uuid::new_v4(),"media_duration_seconds":5.0});
    let missing_sequence = json!({"kind":"sequence","project_id":Uuid::new_v4(),"project_revision":1,"media_duration_seconds":5.0});
    let mut missing_font = text.clone();
    missing_font["font_asset_id"] = json!(Uuid::new_v4());

    for (material, source_text) in [
        (missing_asset, Value::Null),
        (missing_sequence, Value::Null),
        (json!({"kind":"planned"}), missing_font),
    ] {
        for enabled in [false, true] {
            let story_id = Uuid::new_v4();
            let project: vibe_cs_domain::Project = serde_json::from_value(json!({
                "id":Uuid::new_v4(),"name":"Enabled sources","revision":1,
                "document":{"width":1920,"height":1080,"fps":60,"duration_seconds":5.0,
                    "story_track_id":story_id,
                    "tracks":[{"id":story_id,"name":"Story","kind":"video","order":0,
                        "muted":false,"solo":false,"volume":1.0,"pan":0.0,"keyframes":[],"locked":false,"hidden":false,
                        "clips":[make_clip(json!({"kind":"planned"}),text.clone(),true),
                            make_clip(material.clone(),source_text.clone(),enabled)]}],
                    "markers":[],"settings":{"source_demo_ids":[],"ripple_sequence_markers":false,"use_media_proxies":false}},
                "created_at":Utc::now(),"updated_at":Utc::now()
            })).expect("project");
            let id = project.id;
            storage
                .create_project(project.clone())
                .await
                .expect("save project");
            let input = ProjectDelivery::resolve(&storage, project)
                .await
                .expect("delivery")
                .into_render("project_delivery_gate_failed");
            if enabled {
                assert!(input.is_err(), "enabled missing source passed delivery");
                continue;
            }
            assert!(input.is_ok(), "disabled source must not block delivery");
            let state =
                vibe_cs_application::AppState::new(storage.clone(), directory.path().to_owned())
                    .with_exports(Arc::new(EditAtExportHandoff(Arc::clone(&runtime))));
            let router = vibe_cs_application::build_dispatcher(state);
            let gate_response = router
                .clone()
                .oneshot(
                    axum::http::Request::builder()
                        .uri(format!("/api/projects/{id}/delivery-gate"))
                        .body(axum::body::Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(gate_response.status(), axum::http::StatusCode::OK);
            let gate: Value = serde_json::from_slice(
                &axum::body::to_bytes(gate_response.into_body(), 1024 * 1024)
                    .await
                    .unwrap(),
            )
            .unwrap();
            assert_eq!(gate["ready"], true, "the enabled title is renderable");
            let response = router
                .oneshot(
                    axum::http::Request::builder()
                        .method("POST")
                        .uri(format!("/api/projects/{id}/export"))
                        .header("content-type", "application/json")
                        .body(axum::body::Body::from(
                            json!({
                                "expected_revision": 1, "confirm": true,
                                "encoder": "libopenh264", "quality": 80,
                            })
                            .to_string(),
                        ))
                        .unwrap(),
                )
                .await
                .unwrap();
            let status = response.status();
            let body = axum::body::to_bytes(response.into_body(), 1024 * 1024)
                .await
                .unwrap();
            assert_eq!(
                status,
                axum::http::StatusCode::OK,
                "{}",
                String::from_utf8_lossy(&body)
            );
            let changed = storage.get_project(id).await.unwrap().unwrap();
            assert_eq!(changed.revision, 2);
            assert!(changed.document.duration_seconds.abs() < f64::EPSILON);
        }
    }
}
