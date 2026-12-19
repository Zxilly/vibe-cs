use std::{
    path::Path,
    sync::{
        Arc, Mutex as TestMutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use chrono::Utc;
use serde_json::json;
use uuid::Uuid;
use vibe_cs_application::RecordingPort;
use vibe_cs_domain::{
    AppConfig, DomainError, JobStatus, MatchAnalysis, RecordedClip, RecordingRequest,
};

use crate::recording_progress::{RecordingProgressSink, RecordingStage};

use super::{
    super::{
        PreparedRecording, RecordingBackend, RecordingCancellation, RuntimeRecordingPort,
        clip_validation::validate_clip_request_identity,
    },
    fixtures::{
        CommitOrderBackend, ObservingPreflightBackend, fixture, persist_completed_analysis,
        wait_for_terminal,
    },
};

#[test]
fn published_clip_requires_the_exact_recording_request_identity() {
    let request_id = Uuid::new_v4();
    let request = RecordingRequest {
        id: Some(request_id),
        demo_id: Uuid::new_v4(),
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
    };
    let clip = |metadata| RecordedClip {
        id: Uuid::new_v4(),
        path: "C:/recordings/clip.mp4".to_owned(),
        title: "Highlight".to_owned(),
        duration_seconds: 1.0,
        demo_id: Some(request.demo_id),
        player_name: Some("Player".to_owned()),
        category: "highlight".to_owned(),
        tags: Vec::new(),
        metadata,
        created_at: Utc::now(),
    };

    assert!(
        validate_clip_request_identity(&clip(json!({ "request_id": request_id })), &request,)
            .is_ok()
    );
    assert!(validate_clip_request_identity(&clip(json!({})), &request).is_err());
    assert!(
        validate_clip_request_identity(&clip(json!({ "request_id": Uuid::new_v4() })), &request,)
            .is_err()
    );
}

#[tokio::test]
async fn preflight_uses_current_config_and_authoritative_analysis_without_persisting_or_recording()
{
    let (_root, storage, _port, job) = fixture(false).await;
    let mut config = AppConfig::default();
    config.recording.camera_fov = 101.0;
    storage
        .put_config(config)
        .await
        .expect("current recording config");
    storage
        .delete_analysis(job.items[0].demo_id)
        .await
        .expect("replace fixture analysis");
    persist_completed_analysis(
        &storage,
        MatchAnalysis {
            demo_id: job.items[0].demo_id,
            map_name: "de_test".to_owned(),
            tick_rate: 128.0,
            duration_seconds: 12.0,
            verified_total_ticks: Some(1_536),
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
    .expect("authoritative analysis");
    let backend = Arc::new(ObservingPreflightBackend::default());
    let port = RuntimeRecordingPort::new(storage.clone(), backend.clone());

    port.preflight(&job.items)
        .await
        .expect("recording preflight");

    assert_eq!(backend.preflights.load(Ordering::SeqCst), 1);
    assert_eq!(backend.records.load(Ordering::SeqCst), 0);
    assert_eq!(
        storage.list_recording_jobs().await.expect("recording jobs"),
        [] as [vibe_cs_domain::RecordingJob; 0]
    );
    let observed = backend
        .observed
        .lock()
        .expect("preflight observation")
        .clone()
        .expect("observed preflight");
    assert!((observed.0.recording.camera_fov - 101.0).abs() < f64::EPSILON);
    assert_eq!(observed.1.len(), 1);
    assert_eq!(observed.1[0].segment.spectator_slot, Some(7));
    assert_eq!(observed.1[0].segment.verified_total_ticks, Some(1_536));
    assert!((observed.1[0].segment.tick_rate - 128.0).abs() < f64::EPSILON);
}

#[tokio::test]
async fn preflight_preserves_missing_or_ambiguous_observer_evidence_for_backend_rejection() {
    let (_root, storage, _port, job) = fixture(false).await;
    let player = vibe_cs_domain::PlayerStats {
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
    };
    let mut conflicting_player = player.clone();
    conflicting_player.steam_id = "other-player".to_owned();
    storage
        .delete_analysis(job.items[0].demo_id)
        .await
        .expect("replace fixture analysis");
    persist_completed_analysis(
        &storage,
        MatchAnalysis {
            demo_id: job.items[0].demo_id,
            map_name: "de_test".to_owned(),
            tick_rate: 64.0,
            duration_seconds: 12.0,
            verified_total_ticks: None,
            timeline_events: std::collections::BTreeMap::new(),
            teams: Vec::new(),
            players: vec![player, conflicting_player],
            rounds: Vec::new(),
            highlights: Vec::new(),
        },
    )
    .await
    .expect("ambiguous observer analysis");
    let backend = Arc::new(ObservingPreflightBackend::default());
    let port = RuntimeRecordingPort::new(storage, backend.clone());

    port.preflight(&job.items)
        .await
        .expect("runtime preserves evidence for the concrete backend contract");

    let observed = backend
        .observed
        .lock()
        .expect("preflight observation")
        .clone()
        .expect("observed preflight");
    assert_eq!(observed.1[0].segment.spectator_slot, None);
    assert_eq!(observed.1[0].segment.verified_total_ticks, None);
}

#[tokio::test]
async fn fake_backend_completes_and_persists_a_real_output() {
    let (_root, storage, port, job) = fixture(false).await;
    let started = port.execute(job).await.expect("start");
    assert_eq!(started.status, JobStatus::Running);
    let completed = wait_for_terminal(&storage, started.id).await;
    assert_eq!(completed.status, JobStatus::Completed);
    assert_eq!(completed.outputs.len(), 1);
    assert!(Path::new(&completed.outputs[0].path).is_file());
    assert_eq!(storage.list_recorded_clips().await.expect("clips").len(), 1);
}

#[tokio::test]
async fn backend_publication_is_committed_only_after_clip_and_job_are_durable() {
    let (root, storage, _port, job) = fixture(false).await;
    let backend = Arc::new(CommitOrderBackend {
        output_dir: root.path().to_path_buf(),
        storage: storage.clone(),
        commits: AtomicUsize::new(0),
        cancel_after_publish: false,
        fail_commit: false,
    });
    let port = RuntimeRecordingPort::new(storage.clone(), backend.clone());

    let started = port.execute(job).await.expect("start recording");
    let completed = wait_for_terminal(&storage, started.id).await;

    assert_eq!(completed.status, JobStatus::Completed);
    assert_eq!(backend.commits.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn failed_publication_acknowledgement_keeps_retry_cursor_ambiguous() {
    let (root, storage, _port, job) = fixture(false).await;
    let backend = Arc::new(CommitOrderBackend {
        output_dir: root.path().to_path_buf(),
        storage: storage.clone(),
        commits: AtomicUsize::new(0),
        cancel_after_publish: false,
        fail_commit: true,
    });
    let port = RuntimeRecordingPort::new(storage.clone(), backend);

    let started = port.execute(job).await.expect("start recording");
    let failed = wait_for_terminal(&storage, started.id).await;

    assert_eq!(failed.status, JobStatus::Failed);
    assert_eq!(failed.outputs.len(), 1);
    assert_eq!(failed.current_index, 0);
}

#[tokio::test]
async fn cancellation_after_publication_commits_the_verified_clip_before_cancelling_job() {
    let (root, storage, _port, mut job) = fixture(false).await;
    let mut unpublished = job.items[0].clone();
    unpublished.id = Some(Uuid::new_v4());
    unpublished.start_tick = 129;
    unpublished.end_tick = 192;
    job.items.push(unpublished.clone());
    let backend = Arc::new(CommitOrderBackend {
        output_dir: root.path().to_path_buf(),
        storage: storage.clone(),
        commits: AtomicUsize::new(0),
        cancel_after_publish: true,
        fail_commit: false,
    });
    let port = RuntimeRecordingPort::new(storage.clone(), backend.clone());

    let started = port.execute(job).await.expect("start recording");
    let cancelled = wait_for_terminal(&storage, started.id).await;

    assert_eq!(cancelled.status, JobStatus::Cancelled);
    assert_eq!(cancelled.outputs.len(), 1);
    assert_eq!(cancelled.current_index, 1);
    assert_eq!(backend.commits.load(Ordering::SeqCst), 1);
    assert_eq!(
        storage.list_recorded_clips().await.expect("durable clips"),
        cancelled.outputs
    );
    assert!(Path::new(&cancelled.outputs[0].path).is_file());
}

#[tokio::test]
async fn backend_stage_is_persisted_without_waiting_for_the_clip_to_finish() {
    let (_root, storage, _port, job) = fixture(false).await;
    let backend = Arc::new(ReportingBackend {
        retained_progress: TestMutex::new(None),
        encoding_reported: false,
    });
    let port = RuntimeRecordingPort::new(storage.clone(), backend.clone());

    let started = port.execute(job).await.expect("start recording");
    let observed = loop {
        let observed = storage
            .get_recording_job(started.id)
            .await
            .expect("read recording job")
            .expect("recording job");
        if observed.message == RecordingStage::Launching.code() {
            break observed;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    };

    assert!((observed.progress - 0.2).abs() < f64::EPSILON);
    let cancelling = port.cancel(observed).await.expect("cancel recording");
    assert_eq!(
        wait_for_terminal(&storage, cancelling.id).await.status,
        JobStatus::Cancelled
    );
    assert!(
        backend
            .retained_progress
            .lock()
            .expect("retained progress sink")
            .take()
            .is_some(),
        "job completion must not depend on every sink clone being dropped"
    );
}

#[tokio::test]
async fn encoding_stage_never_marks_an_unpublished_clip_complete() {
    let (_root, storage, _port, job) = fixture(false).await;
    let backend = Arc::new(ReportingBackend {
        retained_progress: TestMutex::new(None),
        encoding_reported: true,
    });
    let port = RuntimeRecordingPort::new(storage.clone(), backend.clone());

    let started = port.execute(job).await.expect("start recording");
    let observed = loop {
        let observed = storage
            .get_recording_job(started.id)
            .await
            .expect("read recording job")
            .expect("recording job");
        if observed.message == RecordingStage::Encoding.code() {
            break observed;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    };

    assert!(observed.progress < 1.0);
    assert_eq!(observed.outputs, [] as [vibe_cs_domain::RecordedClip; 0]);
    let cancelling = port.cancel(observed).await.expect("cancel recording");
    assert_eq!(
        wait_for_terminal(&storage, cancelling.id).await.status,
        JobStatus::Cancelled
    );
    backend
        .retained_progress
        .lock()
        .expect("retained progress sink")
        .take();
}

#[derive(Debug, Default)]
struct CountingBackend {
    begins: std::sync::atomic::AtomicUsize,
    records: std::sync::atomic::AtomicUsize,
    finishes: std::sync::atomic::AtomicUsize,
}

#[async_trait::async_trait]
impl crate::RecordingBackend for CountingBackend {
    async fn preflight(
        &self,
        _config: &AppConfig,
        _items: &[crate::PreparedRecording],
    ) -> Result<(), vibe_cs_domain::DomainError> {
        Ok(())
    }

    async fn begin_job(
        &self,
        _config: &AppConfig,
        _items: &[crate::PreparedRecording],
    ) -> Result<(), vibe_cs_domain::DomainError> {
        self.begins
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(())
    }

    async fn record(
        &self,
        _config: &AppConfig,
        item: &crate::PreparedRecording,
        _cancellation: &crate::RecordingCancellation,
        _progress: &crate::RecordingProgressSink,
    ) -> Result<RecordedClip, vibe_cs_domain::DomainError> {
        self.records
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let path = item
            .segment
            .demo_path
            .parent()
            .unwrap()
            .join(format!("fresh-{}.mp4", Uuid::new_v4()));
        std::fs::write(&path, b"freshly recorded clip").expect("write fresh clip");
        Ok(RecordedClip {
            id: Uuid::new_v4(),
            path: path.to_string_lossy().into_owned(),
            title: item.segment.title.clone(),
            duration_seconds: 5.0,
            demo_id: Some(item.demo.id),
            player_name: item.segment.player_name.clone(),
            category: item.segment.category.clone(),
            tags: item.segment.tags.clone(),
            metadata: serde_json::json!({
                "request_id": item.request.id,
            }),
            created_at: Utc::now(),
        })
    }

    async fn finish_job(&self, _job_id: Uuid) -> Result<(), vibe_cs_domain::DomainError> {
        self.finishes
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(())
    }
}

#[tokio::test]
async fn runner_reuses_matching_storage_take_without_launching_backend() {
    let (root, storage, _default_port, first_job) = fixture(false).await;
    let backend = Arc::new(CountingBackend::default());
    let port = RuntimeRecordingPort::new(storage.clone(), backend.clone());

    // First run records the clip and stamps its spec_fingerprint into storage.
    let first_started = port
        .execute(first_job.clone())
        .await
        .expect("start initial recording");
    let first_done = wait_for_terminal(&storage, first_started.id).await;
    assert_eq!(first_done.status, JobStatus::Completed);
    assert_eq!(first_done.outputs.len(), 1);
    assert_eq!(backend.begins.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(backend.records.load(std::sync::atomic::Ordering::SeqCst), 1);
    let recorded_clip_id = first_done.outputs[0].id;
    let recorded_clip_path = first_done.outputs[0].path.clone();

    // Second job duplicates the same CaptureIntent under a new request_id.
    // Must reuse the verified on-disk take with ZERO backend begin/record/finish calls.
    let mut second_job = first_job.clone();
    second_job.id = Uuid::new_v4();
    let second_request_id = Uuid::new_v4();
    second_job.items[0].id = Some(second_request_id);
    second_job.items[0].title = "Duplicated clip".to_owned();
    port.preflight(&second_job.items)
        .await
        .expect("preflight cached item");
    let second_started = port
        .execute(second_job)
        .await
        .expect("start cached recording");
    let second_done = wait_for_terminal(&storage, second_started.id).await;
    assert_eq!(second_done.status, JobStatus::Completed);
    assert_eq!(second_done.outputs.len(), 1);
    assert_eq!(second_done.outputs[0].id, recorded_clip_id);
    assert_eq!(second_done.outputs[0].path, recorded_clip_path);
    assert_eq!(
        second_done.outputs[0]
            .metadata
            .get("request_id")
            .and_then(serde_json::Value::as_str),
        Some(second_request_id.to_string().as_str())
    );
    assert_eq!(
        backend.begins.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "cached take must not launch backend"
    );
    assert_eq!(
        backend.records.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "cached take must not invoke backend.record"
    );
    assert_eq!(
        backend.finishes.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "cached take must not invoke backend.finish_job"
    );

    // Changing global recording resolution invalidates the cache and records fresh.
    let mut updated_config = AppConfig::default();
    updated_config.recording.resolution = "1280x720".to_owned();
    storage
        .put_config(updated_config)
        .await
        .expect("update config");
    let mut third_job = first_job;
    third_job.id = Uuid::new_v4();
    third_job.items[0].id = Some(Uuid::new_v4());
    let third_started = port
        .execute(third_job)
        .await
        .expect("start invalidated recording");
    let third_done = wait_for_terminal(&storage, third_started.id).await;
    assert_eq!(third_done.status, JobStatus::Completed);
    assert_ne!(third_done.outputs[0].id, recorded_clip_id);
    assert_eq!(backend.records.load(std::sync::atomic::Ordering::SeqCst), 2);
    drop(root);
}

#[derive(Debug, Default)]
struct ReportingBackend {
    retained_progress: TestMutex<Option<RecordingProgressSink>>,
    encoding_reported: bool,
}

#[async_trait]
impl RecordingBackend for ReportingBackend {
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
        _item: &PreparedRecording,
        cancellation: &RecordingCancellation,
        progress: &RecordingProgressSink,
    ) -> Result<RecordedClip, DomainError> {
        progress.report(RecordingStage::Launching);
        if self.encoding_reported {
            progress.report(RecordingStage::Encoding);
        }
        *self
            .retained_progress
            .lock()
            .expect("retained progress sink") = Some(progress.clone());
        cancellation.cancelled().await;
        Err(DomainError::Conflict("cancelled".to_owned()))
    }
}
