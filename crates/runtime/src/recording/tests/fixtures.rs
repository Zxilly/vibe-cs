use std::{
    path::PathBuf,
    sync::{
        Mutex as TestMutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use chrono::Utc;
use serde_json::json;
use sha2::{Digest as _, Sha256};
use std::sync::Arc;
use uuid::Uuid;
use vibe_cs_domain::{
    AppConfig, DemoRecord, DomainError, JobStatus, MatchAnalysis, RecordedClip, RecordingJob,
    RecordingRequest,
};
use vibe_cs_storage::Storage;

use crate::recording_progress::RecordingProgressSink;

use super::super::{
    PreparedRecording, RecordingBackend, RecordingCancellation, RuntimeRecordingPort, storage_error,
};

pub(super) async fn persist_completed_analysis(
    storage: &Storage,
    analysis: MatchAnalysis,
) -> vibe_cs_storage::Result<()> {
    let demo = storage
        .get_demo(analysis.demo_id)
        .await?
        .expect("fixture demo");
    let fingerprint = vibe_cs_domain::AnalysisInputFingerprint {
        sha256: demo.content_sha256.expect("fixture fingerprint"),
        size: demo.file_size,
    };
    storage
        .set_demo_status(demo.id, vibe_cs_domain::DemoStatus::Discovered)
        .await?;
    let run_id = storage.start_analysis_run(demo.id).await?.run.id;
    storage
        .bind_analysis_run_input(run_id, fingerprint.clone())
        .await?;
    storage.mark_analysis_parser_started(run_id).await?;
    storage
        .mark_analysis_input_revalidation_started(run_id)
        .await?;
    storage.mark_analysis_projection_started(run_id).await?;
    storage
        .complete_analysis_run(run_id, analysis, fingerprint)
        .await
        .map(|_| ())
}

#[derive(Debug)]
pub(super) struct FakeBackend {
    pub(super) output_dir: PathBuf,
    pub(super) wait_for_cancel: bool,
}

#[async_trait]
impl RecordingBackend for FakeBackend {
    async fn preflight(
        &self,
        _config: &AppConfig,
        _items: &[PreparedRecording],
    ) -> Result<(), DomainError> {
        Ok(())
    }

    async fn record(
        &self,
        _config: &AppConfig,
        item: &PreparedRecording,
        cancellation: &RecordingCancellation,
        _progress: &RecordingProgressSink,
    ) -> Result<RecordedClip, DomainError> {
        if self.wait_for_cancel {
            cancellation.cancelled().await;
            return Err(DomainError::Conflict("cancelled".to_owned()));
        }
        let path = self.output_dir.join(format!("{}.mp4", Uuid::new_v4()));
        tokio::fs::write(&path, b"fake-video")
            .await
            .map_err(|error| DomainError::Internal(error.to_string()))?;
        Ok(RecordedClip {
            id: Uuid::new_v4(),
            path: path.to_string_lossy().into_owned(),
            title: item.request.title.clone(),
            duration_seconds: 1.0,
            demo_id: Some(item.demo.id),
            player_name: Some(item.request.player_id.clone()),
            category: "highlight".to_owned(),
            tags: Vec::new(),
            metadata: json!({ "request_id": item.request.id }),
            created_at: Utc::now(),
        })
    }
}

#[derive(Debug)]
pub(super) struct CommitOrderBackend {
    pub(super) output_dir: PathBuf,
    pub(super) storage: Storage,
    pub(super) commits: AtomicUsize,
    pub(super) cancel_after_publish: bool,
    pub(super) fail_commit: bool,
}

#[async_trait]
impl RecordingBackend for CommitOrderBackend {
    async fn preflight(
        &self,
        _config: &AppConfig,
        _items: &[PreparedRecording],
    ) -> Result<(), DomainError> {
        Ok(())
    }

    async fn record(
        &self,
        _config: &AppConfig,
        item: &PreparedRecording,
        cancellation: &RecordingCancellation,
        _progress: &RecordingProgressSink,
    ) -> Result<RecordedClip, DomainError> {
        let path = self.output_dir.join(format!("{}.mp4", Uuid::new_v4()));
        tokio::fs::write(&path, b"durable-video")
            .await
            .map_err(|error| DomainError::Internal(error.to_string()))?;
        let clip = RecordedClip {
            id: Uuid::new_v4(),
            path: path.to_string_lossy().into_owned(),
            title: item.request.title.clone(),
            duration_seconds: 1.0,
            demo_id: Some(item.demo.id),
            player_name: Some(item.request.player_id.clone()),
            category: "highlight".to_owned(),
            tags: Vec::new(),
            metadata: json!({ "request_id": item.request.id }),
            created_at: Utc::now(),
        };
        if self.cancel_after_publish {
            cancellation.cancel();
        }
        Ok(clip)
    }

    async fn commit_recorded_clip(
        &self,
        job_id: Uuid,
        _item_index: usize,
        clip: &RecordedClip,
    ) -> Result<(), DomainError> {
        let stored_clip = self
            .storage
            .get_recorded_clip(clip.id)
            .await
            .map_err(|error| storage_error(&error))?;
        if stored_clip.as_ref() != Some(clip) {
            return Err(DomainError::Internal(
                "backend commit ran before RecordedClip persistence".to_owned(),
            ));
        }
        let stored_job = self
            .storage
            .get_recording_job(job_id)
            .await
            .map_err(|error| storage_error(&error))?
            .ok_or_else(|| DomainError::Internal("recording job disappeared".to_owned()))?;
        if !stored_job.outputs.iter().any(|output| output == clip) {
            return Err(DomainError::Internal(
                "backend commit ran before recording job output persistence".to_owned(),
            ));
        }
        if self.fail_commit {
            return Err(DomainError::CleanupFailed(
                "injected publication acknowledgement failure".to_owned(),
            ));
        }
        self.commits.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

#[derive(Debug, Default)]
pub(super) struct ObservingPreflightBackend {
    pub(super) preflights: AtomicUsize,
    pub(super) records: AtomicUsize,
    pub(super) observed: TestMutex<Option<(AppConfig, Vec<PreparedRecording>)>>,
}

#[async_trait]
impl RecordingBackend for ObservingPreflightBackend {
    async fn preflight(
        &self,
        config: &AppConfig,
        items: &[PreparedRecording],
    ) -> Result<(), DomainError> {
        self.preflights.fetch_add(1, Ordering::SeqCst);
        *self.observed.lock().expect("preflight observation") =
            Some((config.clone(), items.to_vec()));
        Ok(())
    }

    async fn record(
        &self,
        _config: &AppConfig,
        _item: &PreparedRecording,
        _cancellation: &RecordingCancellation,
        _progress: &RecordingProgressSink,
    ) -> Result<RecordedClip, DomainError> {
        self.records.fetch_add(1, Ordering::SeqCst);
        Err(DomainError::Internal(
            "record must not run during preflight".to_owned(),
        ))
    }
}

pub(super) async fn fixture(
    wait_for_cancel: bool,
) -> (
    tempfile::TempDir,
    Storage,
    RuntimeRecordingPort,
    RecordingJob,
) {
    let root = tempfile::tempdir().expect("tempdir");
    let demo_path = root.path().join("fixture.dem");
    tokio::fs::write(&demo_path, b"demo")
        .await
        .expect("demo file");
    let storage = Storage::open_in_memory().await.expect("storage");
    let now = Utc::now();
    let demo_id = Uuid::new_v4();
    storage
        .put_demo(DemoRecord {
            id: demo_id,
            path: demo_path.to_string_lossy().into_owned(),
            file_name: "fixture.dem".to_owned(),
            display_name: "Fixture".to_owned(),
            source: "test".to_owned(),
            status: vibe_cs_domain::DemoStatus::Ready,
            map_name: None,
            match_date: None,
            duration_seconds: None,
            total_rounds: None,
            team_a_name: None,
            team_b_name: None,
            team_a_score: None,
            team_b_score: None,
            player_names: Vec::new(),
            remark: String::new(),
            content_sha256: Some(hex::encode(Sha256::digest(b"demo"))),
            file_size: 4,
            created_at: now,
            updated_at: now,
        })
        .await
        .expect("demo");
    persist_completed_analysis(
        &storage,
        MatchAnalysis {
            demo_id,
            map_name: "de_test".to_owned(),
            tick_rate: 64.0,
            duration_seconds: 4.0,
            verified_total_ticks: Some(256),
            timeline_events: std::collections::BTreeMap::new(),
            teams: Vec::new(),
            players: vec![vibe_cs_domain::PlayerStats {
                steam_id: "player".to_owned(),
                spectator_slot: Some(7),
                name: "Player".to_owned(),
                team: "T".to_owned(),
                kills: 0,
                deaths: 0,
                assists: 0,
                headshots: 0,
                damage: 0,
                adr: 0.0,
                kill_death_ratio: 0.0,
                score: 0,
            }],
            rounds: Vec::new(),
            highlights: Vec::new(),
        },
    )
    .await
    .expect("analysis");
    let job = RecordingJob {
        id: Uuid::new_v4(),
        retry_of: None,
        status: JobStatus::Queued,
        items: vec![RecordingRequest {
            id: Some(Uuid::new_v4()),
            demo_id,
            highlight_id: None,
            player_id: "player".to_owned(),
            title: "Highlight".to_owned(),
            start_tick: 64,
            end_tick: 128,
            pre_roll_seconds: 0.0,
            post_roll_seconds: 0.0,
            victim_pov: false,
            camera_style: vibe_cs_domain::HlaeCameraStyle::default(),
            camera_keys: Vec::new(),
            presentation: None,
        }],
        current_index: 0,
        progress: 0.0,
        message: "Queued".to_owned(),
        outputs: Vec::new(),
        error_code: None,
        created_at: now,
        updated_at: now,
    };
    let backend = Arc::new(FakeBackend {
        output_dir: root.path().to_path_buf(),
        wait_for_cancel,
    });
    let port = RuntimeRecordingPort::new(storage.clone(), backend);
    (root, storage, port, job)
}

pub(super) async fn file_backed_fixture(
    wait_for_cancel: bool,
) -> (
    tempfile::TempDir,
    Storage,
    RuntimeRecordingPort,
    RecordingJob,
) {
    let (root, memory, _port, job) = fixture(wait_for_cancel).await;
    let database_path = root.path().join("runtime-recording.sqlite3");
    let storage = Storage::open(&database_path).await.expect("storage");
    let demo = memory
        .get_demo(job.items[0].demo_id)
        .await
        .expect("demo lookup")
        .expect("demo");
    let analysis = memory
        .get_analysis(job.items[0].demo_id)
        .await
        .expect("analysis lookup")
        .expect("analysis");
    storage.put_demo(demo).await.expect("demo");
    persist_completed_analysis(&storage, analysis)
        .await
        .expect("analysis");
    let backend = Arc::new(FakeBackend {
        output_dir: root.path().to_path_buf(),
        wait_for_cancel,
    });
    let port = RuntimeRecordingPort::new(storage.clone(), backend);
    (root, storage, port, job)
}

pub(super) async fn wait_for_terminal(storage: &Storage, id: Uuid) -> RecordingJob {
    for _ in 0..100 {
        let job = storage
            .get_recording_job(id)
            .await
            .expect("read job")
            .expect("job exists");
        if job.status.is_terminal() {
            return job;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("recording job did not become terminal");
}
