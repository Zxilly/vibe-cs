use std::fs;

use tempfile::tempdir;
use vibe_cs_hlae::{
    CaptureTickContract, HlaeBridgeEvent, HlaeHostEvent, HlaeSessionMachine,
    HlaeSessionProtocolError, HlaeSessionState, SessionToken, ValidatedCapturePaths,
};

use crate::support::{
    apply_host_handshake, reach_demo_ready_after_seek, send_bridge, send_demo_loaded, test_session,
    token_bytes,
};

#[test]
fn host_events_do_not_consume_the_bridge_sequence_space() {
    let (fixture, token, mut session) = test_session(0x41);
    apply_host_handshake(&mut session);

    assert_eq!(
        send_bridge(&mut session, &token, 1, 10, HlaeBridgeEvent::Heartbeat)
            .expect("bridge sequence starts at one"),
        HlaeSessionState::HookHandshaking
    );
    session
        .apply_host_event(HlaeHostEvent::LoaderExited { exit_code: 0 })
        .expect("host event does not consume bridge sequence");
    assert_eq!(
        send_bridge(
            &mut session,
            &token,
            2,
            20,
            HlaeBridgeEvent::DemoLoaded {
                demo_path: fixture.demo.to_string_lossy().into_owned(),
                current_tick: 64,
                total_ticks: 4_096,
            },
        )
        .expect("second bridge message"),
        HlaeSessionState::DemoReady
    );
}

#[test]
fn bridge_seek_and_capture_observations_close_the_bound_tick_contract() {
    let (fixture, token, mut session) = test_session(0x42);
    let take = fixture.output.join("take0000");
    fs::create_dir(&take).expect("HLAE take");
    apply_host_handshake(&mut session);

    let bridge_events = [
        HlaeBridgeEvent::DemoLoaded {
            demo_path: fixture.demo.to_string_lossy().into_owned(),
            current_tick: 64,
            total_ticks: 4_096,
        },
        HlaeBridgeEvent::SeekRequested { target_tick: 128 },
        HlaeBridgeEvent::SeekCompleted { current_tick: 128 },
        HlaeBridgeEvent::CaptureStarted {
            output_directory: take.to_string_lossy().into_owned(),
            observed_tick: 130,
        },
        HlaeBridgeEvent::CaptureStopped { observed_tick: 258 },
    ];
    for (index, event) in bridge_events.into_iter().enumerate() {
        let sequence = index as u64 + 1;
        send_bridge(&mut session, &token, sequence, sequence * 10, event)
            .expect("bounded bridge observation");
    }

    assert_eq!(session.state(), HlaeSessionState::Finalizing);
    let span = session
        .observed_capture_span()
        .expect("observed capture span");
    assert_eq!(span.start_tick(), 130);
    assert_eq!(span.end_tick(), 258);
    assert_eq!(
        session.capture_take_directory(),
        Some(fs::canonicalize(&take).expect("canonical take").as_path())
    );
    assert_eq!(
        session
            .apply_host_event(HlaeHostEvent::FinalizationCompleted)
            .expect("host finalization"),
        HlaeSessionState::Completed
    );
}

#[test]
fn bridge_cannot_forge_host_lifecycle_or_cancellation_events() {
    for forbidden_kind in [
        "preparation_verified",
        "process_started",
        "cancel_requested",
    ] {
        let (_fixture, _token, mut session) = test_session(0x43);
        apply_host_handshake(&mut session);
        let message = format!(
            r#"{{"sessionToken":"{}","sequence":1,"event":{{"kind":"{forbidden_kind}"}}}}"#,
            hex::encode(token_bytes(0x43))
        );
        assert!(matches!(
            session.ingest_bridge(message.as_bytes(), 10),
            Err(HlaeSessionProtocolError::Decode(_))
        ));
        assert_eq!(session.state(), HlaeSessionState::Failed);
    }
}

#[test]
fn capture_tick_contract_rejects_unbounded_or_reversed_windows() {
    for contract in [
        CaptureTickContract::try_new(0, 0, 1, 2, 0, 0),
        CaptureTickContract::try_new(100, 51, 50, 60, 0, 0),
        CaptureTickContract::try_new(100, 50, 50, 50, 0, 0),
        CaptureTickContract::try_new(100, 50, 50, 90, 0, 11),
        CaptureTickContract::try_new(100, 50, 99, 100, 2, 0),
    ] {
        assert!(matches!(
            contract,
            Err(HlaeSessionProtocolError::InvalidTickContract)
        ));
    }
}

