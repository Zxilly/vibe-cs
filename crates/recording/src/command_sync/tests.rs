use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, AtomicUsize, Ordering},
    time::Duration,
};

use async_trait::async_trait;
use vibe_cs_platform_windows::{ConsoleCommand, ProcessCancellation, ProcessInfo};

use super::*;
use crate::{GameController, LaunchPolicy};

#[derive(Debug, Default)]
struct FakeGame;

#[async_trait]
impl GameController for FakeGame {
    fn discover_cs2(&self) -> RecordingResult<Vec<ProcessInfo>> {
        Ok(Vec::new())
    }

    async fn launch_cs2(
        &self,
        _executable: &Path,
        _policy: LaunchPolicy,
        _timeout: Duration,
        _cancellation: &ProcessCancellation,
    ) -> RecordingResult<u32> {
        Ok(7)
    }

    fn send_command(&self, _process_id: u32, _command: &ConsoleCommand) -> RecordingResult<()> {
        Ok(())
    }
}

#[derive(Debug, Default)]
struct FakeClock {
    nanoseconds: AtomicU64,
}

#[async_trait]
impl MonotonicClock for FakeClock {
    fn now(&self) -> Duration {
        Duration::from_nanos(self.nanoseconds.load(Ordering::SeqCst))
    }

    async fn sleep(&self, duration: Duration) {
        let nanoseconds = u64::try_from(duration.as_nanos()).unwrap_or(u64::MAX);
        self.nanoseconds.fetch_add(nanoseconds, Ordering::SeqCst);
        tokio::task::yield_now().await;
    }
}

#[derive(Debug)]
struct AdvancingHeartbeatSource {
    sequence: AtomicU64,
    observer: String,
    calls: AtomicUsize,
    cancellation: Option<(ProcessCancellation, usize)>,
}

#[async_trait]
impl PlaybackSnapshotSource for AdvancingHeartbeatSource {
    async fn snapshot(&self) -> RecordingResult<Option<PlaybackSnapshot>> {
        let calls = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
        if let Some((cancellation, cancel_at)) = &self.cancellation
            && calls >= *cancel_at
        {
            cancellation.cancel();
        }
        Ok(Some(PlaybackSnapshot {
            sequence: self.sequence.fetch_add(1, Ordering::SeqCst) + 1,
            ready: true,
            demo_path: None,
            tick: None,
            observed_player_id: Some(self.observer.clone()),
        }))
    }
}

#[derive(Debug)]
struct FixedHeartbeatSource {
    observer: String,
}

#[async_trait]
impl PlaybackSnapshotSource for FixedHeartbeatSource {
    async fn snapshot(&self) -> RecordingResult<Option<PlaybackSnapshot>> {
        Ok(Some(PlaybackSnapshot {
            sequence: 1,
            ready: true,
            demo_path: None,
            tick: None,
            observed_player_id: Some(self.observer.clone()),
        }))
    }
}

fn issue_commands(
    controller: &CommandEvidenceGameController<FakeGame>,
    demo: &Path,
    timescale: f64,
) {
    for command in [
        ConsoleCommand::PlayDemo(demo.to_path_buf()),
        ConsoleCommand::Pause,
        ConsoleCommand::GoToTick(100),
        ConsoleCommand::SpectatePlayer("player-1".to_owned()),
        ConsoleCommand::Timescale(timescale),
        ConsoleCommand::Resume,
    ] {
        controller.send_command(7, &command).unwrap();
    }
}

fn advancing_source(observer: &str) -> AdvancingHeartbeatSource {
    AdvancingHeartbeatSource {
        sequence: AtomicU64::new(0),
        observer: observer.to_owned(),
        calls: AtomicUsize::new(0),
        cancellation: None,
    }
}

async fn confirm_start<S, C>(
    synchronizer: &CommandAcknowledgedPlaybackSynchronizer<S, C>,
    demo: &Path,
    cancellation: &ProcessCancellation,
) where
    S: PlaybackSnapshotSource,
    C: MonotonicClock,
{
    synchronizer
        .confirm_demo_ready(demo, Duration::from_secs(1), cancellation)
        .await
        .unwrap();
    synchronizer
        .confirm_tick(100, Duration::from_secs(1), cancellation)
        .await
        .unwrap();
    synchronizer
        .confirm_observer("player-1", Duration::from_secs(1), cancellation)
        .await
        .unwrap();
}

