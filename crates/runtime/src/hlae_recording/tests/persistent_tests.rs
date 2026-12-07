use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use async_trait::async_trait;
use uuid::Uuid;
use vibe_cs_domain::{AppConfig, DomainError};

use crate::{
    RecordingBackend, RecordingCancellation, RecordingProgressSink, RuntimeHlaeCaptureProgram,
    RuntimeHlaeSessionError, RuntimeHlaeSessionRequest,
};

use super::super::backend::HlaeRecordingBackend;
use super::super::lease::{ManagedHlaeArtifactLeaseDocument, ManagedHlaeArtifactLeaseState};
use super::super::runner::{HlaeRecordingSessionResult, HlaeSessionJobContract, HlaeSessionRunner};
use super::support::{FakeLaunchEnvironment, FakeSessionRunner, fixture, ignored_progress};

#[derive(Debug, Clone, PartialEq, Eq)]
enum PersistentSessionTrace {
    Opened {
        job_id: Uuid,
        take_count: usize,
    },
    DemoLoaded(PathBuf),
    Seek {
        take_index: usize,
        target_tick: u32,
    },
    Observer {
        take_index: usize,
        steam_id64: String,
    },
    RawCapture {
        take_index: usize,
    },
    Mp4Published {
        take_index: usize,
    },
    DatabaseAck {
        take_index: usize,
    },
    TakeFailed {
        take_index: usize,
    },
    Aborted {
        job_id: Uuid,
    },
    Closed {
        job_id: Uuid,
    },
}

#[derive(Debug, Default)]
struct PersistentTracerState {
    active_job: Option<Uuid>,
    next_take: usize,
    acknowledged_takes: usize,
    session_roots: Vec<PathBuf>,
    events: Vec<PersistentSessionTrace>,
}

#[derive(Debug, Default)]
struct PersistentTracerSessionRunner {
    state: Mutex<PersistentTracerState>,
    fail_take: Option<usize>,
}

#[async_trait]
impl HlaeSessionRunner for PersistentTracerSessionRunner {
    async fn begin_job(
        &self,
        contract: HlaeSessionJobContract,
    ) -> Result<(), RuntimeHlaeSessionError> {
        let demo = contract.shared_demo.ok_or({
            RuntimeHlaeSessionError::Protocol(
                vibe_cs_hlae::HlaeSessionProtocolError::InvalidHostTransition,
            )
        })?;
        assert_eq!(contract.verified_total_ticks, Some(4_096));
        assert!(contract.persistent_pov);
        let mut state = self.state.lock().expect("persistent tracer state");
        assert!(state.active_job.replace(contract.job_id).is_none());
        state.events.push(PersistentSessionTrace::Opened {
            job_id: contract.job_id,
            take_count: contract.take_count,
        });
        state.events.push(PersistentSessionTrace::DemoLoaded(demo));
        Ok(())
    }

    async fn run(
        &self,
        request: RuntimeHlaeSessionRequest,
        _progress: RecordingProgressSink,
    ) -> Result<HlaeRecordingSessionResult, RuntimeHlaeSessionError> {
        let RuntimeHlaeCaptureProgram::PlayerPov(plan) = &request.capture_program else {
            panic!("recording queue must issue a player POV plan");
        };
        let take_index = {
            let mut state = self.state.lock().expect("persistent tracer state");
            state.session_roots.push(request.managed_job_root.clone());
            assert!(
                state.active_job.is_some(),
                "one shared session must be open"
            );
            assert_eq!(
                state.next_take, state.acknowledged_takes,
                "take N+1 must wait for take N database acknowledgement"
            );
            let take_index = state.next_take;
            state.next_take += 1;
            if self.fail_take == Some(take_index) {
                state
                    .events
                    .push(PersistentSessionTrace::TakeFailed { take_index });
                return Err(RuntimeHlaeSessionError::Protocol(
                    vibe_cs_hlae::HlaeSessionProtocolError::InvalidBridgeTransition,
                ));
            }
            state.events.extend([
                PersistentSessionTrace::Seek {
                    take_index,
                    target_tick: u32::try_from(plan.start_tick - plan.pre_roll_ticks)
                        .expect("bounded seek"),
                },
                PersistentSessionTrace::Observer {
                    take_index,
                    steam_id64: plan.player_id.clone(),
                },
                PersistentSessionTrace::RawCapture { take_index },
                PersistentSessionTrace::Mp4Published { take_index },
            ]);
            take_index
        };
        std::fs::write(
            &request.output_mp4,
            format!("verified-native-mp4-{take_index}"),
        )
        .expect("fake native output");
        let output_bytes = std::fs::metadata(&request.output_mp4)
            .expect("fake output metadata")
            .len();
        Ok(HlaeRecordingSessionResult {
            output_path: request.output_mp4,
            output_bytes,
            frame_count: 300,
            duration_100ns: 50_000_000,
            manifest_path: request
                .managed_job_root
                .join("vibe_cs_session_manifest.json"),
            loader_process_id: 100,
            game_process_id: 200,
            observed_start_tick: u32::try_from(plan.start_tick).expect("start tick"),
            observed_end_tick: u32::try_from(plan.end_tick).expect("end tick"),
            observer_steam_id64: Some(plan.player_id.parse().expect("SteamID64")),
            observer_mode_raw: Some(2),
            observer_verified_before_capture_tick: Some(
                u32::try_from(plan.start_tick).expect("start tick"),
            ),
            observer_verified_at_capture_stop_tick: Some(
                u32::try_from(plan.end_tick).expect("end tick"),
            ),
            audio_stream_included: true,
        })
    }

