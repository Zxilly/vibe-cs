mod activity_analysis;
mod activity_download_retries;
mod activity_downloads;
mod activity_feed;
mod demo_metadata;
mod routes_contract;

pub(super) use axum::{
    body::{Body, to_bytes},
    http::{Method, Request},
};
pub(super) use chrono::Utc;
pub(super) use tower::ServiceExt as _;
pub(super) use uuid::Uuid;
pub(super) use vibe_cs_domain::{
    DemoRecord, DemoStatus, ExportJob, JobStatus, MatchAnalysis, MatchDemoStatus, MatchDownloadJob,
    MatchDownloadStatus, MatchHistoryResult, PlayerStats, RecordingJob, RoundSummary,
    SteamMatchRecord,
};
pub(super) use vibe_cs_storage::ExportJobRecord;

pub(super) use super::*;

pub(super) async fn create_export_project(storage: &vibe_cs_storage::Storage) -> Uuid {
    let now = Utc::now();
    let id = Uuid::new_v4();
    let track_id = Uuid::new_v4();
    storage
        .create_project(vibe_cs_domain::Project {
            id,
            name: "Export owner".to_owned(),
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
        .expect("export Project");
    id
}

pub(super) async fn persist_completed_analysis(
    storage: &vibe_cs_storage::Storage,
    analysis: MatchAnalysis,
) -> Uuid {
    let demo = storage.get_demo(analysis.demo_id).await.unwrap().unwrap();
    let fingerprint = vibe_cs_domain::AnalysisInputFingerprint {
        sha256: demo.content_sha256.unwrap(),
        size: demo.file_size,
    };
    storage
        .set_demo_status(demo.id, DemoStatus::Discovered)
        .await
        .unwrap();
    let run_id = storage.start_analysis_run(demo.id).await.unwrap().run.id;
    storage
        .bind_analysis_run_input(run_id, fingerprint.clone())
        .await
        .unwrap();
    storage.mark_analysis_parser_started(run_id).await.unwrap();
    storage
        .mark_analysis_input_revalidation_started(run_id)
        .await
        .unwrap();
    storage
        .mark_analysis_projection_started(run_id)
        .await
        .unwrap();
    storage
        .complete_analysis_run(run_id, analysis, fingerprint)
        .await
        .unwrap();
    run_id
}

pub(super) async fn persist_failed_analysis(
    storage: &vibe_cs_storage::Storage,
    demo_id: Uuid,
    error: &str,
) -> Uuid {
    let run_id = storage.start_analysis_run(demo_id).await.unwrap().run.id;
    storage
        .fail_analysis_run(
            run_id,
            error.to_owned(),
            vibe_cs_domain::JobFailureCode::Unknown,
        )
        .await
        .unwrap();
    run_id
}

pub(super) async fn configure_steam_downloads(storage: &vibe_cs_storage::Storage, steam_id: &str) {
    let mut config = vibe_cs_domain::AppConfig::default();
    config.steam.steam_id = steam_id.to_owned();
    config.steam.web_api_key = "a".repeat(32);
    storage.put_config(config).await.expect("Steam config");
}