#[tokio::test]
async fn command_evidence_and_fresh_heartbeats_complete_a_segment() {
    let evidence = CommandEvidenceStore::default();
    let game = CommandEvidenceGameController::new(FakeGame, evidence.clone());
    let demo = PathBuf::from("C:\\demos\\match.dem");
    issue_commands(&game, &demo, 1.0);
    let synchronizer = CommandAcknowledgedPlaybackSynchronizer::with_clock(
        evidence,
        advancing_source("player-1"),
        FakeClock::default(),
    )
    .with_limits(Duration::from_millis(10), Duration::from_millis(100))
    .unwrap();
    let cancellation = ProcessCancellation::default();
    confirm_start(&synchronizer, &demo, &cancellation).await;
    synchronizer
        .wait_until_tick(200, 100.0, Duration::from_secs(2), &cancellation)
        .await
        .unwrap();
}

#[tokio::test]
async fn unchanged_heartbeat_cannot_acknowledge_playdemo() {
    let evidence = CommandEvidenceStore::default();
    let game = CommandEvidenceGameController::new(FakeGame, evidence.clone());
    let demo = PathBuf::from("C:\\demos\\match.dem");
    game.send_command(7, &ConsoleCommand::PlayDemo(demo.clone()))
        .unwrap();
    let synchronizer = CommandAcknowledgedPlaybackSynchronizer::with_clock(
        evidence,
        FixedHeartbeatSource {
            observer: "player-1".to_owned(),
        },
        FakeClock::default(),
    )
    .with_limits(Duration::from_millis(10), Duration::from_millis(100))
    .unwrap();
    assert!(matches!(
        synchronizer
            .confirm_demo_ready(
                &demo,
                Duration::from_millis(30),
                &ProcessCancellation::default()
            )
            .await,
        Err(RecordingError::Timeout { .. })
    ));
}

#[tokio::test]
async fn observer_still_requires_an_exact_gsi_match() {
    let evidence = CommandEvidenceStore::default();
    let game = CommandEvidenceGameController::new(FakeGame, evidence.clone());
    let demo = PathBuf::from("C:\\demos\\match.dem");
    issue_commands(&game, &demo, 1.0);
    let synchronizer = CommandAcknowledgedPlaybackSynchronizer::with_clock(
        evidence,
        advancing_source("wrong-player"),
        FakeClock::default(),
    )
    .with_limits(Duration::from_millis(10), Duration::from_millis(100))
    .unwrap();
    let cancellation = ProcessCancellation::default();
    synchronizer
        .confirm_demo_ready(&demo, Duration::from_secs(1), &cancellation)
        .await
        .unwrap();
    synchronizer
        .confirm_tick(100, Duration::from_secs(1), &cancellation)
        .await
        .unwrap();
    assert!(matches!(
        synchronizer
            .confirm_observer("player-1", Duration::from_millis(30), &cancellation)
            .await,
        Err(RecordingError::ObserverMismatch { .. })
    ));
}

#[tokio::test]
async fn segment_clock_is_cooperatively_cancellable() {
    let evidence = CommandEvidenceStore::default();
    let game = CommandEvidenceGameController::new(FakeGame, evidence.clone());
    let demo = PathBuf::from("C:\\demos\\match.dem");
    issue_commands(&game, &demo, 1.0);
    let cancellation = ProcessCancellation::default();
    let source = AdvancingHeartbeatSource {
        cancellation: Some((cancellation.clone(), 9)),
        ..advancing_source("player-1")
    };
    let synchronizer =
        CommandAcknowledgedPlaybackSynchronizer::with_clock(evidence, source, FakeClock::default())
            .with_limits(Duration::from_millis(10), Duration::from_millis(100))
            .unwrap();
    confirm_start(&synchronizer, &demo, &cancellation).await;
    assert!(matches!(
        synchronizer
            .wait_until_tick(10_000, 100.0, Duration::from_secs(200), &cancellation)
            .await,
        Err(RecordingError::Cancelled { .. })
    ));
}

#[tokio::test]
async fn double_timescale_halves_the_monotonic_wait() {
    let evidence = CommandEvidenceStore::default();
    let game = CommandEvidenceGameController::new(FakeGame, evidence.clone());
    let demo = PathBuf::from("C:\\demos\\match.dem");
    issue_commands(&game, &demo, 2.0);
    let synchronizer = CommandAcknowledgedPlaybackSynchronizer::with_clock(
        evidence,
        advancing_source("player-1"),
        FakeClock::default(),
    )
    .with_limits(Duration::from_millis(10), Duration::from_millis(100))
    .unwrap();
    let cancellation = ProcessCancellation::default();
    confirm_start(&synchronizer, &demo, &cancellation).await;
    synchronizer
        .wait_until_tick(200, 100.0, Duration::from_secs(1), &cancellation)
        .await
        .unwrap();
    let elapsed = synchronizer.clock.now();
    assert!(elapsed >= Duration::from_millis(500));
    assert!(elapsed < Duration::from_millis(520));
}
