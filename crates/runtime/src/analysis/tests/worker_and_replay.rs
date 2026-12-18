#[cfg(windows)]
use std::{sync::Arc, time::Duration};

use chrono::Utc;
use serde_json::json;
#[cfg(windows)]
use sha2::{Digest as _, Sha256};
use tempfile::TempDir;
use uuid::Uuid;
use vibe_cs_application::AnalysisPort;
#[cfg(windows)]
use vibe_cs_application::{AnalysisCancellation, AnalysisProgressReporter};
use vibe_cs_domain::{
    DemoRecord, DemoStatus, DomainError, EventKind, MatchAnalysis, PlayerStats, RoundSummary,
    TimelineEvent,
};

#[cfg(windows)]
use super::super::DemoWorkerSidecar;
use super::super::RuntimeAnalysisPort;
use super::persist_completed_analysis;
#[cfg(windows)]
use super::{IgnoredAnalysisProgress, NotifyingAnalysisProgress, StalledAnalysisProgress};

#[cfg(windows)]
#[tokio::test]
async fn timed_out_worker_is_terminated_without_waiting_for_a_response() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let worker_path = directory.path().join("slow-worker.cmd");
    std::fs::write(
        &worker_path,
        "@echo off\r\n\"%SystemRoot%\\System32\\ping.exe\" -n 30 127.0.0.1 > nul\r\n",
    )
    .expect("slow worker fixture");
    let worker = DemoWorkerSidecar::for_script(&worker_path);
    let task_dir = directory.path().join("worker-tasks");
    let storage = vibe_cs_storage::Storage::open_in_memory().await.unwrap();
    let port = RuntimeAnalysisPort::new_with_worker(
        storage,
        task_dir.clone(),
        directory.path().join("cache"),
        Some(worker.clone()),
    )
    .with_timeout(Duration::from_millis(25));
    let demo = DemoRecord {
        id: Uuid::new_v4(),
        path: "C:/unused/current.dem".to_owned(),
        file_name: "current.dem".to_owned(),
        display_name: "Current".to_owned(),
        source: "test".to_owned(),
        status: DemoStatus::Analyzing,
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
        content_sha256: Some("a".repeat(64)),
        file_size: 512,
        created_at: Utc::now(),
        updated_at: Utc::now(),
    };

    for progress in [
        Arc::new(IgnoredAnalysisProgress) as Arc<dyn AnalysisProgressReporter>,
        Arc::new(StalledAnalysisProgress),
    ] {
        let error = tokio::time::timeout(
            Duration::from_secs(5),
            port.analyze_with_worker(
                &worker,
                &demo,
                Some(progress),
                AnalysisCancellation::default(),
            ),
        )
        .await
        .expect("deadline includes the progress reporter")
        .expect_err("slow worker must time out");
        assert!(error.to_string().contains("terminated"));
    }
    assert!(!task_dir.exists());
}

#[cfg(windows)]
#[tokio::test]
async fn cancelled_worker_is_killed_and_reaped_during_transfer() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let worker_path = directory.path().join("cancel-worker.cmd");
    let completed_marker = directory.path().join("worker-completed.marker");
    std::fs::write(
        &worker_path,
        format!(
            "@echo off\r\n\"%SystemRoot%\\System32\\ping.exe\" -n 30 127.0.0.1 > nul\r\necho completed > \"{}\"\r\n",
            completed_marker.display()
        ),
    )
    .expect("slow worker fixture");
    let worker = DemoWorkerSidecar::for_script(&worker_path);
    let task_dir = directory.path().join("worker-tasks");
    let storage = vibe_cs_storage::Storage::open_in_memory().await.unwrap();
    let port = RuntimeAnalysisPort::new_with_worker(
        storage,
        task_dir.clone(),
        directory.path().join("cache"),
        Some(worker.clone()),
    )
    .with_timeout(Duration::from_secs(30));
    let demo = DemoRecord {
        id: Uuid::new_v4(),
        path: "C:/unused/current.dem".to_owned(),
        file_name: "current.dem".to_owned(),
        display_name: "Current".to_owned(),
        source: "test".to_owned(),
        status: DemoStatus::Analyzing,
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
        content_sha256: Some("a".repeat(64)),
        file_size: 512,
        created_at: Utc::now(),
        updated_at: Utc::now(),
    };
    let progress = Arc::new(NotifyingAnalysisProgress::default());
    let (source, cancellation) = AnalysisCancellation::channel();
    let task_port = port.clone();
    let task_progress = Arc::clone(&progress);
    let task = tokio::spawn(async move {
        task_port
            .analyze_with_worker(&worker, &demo, Some(task_progress), cancellation)
            .await
    });
    tokio::time::timeout(Duration::from_secs(2), progress.entered.notified())
        .await
        .expect("worker started");

    source.cancel();
    let error = tokio::time::timeout(Duration::from_secs(2), task)
        .await
        .expect("worker cancellation")
        .expect("worker task")
        .expect_err("worker must be cancelled");

    assert!(error.to_string().contains("cancelled"));
    assert!(!task_dir.exists());
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(
        !completed_marker.exists(),
        "cancelled worker was still alive"
    );
}

