use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use serde_json::Value;
use vibe_cs_domain::{AppConfig, DemoStatus, DomainError, JobStatus};
use vibe_cs_hlae::{
    HlaeBundleLaunchInputs, HlaeDiscoverySource, HlaeInstallation, LaunchResolution,
};
use vibe_cs_platform_windows::HlaeSequenceEncoderCapabilityReport;

use crate::{RecordingBackend, RecordingCancellation};

use super::super::backend::HlaeRecordingBackend;
use super::super::clip_paths::validate_managed_hlae_clip_path;
use super::super::runner::{
    AvailableHlaeEncoderCapabilityProbe, HlaeEncoderCapabilityProbe, HlaeLaunchEnvironment,
};
use super::support::{
    FakeLaunchEnvironment, FakeSessionRunner, fixture, ignored_progress, orphaned_recording_job,
};

#[derive(Debug)]
struct CountingLaunchEnvironment {
    root: PathBuf,
    resolves: AtomicUsize,
}

impl HlaeLaunchEnvironment for CountingLaunchEnvironment {
    fn resolve(
        &self,
        _config: &AppConfig,
        resolution: LaunchResolution,
    ) -> Result<HlaeBundleLaunchInputs, DomainError> {
        self.resolves.fetch_add(1, Ordering::SeqCst);
        Ok(HlaeBundleLaunchInputs {
            installation: HlaeInstallation {
                root: self.root.join("hlae"),
                executable: self.root.join("hlae/HLAE.exe"),
                source2_hook: self.root.join("hlae/x64/AfxHookSource2.dll"),
                source: HlaeDiscoverySource::Managed,
            },
            game_executable: self.root.join("cs2.exe"),
            steam_executable: self.root.join("steam.exe"),
            user_config_directory: None,
            resolution,
        })
    }
}

#[derive(Debug)]
struct CountingEncoderCapabilityProbe {
    probes: AtomicUsize,
}

impl HlaeEncoderCapabilityProbe for CountingEncoderCapabilityProbe {
    fn probe(&self) -> HlaeSequenceEncoderCapabilityReport {
        self.probes.fetch_add(1, Ordering::SeqCst);
        AvailableHlaeEncoderCapabilityProbe.probe()
    }
}

