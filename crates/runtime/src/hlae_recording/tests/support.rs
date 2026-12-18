use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};

use async_trait::async_trait;
use chrono::Utc;
use serde_json::Value;
use sha2::Digest as _;
use uuid::Uuid;
use vibe_cs_domain::{
    AppConfig, DemoRecord, DemoStatus, DomainError, HlaeCameraStyle, JobStatus, RecordingJob,
    RecordingRequest, ReplayFrame, ReplayPlayer,
};
use vibe_cs_hlae::{
    CaptureLayers, CaptureSettings, HlaeBundleLaunchInputs, HlaeDiscoverySource, HlaeInstallation,
    LaunchResolution,
};
use vibe_cs_recording::SegmentPlan;

use crate::{
    PreparedRecording, RecordingCancellation, RecordingProgressSink, RuntimeHlaeCaptureProgram,
    RuntimeHlaeSessionError, RuntimeHlaeSessionRequest,
};

use super::super::backend::HlaeRecordingBackend;
use super::super::runner::{HlaeLaunchEnvironment, HlaeRecordingSessionResult, HlaeSessionRunner};

pub(super) fn fixture() -> (tempfile::TempDir, PreparedRecording) {
    let directory = tempfile::tempdir().expect("temporary HLAE recording fixture");
    let demo_path = directory.path().join("major.dem");
    std::fs::write(&demo_path, b"PBDEMS2 fixture").expect("demo fixture");
    let demo_id = Uuid::new_v4();
    let now = Utc::now();
    let request = RecordingRequest {
        id: Some(Uuid::new_v4()),
        demo_id,
        highlight_id: None,
        player_id: "76561197960690195".to_owned(),
        title: "FalleN R20".to_owned(),
        start_tick: 1_000,
        end_tick: 1_320,
        pre_roll_seconds: 0.0,
        post_roll_seconds: 0.0,
        victim_pov: false,
        camera_style: HlaeCameraStyle::default(),
        camera_keys: Vec::new(),
        presentation: None,
    };
    let segment = SegmentPlan {
        demo_id,
        demo_path: demo_path.clone(),
        title: request.title.clone(),
        player_id: request.player_id.clone(),
        player_name: Some("FalleN".to_owned()),
        spectator_slot: Some(7),
        verified_total_ticks: Some(4_096),
        recordable_end_tick: Some(4_096),
        start_tick: request.start_tick,
        end_tick: request.end_tick,
        tick_rate: 64.0,
        output_file_name: "fallen-r20.mp4".to_owned(),
        category: "multi-kill".to_owned(),
        tags: vec!["4k".to_owned()],
        metadata: Value::Null,
    };
    (
        directory,
        PreparedRecording {
            job_id: Uuid::new_v4(),
            item_index: 0,
            request,
            demo: DemoRecord {
                id: demo_id,
                path: demo_path.to_string_lossy().into_owned(),
                file_name: "major.dem".to_owned(),
                display_name: "Major".to_owned(),
                source: "test".to_owned(),
                status: DemoStatus::Ready,
                map_name: Some("de_mirage".to_owned()),
                match_date: None,
                duration_seconds: Some(64.0),
                total_rounds: Some(21),
                team_a_name: None,
                team_b_name: None,
                team_a_score: None,
                team_b_score: None,
                player_names: vec!["FalleN".to_owned()],
                remark: String::new(),
                content_sha256: Some(hex::encode(sha2::Sha256::digest(b"PBDEMS2 fixture"))),
                file_size: 16,
                created_at: now,
                updated_at: now,
            },
            segment,
            replay_frames: Vec::new(),
        },
    )
}

pub(super) fn cinematic_fixture() -> (tempfile::TempDir, PreparedRecording) {
    let (directory, mut item) = fixture();
    item.request.camera_style = HlaeCameraStyle::Crane;
    item.replay_frames = [1_000, 1_106, 1_213, 1_320]
        .into_iter()
        .enumerate()
        .map(|(index, tick)| ReplayFrame {
            tick,
            players: vec![ReplayPlayer {
                pitch: 0.0,
                id: item.segment.player_id.clone(),
                name: "FalleN".to_owned(),
                team: "T".to_owned(),
                position: [
                    f64::from(u32::try_from(index).expect("fixture frame index fits u32")) * 16.0,
                    32.0,
                    4.0,
                ],
                yaw: 90.0,
                health: 100,
                armor: 100,
                alive: true,
                weapon: "ak47".to_owned(),
                input: None,
                side: Some(vibe_cs_domain::ReplaySide::T),
                character: None,
                duck: 0.0,
                weapon_item: None,
                weapon_paint: None,
                pose: None,
                view: None,
                motion: None,
                inventory: None,
            }],
            projectiles: Vec::new(),
            weapon_fires: Vec::new(),
            bomb: None,
        })
        .collect();
    (directory, item)
}