    async fn acknowledge_published_take(
        &self,
        job_id: Uuid,
        take_index: usize,
    ) -> Result<(), RuntimeHlaeSessionError> {
        let mut state = self.state.lock().expect("persistent tracer state");
        assert_eq!(state.active_job, Some(job_id));
        assert_eq!(take_index, state.acknowledged_takes);
        state.acknowledged_takes += 1;
        state
            .events
            .push(PersistentSessionTrace::DatabaseAck { take_index });
        Ok(())
    }

    async fn finish_job(&self, job_id: Uuid) -> Result<(), RuntimeHlaeSessionError> {
        let mut state = self.state.lock().expect("persistent tracer state");
        if state.active_job.take() == Some(job_id) {
            state.events.push(PersistentSessionTrace::Closed { job_id });
        }
        Ok(())
    }

    async fn abort_job(&self, job_id: Uuid) -> Result<(), RuntimeHlaeSessionError> {
        let mut state = self.state.lock().expect("persistent tracer state");
        assert_eq!(state.active_job.take(), Some(job_id));
        state
            .events
            .push(PersistentSessionTrace::Aborted { job_id });
        Ok(())
    }
}

#[tokio::test]
async fn session_takes_share_one_demo_session_and_advance_only_after_database_ack() {
    let (directory, first) = fixture();
    let mut second = first.clone();
    second.item_index = 1;
    second.request.id = Some(Uuid::new_v4());
    second.request.title = "FalleN R21".to_owned();
    second.request.start_tick = 1_400;
    second.request.end_tick = 1_720;
    second.segment.title = second.request.title.clone();
    second.segment.start_tick = second.request.start_tick;
    second.segment.end_tick = second.request.end_tick;
    second.segment.output_file_name = "fallen-r21.mp4".to_owned();
    let runner = Arc::new(PersistentTracerSessionRunner::default());
    let backend = HlaeRecordingBackend::with_dependencies(
        directory.path().to_path_buf(),
        runner.clone(),
        Arc::new(FakeLaunchEnvironment {
            root: directory.path().to_path_buf(),
        }),
    );
    let config = AppConfig::default();
    let items = vec![first.clone(), second.clone()];

    backend
        .begin_job(&config, &items)
        .await
        .expect("open one shared Demo session");
    for item in &items {
        let clip = backend
            .record(
                &config,
                item,
                &RecordingCancellation::default(),
                &ignored_progress(),
            )
            .await
            .expect("capture one take in the shared session");
        let lease_path = directory
            .path()
            .join(format!("hlae-leases/{}.json", item.job_id));
        let lease: ManagedHlaeArtifactLeaseDocument =
            serde_json::from_slice(&std::fs::read(&lease_path).expect("published take lease"))
                .expect("published take lease document");
        assert_eq!(
            lease.state,
            ManagedHlaeArtifactLeaseState::PublishedAwaitingCommit
        );
        backend
            .commit_recorded_clip(item.job_id, item.item_index, &clip)
            .await
            .expect("database acknowledgement advances the session");
        assert!(!lease_path.exists(), "exact take lease retires after ack");
    }
    backend
        .finish_job(first.job_id)
        .await
        .expect("close one shared Demo session");

    let state = runner.state.lock().expect("persistent tracer state");
    assert_eq!(state.acknowledged_takes, 2);
    assert_eq!(state.session_roots.len(), 2);
    assert_eq!(state.session_roots[0], state.session_roots[1]);
    assert_eq!(
        state.events,
        vec![
            PersistentSessionTrace::Opened {
                job_id: first.job_id,
                take_count: 2,
            },
            PersistentSessionTrace::DemoLoaded(first.segment.demo_path.clone()),
            PersistentSessionTrace::Seek {
                take_index: 0,
                target_tick: 872,
            },
            PersistentSessionTrace::Observer {
                take_index: 0,
                steam_id64: first.segment.player_id.clone(),
            },
            PersistentSessionTrace::RawCapture { take_index: 0 },
            PersistentSessionTrace::Mp4Published { take_index: 0 },
            PersistentSessionTrace::DatabaseAck { take_index: 0 },
            PersistentSessionTrace::Seek {
                take_index: 1,
                target_tick: 1_272,
            },
            PersistentSessionTrace::Observer {
                take_index: 1,
                steam_id64: second.segment.player_id.clone(),
            },
            PersistentSessionTrace::RawCapture { take_index: 1 },
            PersistentSessionTrace::Mp4Published { take_index: 1 },
            PersistentSessionTrace::DatabaseAck { take_index: 1 },
            PersistentSessionTrace::Closed {
                job_id: first.job_id,
            },
        ]
    );
}