#[cfg(windows)]
#[tokio::test]
async fn worker_spawn_failure_creates_no_task_directory() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let worker_path = directory.path().join("invalid-worker.exe");
    std::fs::write(&worker_path, b"not a Windows executable").expect("worker fixture");
    let worker = DemoWorkerSidecar::new(
        worker_path.clone(),
        hex::encode(Sha256::digest(std::fs::read(&worker_path).unwrap())),
    )
    .expect("worker descriptor");
    let task_dir = directory.path().join("worker-tasks");
    let storage = vibe_cs_storage::Storage::open_in_memory().await.unwrap();
    let port = RuntimeAnalysisPort::new_with_worker(
        storage,
        task_dir.clone(),
        directory.path().join("cache"),
        Some(worker.clone()),
    );
    let demo = DemoRecord {
        id: Uuid::new_v4(),
        path: "C:/unused/current.dem".to_owned(),
        file_name: "current.dem".to_owned(),
        display_name: "Current".to_owned(),
        source: "test".to_owned(),
        status: DemoStatus::Analyzing,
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
        content_sha256: Some("a".repeat(64)),
        file_size: 512,
        created_at: Utc::now(),
        updated_at: Utc::now(),
    };

    port.analyze_with_worker(&worker, &demo, None, AnalysisCancellation::default())
        .await
        .expect_err("invalid executable must not spawn");

    assert!(!task_dir.exists());
}

#[tokio::test]
async fn replay_rejects_analysis_without_verified_tick_metadata() {
    let temporary = TempDir::new().expect("temporary directory");
    let storage = vibe_cs_storage::Storage::open_in_memory()
        .await
        .expect("storage");
    let now = Utc::now();
    let demo = DemoRecord {
        id: Uuid::new_v4(),
        path: temporary
            .path()
            .join("major-m1.dem")
            .to_string_lossy()
            .into_owned(),
        file_name: "major-m1.dem".to_owned(),
        display_name: "Major M1".to_owned(),
        source: "test".to_owned(),
        status: DemoStatus::Ready,
        map_name: Some("de_mirage".to_owned()),
        match_date: None,
        duration_seconds: Some(10.0),
        total_rounds: Some(1),
        team_a_name: Some("Team A".to_owned()),
        team_b_name: Some("Team B".to_owned()),
        team_a_score: Some(1),
        team_b_score: Some(0),
        player_names: vec!["FalleN".to_owned()],
        remark: String::new(),
        content_sha256: Some("a".repeat(64)),
        file_size: 1,
        created_at: now,
        updated_at: now,
    };
    storage.put_demo(demo.clone()).await.expect("persist demo");
    persist_completed_analysis(
        &storage,
        MatchAnalysis {
            demo_id: demo.id,
            map_name: "de_mirage".to_owned(),
            tick_rate: 64.0,
            duration_seconds: 10.0,
            verified_total_ticks: None,
            timeline_events: std::collections::BTreeMap::new(),
            teams: Vec::new(),
            players: vec![PlayerStats {
                steam_id: "76561197960690195".to_owned(),
                spectator_slot: None,
                name: "FalleN".to_owned(),
                team: "A".to_owned(),
                kills: 1,
                deaths: 0,
                assists: 0,
                headshots: 0,
                damage: 100,
                adr: 100.0,
                kill_death_ratio: 1.0,
                score: 2,
            }],
            rounds: vec![RoundSummary {
                number: 1,
                start_tick: 100,
                end_tick: 200,
                winner: "A".to_owned(),
                reason: String::new(),
                team_a_score: 1,
                team_b_score: 0,
                events: vec![
                    TimelineEvent {
                        id: "round_start-100-0".to_owned(),
                        tick: 100,
                        seconds: 1.5625,
                        kind: EventKind::RoundStart,
                        actor: None,
                        target: None,
                        weapon: None,
                        headshot: false,
                        penetrated: false,
                        position: None,
                        detail: json!({}),
                    },
                    TimelineEvent {
                        id: "player_hurt-128-1".to_owned(),
                        tick: 128,
                        seconds: 2.0,
                        kind: EventKind::Damage,
                        actor: Some("enemy".to_owned()),
                        target: Some("76561197960690195".to_owned()),
                        weapon: Some("ak47".to_owned()),
                        headshot: false,
                        penetrated: false,
                        position: Some([12.0, 34.0, 5.0]),
                        detail: json!({
                            "health": 64,
                            "userteam": 3,
                            "target_name": "stale-event-name"
                        }),
                    },
                ],
            }],
            highlights: Vec::new(),
        },
    )
    .await;
    let port = RuntimeAnalysisPort::new(
        storage,
        temporary.path().join("tasks"),
        temporary.path().join("replay-cache"),
    );

    let error = port
        .replay(demo)
        .await
        .expect_err("statistics events must not synthesize player snapshots");
    assert!(matches!(error, DomainError::DependencyUnavailable(_)));
}
