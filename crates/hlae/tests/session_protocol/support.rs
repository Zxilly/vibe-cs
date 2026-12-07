use std::{fs, path::PathBuf};

use tempfile::{TempDir, tempdir};
use vibe_cs_hlae::{
    CS2_OBSERVER_MODE_IN_EYE, CaptureObserverContract, CaptureTickContract, HlaeBridgeEvent,
    HlaeBridgeMessage, HlaeHostEvent, HlaeSessionMachine, HlaeSessionProtocolError,
    HlaeSessionState, SessionToken, ValidatedCapturePaths,
};

pub(crate) struct SessionFixture {
    pub(crate) _directory: TempDir,
    pub(crate) demo: PathBuf,
    pub(crate) output: PathBuf,
}

pub(crate) fn test_session(seed: u8) -> (SessionFixture, SessionToken, HlaeSessionMachine) {
    let directory = tempdir().expect("fixture");
    let demo = directory.path().join("match.dem");
    let output_root = directory.path().join("captures");
    let output = output_root.join("session-1");
    fs::write(&demo, b"PBDEMS2").expect("demo");
    fs::create_dir_all(&output).expect("managed output");
    let paths = ValidatedCapturePaths::verify(&demo, &output_root, &output).expect("paths");
    let token = SessionToken::try_from_bytes(&token_bytes(seed)).expect("token");
    let session = HlaeSessionMachine::new(token.clone(), paths, tick_contract());
    (
        SessionFixture {
            _directory: directory,
            demo,
            output,
        },
        token,
        session,
    )
}

pub(crate) fn player_pov_test_session(
    seed: u8,
) -> (SessionFixture, SessionToken, HlaeSessionMachine) {
    let directory = tempdir().expect("fixture");
    let demo = directory.path().join("match.dem");
    let output_root = directory.path().join("captures");
    let output = output_root.join("session-1");
    fs::write(&demo, b"PBDEMS2").expect("demo");
    fs::create_dir_all(&output).expect("managed output");
    let paths = ValidatedCapturePaths::verify(&demo, &output_root, &output).expect("paths");
    let token = SessionToken::try_from_bytes(&token_bytes(seed)).expect("token");
    let observer =
        CaptureObserverContract::try_new("76561197960690195", 7).expect("observer contract");
    let session =
        HlaeSessionMachine::new_with_observer(token.clone(), paths, tick_contract(), observer);
    (
        SessionFixture {
            _directory: directory,
            demo,
            output,
        },
        token,
        session,
    )
}

pub(crate) fn token_bytes(seed: u8) -> [u8; 16] {
    [seed; 16]
}

pub(crate) fn tick_contract() -> CaptureTickContract {
    CaptureTickContract::try_new(4_096, 128, 128, 256, 4, 4).expect("tick contract")
}

pub(crate) fn apply_host_handshake(session: &mut HlaeSessionMachine) {
    for event in [
        HlaeHostEvent::PreparationVerified,
        HlaeHostEvent::LaunchRequested,
        HlaeHostEvent::LoaderStarted { process_id: 7300 },
        HlaeHostEvent::GameHookAuthenticated {
            game_process_id: 7400,
        },
    ] {
        session.apply_host_event(event).expect("host event");
    }
}

pub(crate) fn send_bridge(
    session: &mut HlaeSessionMachine,
    token: &SessionToken,
    sequence: u64,
    received_at_ms: u64,
    event: HlaeBridgeEvent,
) -> Result<HlaeSessionState, HlaeSessionProtocolError> {
    let bytes = HlaeBridgeMessage::new(token, sequence, event)
        .encode()
        .expect("message");
    session.ingest_bridge(&bytes, received_at_ms)
}

pub(crate) fn send_demo_loaded(
    fixture: &SessionFixture,
    token: &SessionToken,
    session: &mut HlaeSessionMachine,
) {
    send_bridge(
        session,
        token,
        1,
        10,
        HlaeBridgeEvent::DemoLoaded {
            demo_path: fixture.demo.to_string_lossy().into_owned(),
            current_tick: 64,
            total_ticks: 4_096,
        },
    )
    .expect("demo loaded");
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn capture_player_pov_take(
    session: &mut HlaeSessionMachine,
    token: &SessionToken,
    first_sequence: u64,
    first_arrival_ms: u64,
    seek_tick: u32,
    capture_start_tick: u32,
    capture_end_tick: u32,
    steam_id64: &str,
    take_directory: &std::path::Path,
) {
    for (offset, event) in [
        HlaeBridgeEvent::SeekRequested {
            target_tick: seek_tick,
        },
        HlaeBridgeEvent::SeekCompleted {
            current_tick: seek_tick,
        },
        HlaeBridgeEvent::ObserverVerified {
            steam_id64: steam_id64.to_owned(),
            observer_mode: CS2_OBSERVER_MODE_IN_EYE,
            observed_tick: capture_start_tick,
        },
        HlaeBridgeEvent::CaptureStarted {
            output_directory: take_directory.to_string_lossy().into_owned(),
            observed_tick: capture_start_tick,
        },
        HlaeBridgeEvent::ObserverVerified {
            steam_id64: steam_id64.to_owned(),
            observer_mode: CS2_OBSERVER_MODE_IN_EYE,
            observed_tick: capture_end_tick,
        },
        HlaeBridgeEvent::CaptureStopped {
            observed_tick: capture_end_tick,
        },
    ]
    .into_iter()
    .enumerate()
    {
        let offset = u64::try_from(offset).expect("bounded event offset");
        send_bridge(
            session,
            token,
            first_sequence + offset,
            first_arrival_ms + offset * 10,
            event,
        )
        .expect("valid independent take event");
    }
    assert_eq!(session.state(), HlaeSessionState::Finalizing);
}

pub(crate) fn reach_demo_ready_after_seek(
    fixture: &SessionFixture,
    token: &SessionToken,
    session: &mut HlaeSessionMachine,
    completed_tick: u32,
) {
    apply_host_handshake(session);
    send_demo_loaded(fixture, token, session);
    send_bridge(
        session,
        token,
        2,
        20,
        HlaeBridgeEvent::SeekRequested { target_tick: 128 },
    )
    .expect("seek requested");
    send_bridge(
        session,
        token,
        3,
        30,
        HlaeBridgeEvent::SeekCompleted {
            current_tick: completed_tick,
        },
    )
    .expect("seek completed");
}
