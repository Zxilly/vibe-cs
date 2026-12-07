use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use futures_util::{SinkExt as _, StreamExt as _};
use tokio_tungstenite::{connect_async, tungstenite::Message};
use vibe_cs_hlae::{
    CS2_OBSERVER_MODE_IN_EYE, HlaeBridgeEvent, HlaeBridgeMessage, HlaeCustomLoaderInvocation,
};
use vibe_cs_platform_windows::{PlatformError, ProcessCancellation};

use super::{
    super::{
        backends::{HlaeSessionProcess, HlaeSessionProcessLauncher, HlaeSteamClientReadiness},
        types::HlaeBridgeLaunchContext,
    },
    fakes_support::FakeProcess,
    write_test_tga,
};

#[derive(Debug)]
pub(super) struct FakeProcessLauncher {
    pub(super) closed: Arc<AtomicBool>,
    pub(super) loader_exit_code: Option<u32>,
}

#[derive(Debug)]
pub(super) struct PersistentFakeProcessLauncher {
    pub(super) closed: Arc<AtomicBool>,
    pub(super) launches: Arc<AtomicUsize>,
    pub(super) fail_second: bool,
}

#[async_trait]
impl HlaeSessionProcessLauncher for PersistentFakeProcessLauncher {
    async fn launch(
        &self,
        _invocation: &HlaeCustomLoaderInvocation,
        _expected_cs2_executable: &Path,
        _game_discovery_timeout: Duration,
        _cancellation: &ProcessCancellation,
        context: &HlaeBridgeLaunchContext,
    ) -> Result<Box<dyn HlaeSessionProcess>, PlatformError> {
        self.launches.fetch_add(1, Ordering::SeqCst);
        let context = context.clone();
        let fail_second = self.fail_second;
        tokio::spawn(async move {
            let (mut socket, _) = connect_async(&context.endpoint).await.unwrap();
            let first_take = context.capture_directory.join("take0000");
            fs::create_dir(&first_take).unwrap();
            write_test_tga(&first_take.join("00000.tga"), 320, 240);
            let mut sequence = 1_u64;
            let mut send = |event| {
                let bytes = HlaeBridgeMessage::new(&context.token, sequence, event)
                    .encode()
                    .unwrap();
                sequence += 1;
                bytes
            };
            let steam_id64 = context
                .expected_observer_steam_id64
                .clone()
                .expect("POV observer");
            for event in [
                HlaeBridgeEvent::Heartbeat,
                HlaeBridgeEvent::DemoLoaded {
                    demo_path: context.demo_path.to_string_lossy().into_owned(),
                    current_tick: context.seek_target_tick,
                    total_ticks: context.verified_total_ticks,
                },
                HlaeBridgeEvent::SeekRequested {
                    target_tick: context.seek_target_tick,
                },
                HlaeBridgeEvent::SeekCompleted {
                    current_tick: context.seek_target_tick,
                },
                HlaeBridgeEvent::ObserverVerified {
                    steam_id64: steam_id64.clone(),
                    observer_mode: CS2_OBSERVER_MODE_IN_EYE,
                    observed_tick: context.capture_start_tick,
                },
                HlaeBridgeEvent::CaptureStarted {
                    output_directory: first_take.to_string_lossy().into_owned(),
                    observed_tick: context.capture_start_tick,
                },
                HlaeBridgeEvent::ObserverVerified {
                    steam_id64: steam_id64.clone(),
                    observer_mode: CS2_OBSERVER_MODE_IN_EYE,
                    observed_tick: context.capture_end_tick,
                },
                HlaeBridgeEvent::CaptureStopped {
                    observed_tick: context.capture_end_tick,
                },
            ] {
                socket
                    .send(Message::Text(
                        String::from_utf8(send(event)).unwrap().into(),
                    ))
                    .await
                    .unwrap();
            }
            let advance = socket.next().await.unwrap().unwrap();
            let Message::Text(advance) = advance else {
                panic!("advance control must be text");
            };
            let advance: serde_json::Value =
                serde_json::from_str(advance.as_ref()).expect("advance JSON");
            assert_eq!(advance["sequence"], 1);
            assert_eq!(advance["control"]["kind"], "advance_take");
            assert_eq!(advance["control"]["takeIndex"], 1);
            if fail_second {
                let bytes = HlaeBridgeMessage::new(
                    &context.token,
                    sequence,
                    HlaeBridgeEvent::FailureReported {
                        reason: "injected second Take failure".to_owned(),
                    },
                )
                .encode()
                .unwrap();
                socket
                    .send(Message::Text(String::from_utf8(bytes).unwrap().into()))
                    .await
                    .unwrap();
                socket.close(None).await.unwrap();
                return;
            }
            let second_take = context.capture_directory.join("take0001");
            fs::create_dir(&second_take).unwrap();
            write_test_tga(&second_take.join("00000.tga"), 320, 240);
            let seek_tick = advance["control"]["seekTargetTick"].as_u64().unwrap();
            let start_tick = advance["control"]["captureStartTick"].as_u64().unwrap();
            let end_tick = advance["control"]["captureEndTick"].as_u64().unwrap();
            for event in [
                HlaeBridgeEvent::SeekRequested {
                    target_tick: u32::try_from(seek_tick).unwrap(),
                },
                HlaeBridgeEvent::SeekCompleted {
                    current_tick: u32::try_from(seek_tick).unwrap(),
                },
                HlaeBridgeEvent::ObserverVerified {
                    steam_id64: steam_id64.clone(),
                    observer_mode: CS2_OBSERVER_MODE_IN_EYE,
                    observed_tick: u32::try_from(start_tick).unwrap(),
                },
                HlaeBridgeEvent::CaptureStarted {
                    output_directory: second_take.to_string_lossy().into_owned(),
                    observed_tick: u32::try_from(start_tick).unwrap(),
                },
                HlaeBridgeEvent::ObserverVerified {
                    steam_id64: steam_id64.clone(),
                    observer_mode: CS2_OBSERVER_MODE_IN_EYE,
                    observed_tick: u32::try_from(end_tick).unwrap(),
                },
                HlaeBridgeEvent::CaptureStopped {
                    observed_tick: u32::try_from(end_tick).unwrap(),
                },
            ] {
                socket
                    .send(Message::Text(
                        String::from_utf8(send(event)).unwrap().into(),
                    ))
                    .await
                    .unwrap();
            }
            let finish = socket.next().await.unwrap().unwrap();
            let Message::Text(finish) = finish else {
                panic!("finish control must be text");
            };
            let finish: serde_json::Value =
                serde_json::from_str(finish.as_ref()).expect("finish JSON");
            assert_eq!(finish["sequence"], 2);
            assert_eq!(finish["control"]["kind"], "finish_session");
            socket.close(None).await.unwrap();
        });
        Ok(Box::new(FakeProcess {
            closed: Arc::clone(&self.closed),
            loader_exit_code: None,
        }))
    }
}

