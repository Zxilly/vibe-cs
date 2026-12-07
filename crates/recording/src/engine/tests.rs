use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use serde_json::json;
use uuid::Uuid;
use vibe_cs_platform_windows::{ConsoleCommand, ProcessCancellation, ProcessInfo, RecoveryStatus};

use super::*;
use crate::{CaptureArtifact, CaptureStatus};

#[derive(Debug, Default)]
struct MockGame {
    processes: Mutex<Vec<ProcessInfo>>,
    commands: Mutex<Vec<ConsoleCommand>>,
    launches: AtomicUsize,
}

#[async_trait]
impl GameController for MockGame {
    fn discover_cs2(&self) -> RecordingResult<Vec<ProcessInfo>> {
        Ok(self.processes.lock().unwrap().clone())
    }

    async fn launch_cs2(
        &self,
        _executable: &Path,
        _policy: crate::LaunchPolicy,
        _timeout: Duration,
        _cancellation: &ProcessCancellation,
    ) -> RecordingResult<u32> {
        self.launches.fetch_add(1, Ordering::SeqCst);
        Ok(77)
    }

    fn send_command(&self, _process_id: u32, command: &ConsoleCommand) -> RecordingResult<()> {
        self.commands.lock().unwrap().push(command.clone());
        Ok(())
    }
}

#[derive(Debug)]
struct MockCapture {
    active: bool,
    output: Option<PathBuf>,
    starts: usize,
    stops: usize,
    fail_start: bool,
}

#[async_trait]
impl CaptureRecorder for MockCapture {
    async fn capture_status(&mut self) -> RecordingResult<CaptureStatus> {
        Ok(CaptureStatus {
            active: self.active,
            paused: false,
            timecode: None,
            artifact_path: self.output.clone(),
        })
    }

    async fn start_capture(&mut self) -> RecordingResult<()> {
        self.starts += 1;
        self.active = true;
        if self.fail_start {
            Err(RecordingError::Preflight(
                "StartRecord acknowledgement was lost".to_owned(),
            ))
        } else {
            Ok(())
        }
    }

    async fn stop_capture(&mut self) -> RecordingResult<Option<CaptureArtifact>> {
        self.stops += 1;
        self.active = false;
        Ok(self.output.clone().map(|path| CaptureArtifact { path }))
    }
}

#[derive(Debug, Clone, Copy)]
enum SyncMode {
    Normal,
    FailAtEnd,
    CancelAtEnd,
    WrongObserver,
}

#[derive(Debug)]
struct MockSynchronizer {
    mode: SyncMode,
}

#[async_trait]
impl PlaybackSynchronizer for MockSynchronizer {
    async fn confirm_demo_ready(
        &self,
        _demo_path: &Path,
        _timeout: Duration,
        _cancellation: &ProcessCancellation,
    ) -> RecordingResult<()> {
        Ok(())
    }

    async fn confirm_tick(
        &self,
        _tick: u64,
        _timeout: Duration,
        _cancellation: &ProcessCancellation,
    ) -> RecordingResult<()> {
        Ok(())
    }

    async fn confirm_observer(
        &self,
        player_id: &str,
        _timeout: Duration,
        _cancellation: &ProcessCancellation,
    ) -> RecordingResult<()> {
        if matches!(self.mode, SyncMode::WrongObserver) {
            Err(RecordingError::ObserverMismatch {
                expected: player_id.to_owned(),
                actual: "another-player".to_owned(),
            })
        } else {
            Ok(())
        }
    }

