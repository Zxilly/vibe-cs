use std::{
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};

use async_trait::async_trait;
use chrono::Utc;
use sha2::{Digest as _, Sha256};
use vibe_cs_application::AnalysisProgressReporter;
use vibe_cs_domain::{
    AnalysisInputFingerprint, DemoRecord, DemoStatus, DomainError, MatchAnalysis,
};

use super::DemoWorkerSidecar;

mod cancellation_and_repair;
mod real_major;
mod worker_and_replay;

#[derive(Debug)]
pub(super) struct IgnoredAnalysisProgress;

#[async_trait]
impl AnalysisProgressReporter for IgnoredAnalysisProgress {
    async fn parser_started(&self) -> Result<(), DomainError> {
        Ok(())
    }
}

#[cfg(windows)]
#[derive(Debug)]
pub(super) struct StalledAnalysisProgress;

#[cfg(windows)]
#[async_trait]
impl AnalysisProgressReporter for StalledAnalysisProgress {
    async fn parser_started(&self) -> Result<(), DomainError> {
        std::future::pending().await
    }
}

#[derive(Debug, Default)]
pub(super) struct CountingAnalysisProgress(pub(super) AtomicUsize);

#[async_trait]
impl AnalysisProgressReporter for CountingAnalysisProgress {
    async fn parser_started(&self) -> Result<(), DomainError> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

#[derive(Debug, Default)]
pub(super) struct NotifyingAnalysisProgress {
    pub(super) entered: tokio::sync::Notify,
}

#[async_trait]
impl AnalysisProgressReporter for NotifyingAnalysisProgress {
    async fn parser_started(&self) -> Result<(), DomainError> {
        self.entered.notify_one();
        Ok(())
    }
}

pub(super) async fn persist_completed_analysis(
    storage: &vibe_cs_storage::Storage,
    analysis: MatchAnalysis,
) {
    let demo = storage.get_demo(analysis.demo_id).await.unwrap().unwrap();
    let fingerprint = AnalysisInputFingerprint {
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
}

pub(super) async fn real_major_fixture() -> (
    vibe_cs_storage::Storage,
    MatchAnalysis,
    DemoRecord,
    DemoWorkerSidecar,
) {
    let storage = vibe_cs_storage::Storage::open_in_memory().await.unwrap();
    let analysis: MatchAnalysis = serde_json::from_slice(
        &std::fs::read(std::env::var("VIBE_CS_REAL_ANALYSIS_JSON").unwrap()).unwrap(),
    )
    .unwrap();
    let path = PathBuf::from(std::env::var("VIBE_CS_REAL_DEMO_DIR").unwrap())
        .join("furia-vs-falcons-m1-mirage.dem");
    let now = Utc::now();
    let demo = DemoRecord {
        id: analysis.demo_id,
        path: path.to_string_lossy().into_owned(),
        file_name: "furia-vs-falcons-m1-mirage.dem".to_owned(),
        display_name: "Real replay acceptance".to_owned(),
        source: "test".to_owned(),
        status: DemoStatus::Ready,
        map_name: Some(analysis.map_name.clone()),
        match_date: None,
        duration_seconds: Some(analysis.duration_seconds),
        total_rounds: Some(21),
        team_a_name: None,
        team_b_name: None,
        team_a_score: None,
        team_b_score: None,
        player_names: analysis
            .players
            .iter()
            .map(|player| player.name.clone())
            .collect(),
        remark: String::new(),
        content_sha256: Some(
            "04f26f0f092f24fd13e7939dc56e72a3783a61872500b97b09810ed5a2363697".to_owned(),
        ),
        file_size: 438_520_684,
        created_at: now,
        updated_at: now,
    };
    storage.put_demo(demo.clone()).await.unwrap();
    persist_completed_analysis(&storage, analysis.clone()).await;
    let worker_path = PathBuf::from(std::env::var("VIBE_CS_REAL_WORKER").unwrap());
    let worker = DemoWorkerSidecar::new(
        worker_path.clone(),
        hex::encode(Sha256::digest(std::fs::read(worker_path).unwrap())),
    )
    .unwrap();
    (storage, analysis, demo, worker)
}