#[derive(Debug)]
pub(super) struct BridgeFailureProcessLauncher {
    pub(super) closed: Arc<AtomicBool>,
    pub(super) reason: &'static str,
}

#[derive(Debug)]
pub(super) struct FakeSteamClientReadiness {
    pub(super) ready: Arc<AtomicBool>,
}

#[async_trait]
impl HlaeSteamClientReadiness for FakeSteamClientReadiness {
    async fn ensure_ready(
        &self,
        _steam_executable: &Path,
        _cancellation: &ProcessCancellation,
    ) -> Result<(), PlatformError> {
        self.ready.store(true, Ordering::Release);
        Ok(())
    }
}

#[derive(Debug)]
pub(super) struct SteamOrderedProcessLauncher {
    pub(super) ready: Arc<AtomicBool>,
    pub(super) closed: Arc<AtomicBool>,
}

#[async_trait]
impl HlaeSessionProcessLauncher for SteamOrderedProcessLauncher {
    async fn launch(
        &self,
        invocation: &HlaeCustomLoaderInvocation,
        expected_cs2_executable: &Path,
        game_discovery_timeout: Duration,
        cancellation: &ProcessCancellation,
        context: &HlaeBridgeLaunchContext,
    ) -> Result<Box<dyn HlaeSessionProcess>, PlatformError> {
        assert!(
            self.ready.load(Ordering::Acquire),
            "Steam readiness must complete before HLAE launch"
        );
        FakeProcessLauncher {
            closed: Arc::clone(&self.closed),
            loader_exit_code: None,
        }
        .launch(
            invocation,
            expected_cs2_executable,
            game_discovery_timeout,
            cancellation,
            context,
        )
        .await
    }
}

#[async_trait]
impl HlaeSessionProcessLauncher for BridgeFailureProcessLauncher {
    async fn launch(
        &self,
        _invocation: &HlaeCustomLoaderInvocation,
        _expected_cs2_executable: &Path,
        _game_discovery_timeout: Duration,
        _cancellation: &ProcessCancellation,
        context: &HlaeBridgeLaunchContext,
    ) -> Result<Box<dyn HlaeSessionProcess>, PlatformError> {
        let context = context.clone();
        let reason = self.reason.to_owned();
        tokio::spawn(async move {
            let (mut socket, _) = connect_async(&context.endpoint).await.unwrap();
            let bytes = HlaeBridgeMessage::new(
                &context.token,
                1,
                HlaeBridgeEvent::FailureReported { reason },
            )
            .encode()
            .unwrap();
            socket
                .send(Message::Text(String::from_utf8(bytes).unwrap().into()))
                .await
                .unwrap();
            socket.close(None).await.unwrap();
        });
        Ok(Box::new(FakeProcess {
            closed: Arc::clone(&self.closed),
            loader_exit_code: None,
        }))
    }
}