    async fn wait_until_tick(
        &self,
        _tick: u64,
        _tick_rate: f64,
        _timeout: Duration,
        cancellation: &ProcessCancellation,
    ) -> RecordingResult<()> {
        match self.mode {
            SyncMode::Normal | SyncMode::WrongObserver => Ok(()),
            SyncMode::FailAtEnd => Err(RecordingError::Preflight(
                "playback evidence failed".to_owned(),
            )),
            SyncMode::CancelAtEnd => {
                cancellation.cancel();
                Err(RecordingError::Cancelled {
                    stage: "segment end tick",
                })
            }
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct MockRecovery {
    clean: bool,
}

impl RecoveryGate for MockRecovery {
    fn recovery_status(&self) -> RecordingResult<RecoveryStatus> {
        if self.clean {
            Ok(RecoveryStatus::Clean)
        } else {
            Ok(RecoveryStatus::Pending {
                transaction_id: Uuid::nil(),
                restorable: true,
                files: Vec::new(),
            })
        }
    }
}

struct Fixture {
    _root: tempfile::TempDir,
    config: EngineConfig,
    segment: SegmentPlan,
    capture_output: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let executable = root.path().join("cs2.exe");
        let demo = root.path().join("match.dem");
        let output = root.path().join("managed");
        let capture_output = root.path().join("capture.mkv");
        fs::write(&executable, b"stub").unwrap();
        fs::write(&demo, b"PBDEMS2 payload").unwrap();
        fs::create_dir(&output).unwrap();
        fs::write(&capture_output, b"recorded-video").unwrap();
        Self {
            config: EngineConfig::new(executable, output),
            segment: SegmentPlan {
                demo_id: Uuid::new_v4(),
                demo_path: demo,
                title: "Round highlight".to_owned(),
                player_id: "76561198000000000".to_owned(),
                player_name: Some("Player".to_owned()),
                spectator_slot: None,
                verified_total_ticks: None,
                recordable_end_tick: None,
                start_tick: 100,
                end_tick: 164,
                tick_rate: 64.0,
                output_file_name: "segment-a.mkv".to_owned(),
                category: "highlight".to_owned(),
                tags: vec!["test".to_owned()],
                metadata: json!({"fixture": true}),
            },
            capture_output,
            _root: root,
        }
    }

    fn engine(
        &self,
        mode: SyncMode,
        output: Option<PathBuf>,
    ) -> RecordingEngine<MockGame, MockCapture, MockSynchronizer, MockRecovery> {
        RecordingEngine::new(
            self.config.clone(),
            MockGame::default(),
            MockCapture {
                active: false,
                output,
                starts: 0,
                stops: 0,
                fail_start: false,
            },
            MockSynchronizer { mode },
            MockRecovery { clean: true },
        )
    }
}

#[tokio::test]
async fn records_multiple_segments_with_one_launched_process() {
    let fixture = Fixture::new();
    let mut first = fixture.segment.clone();
    first.metadata = json!({"capture": {
        "show_radar": false,
        "radar_restore_visible": true,
        "mute_voice": true,
        "voice_restore_volume": 0.42,
        "camera_fov": 105.0,
        "camera_fov_restore": 90.0,
        "viewmodel_fov": 60.0,
        "viewmodel_fov_restore": 68.0,
        "flash_alpha": 96,
        "flash_alpha_restore": 255,
        "grenade_trajectory": true,
        "grenade_trajectory_restore": false,
        "show_hud": false,
        "hud_restore_visible": true,
        "isolate_target_voice": true,
        "voice_participants": ["76561198000000000", "76561198000000001"],
    }});
    let mut second = fixture.segment.clone();
    second.output_file_name = "segment-b.mkv".to_owned();
    second.start_tick = 200;
    second.end_tick = 264;
    let mut engine = fixture.engine(SyncMode::Normal, Some(fixture.capture_output.clone()));

    let clips = engine
        .record_segments(&[first, second], &ProcessCancellation::default())
        .await
        .unwrap();

    assert_eq!(clips.len(), 2);
    assert_eq!(engine.game.launches.load(Ordering::SeqCst), 1);
    assert_eq!(engine.capture.starts, 2);
    assert_eq!(engine.capture.stops, 2);
    assert!(Path::new(&clips[0].path).is_file());
    assert!(Path::new(&clips[1].path).is_file());
    assert_eq!(
        engine
            .game
            .commands
            .lock()
            .unwrap()
            .iter()
            .filter(|command| matches!(command, ConsoleCommand::PlayDemo(_)))
            .count(),
        2
    );
    let commands = engine.game.commands.lock().unwrap();
    assert!(commands.contains(&ConsoleCommand::RadarVisibility(false)));
    assert!(commands.contains(&ConsoleCommand::RadarVisibility(true)));
    assert!(commands.contains(&ConsoleCommand::VoiceVolume(0.0)));
    assert!(commands.contains(&ConsoleCommand::VoiceVolume(0.42)));
    assert!(commands.contains(&ConsoleCommand::CameraFov(105.0)));
    assert!(commands.contains(&ConsoleCommand::CameraFov(90.0)));
    assert!(commands.contains(&ConsoleCommand::ViewmodelFov(60.0)));
    assert!(commands.contains(&ConsoleCommand::ViewmodelFov(68.0)));
    assert!(commands.contains(&ConsoleCommand::FlashAlpha(96)));
    assert!(commands.contains(&ConsoleCommand::FlashAlpha(255)));
    assert!(commands.contains(&ConsoleCommand::GrenadeTrajectory(true)));
    assert!(commands.contains(&ConsoleCommand::GrenadeTrajectory(false)));
    assert!(commands.contains(&ConsoleCommand::HudVisibility(false)));
    assert!(commands.contains(&ConsoleCommand::HudVisibility(true)));
    assert!(commands.contains(&ConsoleCommand::VoicePlayerVolume {
        player_id: "76561198000000001".to_owned(),
        volume: 0.0,
    }));
    assert!(commands.contains(&ConsoleCommand::VoicePlayerVolume {
        player_id: "76561198000000001".to_owned(),
        volume: 0.42,
    }));
}

#[tokio::test]
async fn capture_mutations_require_explicit_restore_values_during_preflight() {
    let fixture = Fixture::new();
    let mut segment = fixture.segment.clone();
    segment.metadata = json!({"capture": {
        "show_radar": false,
        "mute_voice": true,
    }});
    let mut engine = fixture.engine(SyncMode::Normal, Some(fixture.capture_output.clone()));

    let error = engine
        .preflight(std::slice::from_ref(&segment))
        .await
        .expect_err("restore metadata must be required");

    assert!(matches!(error, RecordingError::InvalidInput(_)));
    assert_eq!(engine.game.commands.lock().unwrap().len(), 0);
    assert_eq!(engine.capture.starts, 0);
}

#[tokio::test]
async fn playback_error_after_start_always_stops_capture() {
    let fixture = Fixture::new();
    let mut engine = fixture.engine(SyncMode::FailAtEnd, Some(fixture.capture_output.clone()));
    let result = engine
        .record_segments(
            std::slice::from_ref(&fixture.segment),
            &ProcessCancellation::default(),
        )
        .await;
    assert!(result.is_err());
    assert_eq!(engine.capture.starts, 1);
    assert_eq!(engine.capture.stops, 1);
    assert!(!engine.capture.active);
}

#[tokio::test]
async fn ambiguous_start_failure_still_attempts_capture_stop() {
    let fixture = Fixture::new();
    let mut engine = fixture.engine(SyncMode::Normal, Some(fixture.capture_output.clone()));
    engine.capture.fail_start = true;
    let result = engine
        .record_segments(
            std::slice::from_ref(&fixture.segment),
            &ProcessCancellation::default(),
        )
        .await;
    assert!(result.is_err());
    assert_eq!(engine.capture.starts, 1);
    assert_eq!(engine.capture.stops, 1);
    assert!(!engine.capture.active);
}

#[tokio::test]
async fn cancellation_after_start_always_stops_capture() {
    let fixture = Fixture::new();
    let mut engine = fixture.engine(SyncMode::CancelAtEnd, Some(fixture.capture_output.clone()));
    let cancellation = ProcessCancellation::default();
    let result = engine
        .record_segments(std::slice::from_ref(&fixture.segment), &cancellation)
        .await;
    assert!(matches!(result, Err(RecordingError::Cancelled { .. })));
    assert!(cancellation.is_cancelled());
    assert_eq!(engine.capture.stops, 1);
    assert!(!engine.capture.active);
}

#[tokio::test]
async fn wrong_observer_is_rejected_before_recording() {
    let fixture = Fixture::new();
    let mut engine = fixture.engine(
        SyncMode::WrongObserver,
        Some(fixture.capture_output.clone()),
    );
    let result = engine
        .record_segments(
            std::slice::from_ref(&fixture.segment),
            &ProcessCancellation::default(),
        )
        .await;
    assert!(matches!(
        result,
        Err(RecordingError::ObserverMismatch { .. })
    ));
    assert_eq!(engine.capture.starts, 0);
    assert_eq!(engine.capture.stops, 0);
}

#[tokio::test]
async fn missing_capture_artifact_is_an_explicit_error() {
    let fixture = Fixture::new();
    let mut engine = fixture.engine(SyncMode::Normal, None);
    let result = engine
        .record_segments(
            std::slice::from_ref(&fixture.segment),
            &ProcessCancellation::default(),
        )
        .await;
    assert!(matches!(result, Err(RecordingError::OutputMissing)));
    assert_eq!(engine.capture.stops, 1);
}

#[tokio::test]
async fn pending_recovery_fails_preflight_without_external_actions() {
    let fixture = Fixture::new();
    let mut engine = RecordingEngine::new(
        fixture.config.clone(),
        MockGame::default(),
        MockCapture {
            active: false,
            output: Some(fixture.capture_output.clone()),
            starts: 0,
            stops: 0,
            fail_start: false,
        },
        MockSynchronizer {
            mode: SyncMode::Normal,
        },
        MockRecovery { clean: false },
    );
    assert!(matches!(
        engine
            .preflight(std::slice::from_ref(&fixture.segment))
            .await,
        Err(RecordingError::RecoveryPending)
    ));
    assert_eq!(engine.capture.starts, 0);
    assert_eq!(engine.game.launches.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn active_capture_fails_preflight_without_launching_cs2() {
    let fixture = Fixture::new();
    let mut engine = fixture.engine(SyncMode::Normal, Some(fixture.capture_output.clone()));
    engine.capture.active = true;
    let error = engine
        .preflight(std::slice::from_ref(&fixture.segment))
        .await
        .expect_err("an active capture must fail preflight");
    assert!(error.is_capture_busy());
    assert_eq!(engine.capture.starts, 0);
    assert_eq!(engine.game.launches.load(Ordering::SeqCst), 0);
}