#[test]
fn seek_completion_has_its_own_bounded_overshoot_window() {
    let directory = tempdir().expect("fixture");
    let demo = directory.path().join("match.dem");
    let root = directory.path().join("captures");
    let output = root.join("session-1");
    fs::write(&demo, b"PBDEMS2").expect("demo");
    fs::create_dir_all(&output).expect("output");
    let paths = ValidatedCapturePaths::verify(&demo, &root, &output).expect("paths");
    let token = SessionToken::try_from_bytes(&token_bytes(0x40)).expect("token");
    let ticks = CaptureTickContract::try_new(4_096, 64, 128, 256, 4, 4).expect("ticks");
    let mut session = HlaeSessionMachine::new(token.clone(), paths, ticks);
    apply_host_handshake(&mut session);
    send_bridge(
        &mut session,
        &token,
        1,
        10,
        HlaeBridgeEvent::DemoLoaded {
            demo_path: demo.to_string_lossy().into_owned(),
            current_tick: 32,
            total_ticks: 4_096,
        },
    )
    .expect("demo");
    send_bridge(
        &mut session,
        &token,
        2,
        20,
        HlaeBridgeEvent::SeekRequested { target_tick: 64 },
    )
    .expect("seek requested");
    assert!(matches!(
        send_bridge(
            &mut session,
            &token,
            3,
            30,
            HlaeBridgeEvent::SeekCompleted { current_tick: 69 },
        ),
        Err(HlaeSessionProtocolError::InvalidTick)
    ));
}

#[test]
fn observed_ticks_must_be_after_the_plan_and_within_overshoot_limits() {
    for (seed, start_tick) in [(0x44, 127), (0x45, 133)] {
        let (fixture, token, mut session) = test_session(seed);
        let take = fixture.output.join("take0000");
        fs::create_dir(&take).expect("take");
        reach_demo_ready_after_seek(&fixture, &token, &mut session, 128);
        let result = send_bridge(
            &mut session,
            &token,
            4,
            40,
            HlaeBridgeEvent::CaptureStarted {
                output_directory: take.to_string_lossy().into_owned(),
                observed_tick: start_tick,
            },
        );
        assert!(matches!(result, Err(HlaeSessionProtocolError::InvalidTick)));
        assert_eq!(session.state(), HlaeSessionState::Failed);
    }

    for (seed, final_tick) in [(0x46, 255), (0x47, 261)] {
        let (fixture, token, mut session) = test_session(seed);
        let take = fixture.output.join("take0000");
        fs::create_dir(&take).expect("take");
        reach_demo_ready_after_seek(&fixture, &token, &mut session, 128);
        send_bridge(
            &mut session,
            &token,
            4,
            40,
            HlaeBridgeEvent::CaptureStarted {
                output_directory: take.to_string_lossy().into_owned(),
                observed_tick: 128,
            },
        )
        .expect("capture start");
        assert!(matches!(
            send_bridge(
                &mut session,
                &token,
                5,
                50,
                HlaeBridgeEvent::CaptureStopped {
                    observed_tick: final_tick,
                },
            ),
            Err(HlaeSessionProtocolError::InvalidTick)
        ));
        assert_eq!(session.state(), HlaeSessionState::Failed);
    }
}

#[test]
fn parser_total_and_fixed_seek_target_are_host_authoritative() {
    let (fixture, token, mut session) = test_session(0x48);
    apply_host_handshake(&mut session);
    assert!(matches!(
        send_bridge(
            &mut session,
            &token,
            1,
            10,
            HlaeBridgeEvent::DemoLoaded {
                demo_path: fixture.demo.to_string_lossy().into_owned(),
                current_tick: 64,
                total_ticks: 4_095,
            },
        ),
        Err(HlaeSessionProtocolError::InvalidTick)
    ));

    let (fixture, token, mut session) = test_session(0x49);
    apply_host_handshake(&mut session);
    send_demo_loaded(&fixture, &token, &mut session);
    assert!(matches!(
        send_bridge(
            &mut session,
            &token,
            2,
            20,
            HlaeBridgeEvent::SeekRequested { target_tick: 129 },
        ),
        Err(HlaeSessionProtocolError::InvalidTick)
    ));
}

#[test]
fn capture_cannot_start_until_the_fixed_seek_is_observed_complete() {
    let (fixture, token, mut session) = test_session(0x4a);
    let take = fixture.output.join("take0000");
    fs::create_dir(&take).expect("take");
    apply_host_handshake(&mut session);
    send_demo_loaded(&fixture, &token, &mut session);

    assert!(matches!(
        send_bridge(
            &mut session,
            &token,
            2,
            20,
            HlaeBridgeEvent::CaptureStarted {
                output_directory: take.to_string_lossy().into_owned(),
                observed_tick: 128,
            },
        ),
        Err(HlaeSessionProtocolError::InvalidBridgeTransition)
    ));
    assert_eq!(session.state(), HlaeSessionState::Failed);
}