pub(super) fn capture() -> CaptureSettings {
    CaptureSettings {
        fps: 60,
        width: 1_920,
        height: 1_080,
        record_wav: true,
        layers: CaptureLayers::default(),
    }
}

pub(super) fn ignored_progress() -> RecordingProgressSink {
    crate::recording_progress::recording_progress_channel().0
}

pub(super) fn orphaned_recording_job(item: &PreparedRecording) -> RecordingJob {
    let now = Utc::now();
    RecordingJob {
        id: item.job_id,
        retry_of: None,
        status: JobStatus::Running,
        items: vec![item.request.clone()],
        current_index: item.item_index,
        progress: 0.5,
        message: "recording.stage.capturing".to_owned(),
        outputs: Vec::new(),
        error_code: None,
        created_at: now,
        updated_at: now,
    }
}

#[derive(Debug, Default)]
pub(super) struct FakeSessionRunner {
    pub(super) observed: Mutex<Vec<(String, u8, u32, u32)>>,
}

#[async_trait]
impl HlaeSessionRunner for FakeSessionRunner {
    async fn run(
        &self,
        request: RuntimeHlaeSessionRequest,
        _progress: RecordingProgressSink,
    ) -> Result<HlaeRecordingSessionResult, RuntimeHlaeSessionError> {
        let RuntimeHlaeCaptureProgram::PlayerPov(plan) = &request.capture_program else {
            panic!("recording queue must issue a player POV plan");
        };
        self.observed.lock().expect("observed requests").push((
            plan.player_id.clone(),
            plan.spectator_slot,
            request.verified_total_ticks,
            request.max_end_overshoot_ticks,
        ));
        let observed_end_tick = u32::try_from(plan.end_tick).expect("fixture end tick")
            + request.max_end_overshoot_ticks.min(1);
        std::fs::write(&request.output_mp4, b"verified-native-mp4").expect("fake native output");
        Ok(HlaeRecordingSessionResult {
            output_path: request.output_mp4,
            output_bytes: 19,
            frame_count: 300,
            duration_100ns: 50_000_000,
            manifest_path: request
                .managed_job_root
                .join("vibe_cs_session_manifest.json"),
            loader_process_id: 100,
            game_process_id: 200,
            observed_start_tick: 1_001,
            observed_end_tick,
            observer_steam_id64: Some(76_561_197_960_690_195),
            observer_mode_raw: Some(2),
            observer_verified_before_capture_tick: Some(1_000),
            observer_verified_at_capture_stop_tick: Some(observed_end_tick),
            audio_stream_included: true,
        })
    }
}

#[derive(Debug)]
pub(super) struct InjectedErrorSessionRunner {
    error: Mutex<Option<RuntimeHlaeSessionError>>,
}

impl InjectedErrorSessionRunner {
    pub(super) fn new(error: RuntimeHlaeSessionError) -> Self {
        Self {
            error: Mutex::new(Some(error)),
        }
    }
}

#[async_trait]
impl HlaeSessionRunner for InjectedErrorSessionRunner {
    async fn run(
        &self,
        _request: RuntimeHlaeSessionRequest,
        _progress: RecordingProgressSink,
    ) -> Result<HlaeRecordingSessionResult, RuntimeHlaeSessionError> {
        Err(self
            .error
            .lock()
            .expect("injected session error")
            .take()
            .expect("injected session error may be consumed only once"))
    }
}

#[derive(Debug)]
pub(super) struct FakeLaunchEnvironment {
    pub(super) root: PathBuf,
}

impl HlaeLaunchEnvironment for FakeLaunchEnvironment {
    fn resolve(
        &self,
        _config: &AppConfig,
        resolution: LaunchResolution,
    ) -> Result<HlaeBundleLaunchInputs, DomainError> {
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

pub(super) async fn record_with_session_error(error: RuntimeHlaeSessionError) -> DomainError {
    let (directory, item) = fixture();
    let backend = HlaeRecordingBackend::with_dependencies(
        directory.path().to_path_buf(),
        Arc::new(InjectedErrorSessionRunner::new(error)),
        Arc::new(FakeLaunchEnvironment {
            root: directory.path().to_path_buf(),
        }),
    );

    backend
        .record_for_test(
            &AppConfig::default(),
            &item,
            &RecordingCancellation::default(),
            &ignored_progress(),
        )
        .await
        .expect_err("injected HLAE session failure must reach the recording boundary")
}