#[async_trait]
impl HlaeSessionProcessLauncher for FakeProcessLauncher {
    async fn launch(
        &self,
        invocation: &HlaeCustomLoaderInvocation,
        _expected_cs2_executable: &Path,
        _game_discovery_timeout: Duration,
        cancellation: &ProcessCancellation,
        context: &HlaeBridgeLaunchContext,
    ) -> Result<Box<dyn HlaeSessionProcess>, PlatformError> {
        let config_root = invocation
            .arguments()
            .windows(2)
            .find_map(|pair| {
                (pair[0] == "-addEnv")
                    .then(|| pair[1].to_str())
                    .flatten()
                    .and_then(|value| value.strip_prefix("USRLOCALCSGO="))
            })
            .map(PathBuf::from)
            .expect("managed invocation config root");
        assert_eq!(
            fs::read(config_root.join("cfg/cs2_user_convars_0_slot0.vcfg")).unwrap(),
            b"sensitivity=0.845927\ncl_crosshairsize=3.149234\n"
        );
        assert_eq!(
            fs::read(config_root.join("cfg/cs2_user_keys_0_slot0.vcfg")).unwrap(),
            b"bind=MOUSE1:+attack\n"
        );
        assert!(
            !config_root
                .join("cfg/cs2_user_convars_0_slot0_origin.vcfg")
                .exists()
        );
        assert!(
            !config_root
                .join("cfg/gamestate_integration_private.cfg")
                .exists()
        );
        let managed_autoexec = fs::read_to_string(config_root.join("cfg/autoexec.cfg")).unwrap();
        assert!(
            managed_autoexec
                .starts_with("// Generated by Vibe CS for one managed, offline HLAE session.\n")
        );
        assert!(!managed_autoexec.contains("user's personal autoexec"));
        fs::write(
            config_root.join("cfg/cs2_user_convars_0_slot0.vcfg"),
            b"session-only rewrite",
        )
        .unwrap();
        if self.loader_exit_code.is_none() {
            let context = context.clone();
            let cancellation = cancellation.clone();
            tokio::spawn(async move {
                let take = context.capture_directory.join("take0000");
                fs::create_dir(&take).unwrap();
                write_test_tga(&take.join("00000.tga"), 320, 240);
                let (mut socket, _) = connect_async(&context.endpoint).await.unwrap();
                let mut events = vec![
                    HlaeBridgeEvent::Heartbeat,
                    HlaeBridgeEvent::DemoLoaded {
                        demo_path: context.demo_path.to_string_lossy().into_owned(),
                        current_tick: context.seek_target_tick,
                        total_ticks: context.verified_total_ticks,
                    },
                    HlaeBridgeEvent::SeekRequested {
                        target_tick: context.seek_target_tick,
                    },
                    HlaeBridgeEvent::SeekCompleted {
                        current_tick: context.seek_target_tick,
                    },
                ];
                if let Some(steam_id64) = context.expected_observer_steam_id64.clone() {
                    events.push(HlaeBridgeEvent::ObserverVerified {
                        steam_id64,
                        observer_mode: CS2_OBSERVER_MODE_IN_EYE,
                        observed_tick: context.capture_start_tick,
                    });
                }
                events.push(HlaeBridgeEvent::CaptureStarted {
                    output_directory: take.to_string_lossy().into_owned(),
                    observed_tick: context.capture_start_tick,
                });
                if let Some(steam_id64) = context.expected_observer_steam_id64.clone() {
                    events.push(HlaeBridgeEvent::ObserverVerified {
                        steam_id64,
                        observer_mode: CS2_OBSERVER_MODE_IN_EYE,
                        observed_tick: context.capture_end_tick,
                    });
                }
                events.push(HlaeBridgeEvent::CaptureStopped {
                    observed_tick: context.capture_end_tick,
                });
                for (index, event) in events.into_iter().enumerate() {
                    let bytes = HlaeBridgeMessage::new(
                        &context.token,
                        u64::try_from(index).unwrap() + 1,
                        event,
                    )
                    .encode()
                    .unwrap();
                    socket
                        .send(Message::Text(String::from_utf8(bytes).unwrap().into()))
                        .await
                        .unwrap();
                }
                let control = tokio::select! {
                    control = socket.next() => control,
                    () = cancellation.cancelled() => return,
                }
                .expect("finish control")
                .expect("valid finish control");
                let Message::Text(control) = control else {
                    panic!("finish control must be text");
                };
                let control: serde_json::Value =
                    serde_json::from_str(control.as_ref()).expect("finish control JSON");
                assert_eq!(control["sequence"], 1);
                assert_eq!(control["control"]["kind"], "finish_session");
                socket.close(None).await.unwrap();
            });
        }
        Ok(Box::new(FakeProcess {
            closed: Arc::clone(&self.closed),
            loader_exit_code: self.loader_exit_code,
        }))
    }
}