#[tokio::test]
async fn second_take_failure_aborts_shared_session_without_rolling_back_first_take() {
    let (directory, first) = fixture();
    let mut second = first.clone();
    second.item_index = 1;
    second.request.id = Some(Uuid::new_v4());
    second.request.title = "FalleN R21".to_owned();
    second.request.start_tick = 1_400;
    second.request.end_tick = 1_720;
    second.segment.title = second.request.title.clone();
    second.segment.start_tick = second.request.start_tick;
    second.segment.end_tick = second.request.end_tick;
    second.segment.output_file_name = "fallen-r21.mp4".to_owned();
    let runner = Arc::new(PersistentTracerSessionRunner {
        state: Mutex::new(PersistentTracerState::default()),
        fail_take: Some(1),
    });
    let backend = HlaeRecordingBackend::with_dependencies(
        directory.path().to_path_buf(),
        runner.clone(),
        Arc::new(FakeLaunchEnvironment {
            root: directory.path().to_path_buf(),
        }),
    );
    let config = AppConfig::default();
    let items = vec![first.clone(), second.clone()];
    backend
        .begin_job(&config, &items)
        .await
        .expect("shared job");

    let first_clip = backend
        .record(
            &config,
            &first,
            &RecordingCancellation::default(),
            &ignored_progress(),
        )
        .await
        .expect("first take");
    backend
        .commit_recorded_clip(first.job_id, 0, &first_clip)
        .await
        .expect("first take durable ack");
    let error = backend
        .record(
            &config,
            &second,
            &RecordingCancellation::default(),
            &ignored_progress(),
        )
        .await
        .expect_err("second take crashes");
    assert!(error.to_string().contains("HLAE_PROTOCOL_FAILURE"));
    backend
        .finish_job(first.job_id)
        .await
        .expect("idempotent close after abort");

    assert!(
        Path::new(&first_clip.path).is_file(),
        "take1 remains published"
    );
    assert!(
        !directory.path().join("recordings/fallen-r21.mp4").exists(),
        "failed take2 is never published"
    );
    assert!(
        !directory
            .path()
            .join(format!("hlae-leases/{}.json", first.job_id))
            .exists(),
        "failed take2 lease is retired after fail-closed cleanup"
    );
    let state = runner.state.lock().expect("persistent tracer state");
    assert!(
        state
            .events
            .contains(&PersistentSessionTrace::DatabaseAck { take_index: 0 })
    );
    assert!(
        state
            .events
            .contains(&PersistentSessionTrace::TakeFailed { take_index: 1 })
    );
    assert!(state.events.contains(&PersistentSessionTrace::Aborted {
        job_id: first.job_id
    }));
    assert!(
        !state
            .events
            .contains(&PersistentSessionTrace::DatabaseAck { take_index: 1 })
    );
    assert!(!state.events.contains(&PersistentSessionTrace::Closed {
        job_id: first.job_id
    }));
}

#[tokio::test]
async fn duplicate_begin_never_replaces_the_original_immutable_job_binding() {
    let (directory, first) = fixture();
    let backend = HlaeRecordingBackend::with_dependencies(
        directory.path().to_path_buf(),
        Arc::new(FakeSessionRunner::default()),
        Arc::new(FakeLaunchEnvironment {
            root: directory.path().to_path_buf(),
        }),
    );
    let config = AppConfig::default();
    backend
        .begin_job(&config, std::slice::from_ref(&first))
        .await
        .expect("first immutable binding");
    let mut changed = first.clone();
    changed.segment.title = "changed after first begin".to_owned();

    let error = backend
        .begin_job(&config, std::slice::from_ref(&changed))
        .await
        .expect_err("duplicate begin must not replace the first binding");

    assert!(matches!(error, DomainError::Conflict(_)));
    assert_eq!(
        backend
            .job_context(first.job_id)
            .expect("original context remains")
            .clips[0]
            .binding,
        first
    );
    backend
        .finish_job(first.job_id)
        .await
        .expect("release original context");
}