#[tokio::test]
async fn planned_pov_death_boundary_reaches_the_actual_session_stop_window() {
    use std::time::Duration;
    use vibe_cs_application::RecordingPort as _;
    use vibe_cs_domain::{
        AnalysisInputFingerprint, EventKind, MatchAnalysis, PlayerStats, RoundSummary,
        TimelineEvent,
    };

    let (directory, mut item) = fixture();
    item.demo.file_size = std::fs::metadata(&item.demo.path).unwrap().len();
    let storage = vibe_cs_storage::Storage::open_in_memory().await.unwrap();
    storage.put_demo(item.demo.clone()).await.unwrap();
    let fingerprint = AnalysisInputFingerprint {
        sha256: item.demo.content_sha256.clone().unwrap(),
        size: item.demo.file_size,
    };
    let analysis = MatchAnalysis {
        demo_id: item.demo.id,
        map_name: "de_mirage".to_owned(),
        tick_rate: 64.0,
        duration_seconds: 64.0,
        verified_total_ticks: Some(4_096),
        timeline_events: std::collections::BTreeMap::new(),
        teams: Vec::new(),
        players: vec![PlayerStats {
            steam_id: item.request.player_id.clone(),
            spectator_slot: Some(7),
            name: "FalleN".to_owned(),
            team: "T".to_owned(),
            kills: 0,
            deaths: 1,
            assists: 0,
            headshots: 0,
            damage: 0,
            adr: 0.0,
            kill_death_ratio: 0.0,
            score: 0,
        }],
        rounds: vec![RoundSummary {
            number: 1,
            start_tick: 900,
            end_tick: 1_350,
            winner: "B".to_owned(),
            reason: "elimination".to_owned(),
            team_a_score: 0,
            team_b_score: 1,
            events: vec![TimelineEvent {
                id: "death".to_owned(),
                tick: 1_321,
                seconds: 1_321.0 / 64.0,
                kind: EventKind::Kill,
                actor: Some("opponent".to_owned()),
                target: Some(item.request.player_id.clone()),
                weapon: None,
                headshot: false,
                penetrated: false,
                position: None,
                detail: Value::Null,
            }],
        }],
        highlights: Vec::new(),
    };
    storage
        .set_demo_status(item.demo.id, DemoStatus::Discovered)
        .await
        .unwrap();
    let run = storage
        .start_analysis_run(item.demo.id)
        .await
        .unwrap()
        .run
        .id;
    storage
        .bind_analysis_run_input(run, fingerprint.clone())
        .await
        .unwrap();
    storage.mark_analysis_parser_started(run).await.unwrap();
    storage
        .mark_analysis_input_revalidation_started(run)
        .await
        .unwrap();
    storage.mark_analysis_projection_started(run).await.unwrap();
    storage
        .complete_analysis_run(run, analysis, fingerprint)
        .await
        .unwrap();

    let runner = Arc::new(FakeSessionRunner::default());
    let backend = Arc::new(HlaeRecordingBackend::with_dependencies(
        directory.path().to_owned(),
        runner.clone(),
        Arc::new(FakeLaunchEnvironment {
            root: directory.path().to_owned(),
        }),
    ));
    let port = crate::recording::RuntimeRecordingPort::new(storage.clone(), backend);
    let mut job = orphaned_recording_job(&item);
    job.status = JobStatus::Queued;
    let started = port
        .execute(job)
        .await
        .expect("start through production planning");
    let completed = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let job = storage
                .get_recording_job(started.id)
                .await
                .unwrap()
                .unwrap();
            if job.status.is_terminal() {
                break job;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("fake recording completion");
    assert_eq!(
        completed.status,
        JobStatus::Completed,
        "{}",
        completed.message
    );
    assert_eq!(
        runner.observed.lock().unwrap()[0].3,
        0,
        "end=death-1 must have no positive stop overshoot"
    );
    assert_eq!(completed.items[0].end_tick, 1_320);
    assert_eq!(completed.outputs[0].metadata["scheduled_end_tick"], 1_320);
}

#[tokio::test]
async fn session_stop_tolerance_cannot_cross_the_round_playback_boundary() {
    for remaining_ticks in [0, 2, 20] {
        let (directory, mut item) = fixture();
        item.segment.recordable_end_tick = Some(item.segment.end_tick + u64::from(remaining_ticks));
        let runner = Arc::new(FakeSessionRunner::default());
        let backend = HlaeRecordingBackend::with_dependencies(
            directory.path().to_owned(),
            runner.clone(),
            Arc::new(FakeLaunchEnvironment {
                root: directory.path().to_owned(),
            }),
        );
        let clip = backend
            .record_for_test(
                &AppConfig::default(),
                &item,
                &RecordingCancellation::default(),
                &ignored_progress(),
            )
            .await
            .expect("record with a bounded stop window");
        let handle = remaining_ticks.min(8);
        assert_eq!(
            runner.observed.lock().unwrap()[0].3,
            (remaining_ticks - handle).min(8)
        );
        assert_eq!(clip.metadata["scheduled_end_tick"], 1_320 + handle);
        assert_eq!(clip.metadata["edit_end_tick"], 1_320);
        assert_eq!(item.segment.end_tick, 1_320);
    }
}

#[tokio::test]
async fn public_backend_returns_only_a_native_verified_mp4_clip() {
    let (directory, item) = fixture();
    let runner = Arc::new(FakeSessionRunner::default());
    let backend = HlaeRecordingBackend::with_dependencies(
        directory.path().to_path_buf(),
        runner.clone(),
        Arc::new(FakeLaunchEnvironment {
            root: directory.path().to_path_buf(),
        }),
    );
    let config = AppConfig::default();

    backend
        .preflight(&config, std::slice::from_ref(&item))
        .await
        .expect("native HLAE preflight");
    let clip = backend
        .record_for_test(
            &config,
            &item,
            &RecordingCancellation::default(),
            &ignored_progress(),
        )
        .await
        .expect("native HLAE recording");

    assert!(Path::new(&clip.path).is_file());
    assert!(clip.path.ends_with("fallen-r20.mp4"));
    assert!((clip.duration_seconds - 5.0).abs() <= f64::EPSILON);
    assert_eq!(clip.metadata["capture_backend"], "managed_hlae_windows_mf");
    assert_eq!(clip.metadata["managed_output_identity"], clip.path.as_str());
    validate_managed_hlae_clip_path(&clip)
        .expect("publication must revalidate managed output containment");
    assert_eq!(clip.metadata["observer_steam_id64"], "76561197960690195");
    assert_eq!(
        clip.metadata["observer_identity_validation"],
        "continuous_bridge_lock_with_start_and_stop_evidence"
    );
    assert_eq!(
        runner.observed.lock().expect("observed request").as_slice(),
        &[("76561197960690195".to_owned(), 7, 4_096, 8)]
    );
}

#[tokio::test]
async fn one_job_resolves_shared_hlae_environment_once_but_records_every_bound_clip() {
    let (directory, first) = fixture();
    let mut second = first.clone();
    second.item_index = 1;
    second.segment.output_file_name = "fallen-r20-second.mp4".to_owned();
    let runner = Arc::new(FakeSessionRunner::default());
    let environment = Arc::new(CountingLaunchEnvironment {
        root: directory.path().to_path_buf(),
        resolves: AtomicUsize::new(0),
    });
    let encoder_probe = Arc::new(CountingEncoderCapabilityProbe {
        probes: AtomicUsize::new(0),
    });
    let mut backend = HlaeRecordingBackend::with_dependencies(
        directory.path().to_path_buf(),
        runner.clone(),
        environment.clone(),
    );
    backend.encoder_capability_probe = encoder_probe.clone();
    let config = AppConfig::default();
    let items = vec![first.clone(), second.clone()];

    backend
        .begin_job(&config, &items)
        .await
        .expect("one immutable job preflight");
    for item in &items {
        let clip = backend
            .record(
                &config,
                item,
                &RecordingCancellation::default(),
                &ignored_progress(),
            )
            .await
            .expect("independent clip recording");
        backend
            .commit_recorded_clip(item.job_id, item.item_index, &clip)
            .await
            .expect("retire the independent clip lease");
    }
    backend
        .finish_job(first.job_id)
        .await
        .expect("finish immutable job context");

    assert_eq!(environment.resolves.load(Ordering::SeqCst), 1);
    assert_eq!(encoder_probe.probes.load(Ordering::SeqCst), 1);
    assert_eq!(runner.observed.lock().expect("observed requests").len(), 2);
    assert!(backend.job_context(first.job_id).is_err());
}
