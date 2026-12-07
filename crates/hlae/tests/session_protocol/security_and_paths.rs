use std::fs;

use tempfile::tempdir;
use vibe_cs_hlae::{
    HLAE_SESSION_MAX_MESSAGE_BYTES, HLAE_SESSION_MAX_MESSAGES_PER_SECOND, HlaeBridgeEvent,
    HlaeBridgeMessage, HlaeHostEvent, HlaeSessionMachine, HlaeSessionProtocolError,
    HlaeSessionState, SessionToken, ValidatedCapturePaths,
};

use crate::support::{
    apply_host_handshake, reach_demo_ready_after_seek, send_bridge, test_session, tick_contract,
    token_bytes,
};

#[test]
fn message_rate_size_sequence_schema_and_receive_time_are_bounded() {
    let (_fixture, token, mut rate_session) = test_session(0x50);
    apply_host_handshake(&mut rate_session);
    for sequence in 1..=HLAE_SESSION_MAX_MESSAGES_PER_SECOND as u64 {
        send_bridge(
            &mut rate_session,
            &token,
            sequence,
            sequence,
            HlaeBridgeEvent::Heartbeat,
        )
        .expect("inside rate limit");
    }
    let sequence = HLAE_SESSION_MAX_MESSAGES_PER_SECOND as u64 + 1;
    assert!(matches!(
        send_bridge(
            &mut rate_session,
            &token,
            sequence,
            sequence,
            HlaeBridgeEvent::Heartbeat,
        ),
        Err(HlaeSessionProtocolError::RateLimitExceeded { .. })
    ));

    let (_fixture, _token, mut size_session) = test_session(0x51);
    apply_host_handshake(&mut size_session);
    assert!(matches!(
        size_session.ingest_bridge(&vec![b' '; HLAE_SESSION_MAX_MESSAGE_BYTES + 1], 10),
        Err(HlaeSessionProtocolError::MessageTooLarge { .. })
    ));

    let (_fixture, token, mut sequence_session) = test_session(0x52);
    apply_host_handshake(&mut sequence_session);
    assert!(matches!(
        send_bridge(
            &mut sequence_session,
            &token,
            2,
            10,
            HlaeBridgeEvent::Heartbeat,
        ),
        Err(HlaeSessionProtocolError::SequenceMismatch {
            expected: 1,
            actual: 2
        })
    ));

    let (_fixture, _token, mut schema_session) = test_session(0x53);
    apply_host_handshake(&mut schema_session);
    let unknown_schema = format!(
        r#"{{"sessionToken":"{}","sequence":1,"schemaRevision":1,"event":{{"kind":"heartbeat"}}}}"#,
        hex::encode(token_bytes(0x53))
    );
    assert!(matches!(
        schema_session.ingest_bridge(unknown_schema.as_bytes(), 10),
        Err(HlaeSessionProtocolError::Decode(_))
    ));

    let (_fixture, token, mut time_session) = test_session(0x54);
    apply_host_handshake(&mut time_session);
    send_bridge(&mut time_session, &token, 1, 20, HlaeBridgeEvent::Heartbeat)
        .expect("first heartbeat");
    assert!(matches!(
        send_bridge(&mut time_session, &token, 2, 19, HlaeBridgeEvent::Heartbeat,),
        Err(HlaeSessionProtocolError::ReceiveTimeReordered)
    ));
}

#[test]
fn tokens_are_bounded_compared_as_bytes_and_redacted() {
    assert!(matches!(
        SessionToken::try_from_bytes(&[0xab; 15]),
        Err(HlaeSessionProtocolError::TokenTooShort { .. })
    ));
    let first = SessionToken::generate().expect("first token");
    let second = SessionToken::generate().expect("second token");
    assert_ne!(first, second);
    assert!(format!("{first:?}").contains("[REDACTED]"));
    let known = SessionToken::try_from_bytes(&[0xab; 32]).expect("known token");
    let message = HlaeBridgeMessage::new(&known, 1, HlaeBridgeEvent::Heartbeat);
    let message_debug = format!("{message:?}");
    assert!(message_debug.contains("[REDACTED]"));
    assert!(!message_debug.contains(&"ab".repeat(32)));

    let (_fixture, _token, mut session) = test_session(0xab);
    apply_host_handshake(&mut session);
    let uppercase = format!(
        r#"{{"sessionToken":"{}","sequence":1,"event":{{"kind":"heartbeat"}}}}"#,
        "AB".repeat(16)
    );
    assert_eq!(
        session
            .ingest_bridge(uppercase.as_bytes(), 10)
            .expect("same token bytes"),
        HlaeSessionState::HookHandshaking
    );
}

#[test]
fn capture_paths_remain_inside_the_bound_direct_take_directory() {
    let fixture = tempdir().expect("fixture");
    let demo = fixture.path().join("match.dem");
    let root = fixture.path().join("captures");
    let output = root.join("session-1");
    let outside = fixture.path().join("outside");
    fs::write(&demo, b"PBDEMS2").expect("demo");
    fs::create_dir_all(&output).expect("output");
    fs::create_dir(&outside).expect("outside");
    assert!(ValidatedCapturePaths::verify(&demo, &root, &outside).is_err());

    let paths = ValidatedCapturePaths::verify(&demo, &root, &output).expect("paths");
    let token = SessionToken::try_from_bytes(&token_bytes(0x60)).expect("token");
    let mut session = HlaeSessionMachine::new(token.clone(), paths, tick_contract());
    apply_host_handshake(&mut session);
    send_bridge(
        &mut session,
        &token,
        1,
        10,
        HlaeBridgeEvent::DemoLoaded {
            demo_path: demo.to_string_lossy().into_owned(),
            current_tick: 64,
            total_ticks: 4_096,
        },
    )
    .expect("demo");
    send_bridge(
        &mut session,
        &token,
        2,
        20,
        HlaeBridgeEvent::SeekRequested { target_tick: 128 },
    )
    .expect("seek requested");
    send_bridge(
        &mut session,
        &token,
        3,
        30,
        HlaeBridgeEvent::SeekCompleted { current_tick: 128 },
    )
    .expect("seek completed");
    assert!(matches!(
        send_bridge(
            &mut session,
            &token,
            4,
            40,
            HlaeBridgeEvent::CaptureStarted {
                output_directory: outside.to_string_lossy().into_owned(),
                observed_tick: 128,
            },
        ),
        Err(HlaeSessionProtocolError::InvalidPath(_))
    ));
}

#[test]
fn capture_revalidates_demo_and_take_before_accepting_observations() {
    let (fixture, token, mut session) = test_session(0x61);
    let take = fixture.output.join("take0000");
    fs::create_dir(&take).expect("take");
    reach_demo_ready_after_seek(&fixture, &token, &mut session, 128);
    fs::remove_file(&fixture.demo).expect("remove bound demo");
    assert!(matches!(
        send_bridge(
            &mut session,
            &token,
            4,
            40,
            HlaeBridgeEvent::CaptureStarted {
                output_directory: take.to_string_lossy().into_owned(),
                observed_tick: 128,
            },
        ),
        Err(HlaeSessionProtocolError::InvalidPath(_))
    ));

    let (fixture, token, mut session) = test_session(0x62);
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
    fs::remove_dir(&take).expect("remove take");
    assert!(matches!(
        send_bridge(
            &mut session,
            &token,
            5,
            50,
            HlaeBridgeEvent::CaptureStopped { observed_tick: 256 },
        ),
        Err(HlaeSessionProtocolError::InvalidPath(_))
    ));
}

#[test]
fn host_cancel_and_host_or_bridge_failure_have_distinct_authority() {
    let (_fixture, _token, mut cancelled) = test_session(0x70);
    cancelled
        .apply_host_event(HlaeHostEvent::PreparationVerified)
        .expect("prepared");
    assert_eq!(
        cancelled
            .apply_host_event(HlaeHostEvent::CancelRequested)
            .expect("host cancellation"),
        HlaeSessionState::Cancelled
    );

    let (_fixture, _token, mut host_failed) = test_session(0x71);
    host_failed
        .apply_host_event(HlaeHostEvent::FailureReported {
            reason: "job object launch failed".into(),
        })
        .expect("host failure");
    assert_eq!(host_failed.state(), HlaeSessionState::Failed);
    assert_eq!(
        host_failed.failure_reason(),
        Some("job object launch failed")
    );

    let (_fixture, token, mut bridge_failed) = test_session(0x72);
    apply_host_handshake(&mut bridge_failed);
    assert_eq!(
        send_bridge(
            &mut bridge_failed,
            &token,
            1,
            10,
            HlaeBridgeEvent::FailureReported {
                reason: "demo evidence timed out".into(),
            },
        )
        .expect("authenticated bridge failure"),
        HlaeSessionState::Failed
    );
    assert_eq!(
        bridge_failed.failure_reason(),
        Some("demo evidence timed out")
    );
}

#[test]
fn malformed_failure_evidence_fails_closed_without_becoming_a_valid_report() {
    let (_fixture, token, mut session) = test_session(0x75);
    apply_host_handshake(&mut session);

    assert!(matches!(
        send_bridge(
            &mut session,
            &token,
            1,
            10,
            HlaeBridgeEvent::FailureReported {
                reason: "\n".into(),
            },
        ),
        Err(HlaeSessionProtocolError::InvalidFailureReason)
    ));
    assert_eq!(session.state(), HlaeSessionState::Failed);
}

#[test]
fn loader_pid_and_externally_bound_game_pid_are_not_conflated() {
    let (_fixture, _token, mut session) = test_session(0x73);
    session
        .apply_host_event(HlaeHostEvent::PreparationVerified)
        .expect("prepared");
    session
        .apply_host_event(HlaeHostEvent::LaunchRequested)
        .expect("launch");
    session
        .apply_host_event(HlaeHostEvent::LoaderStarted { process_id: 7300 })
        .expect("loader");
    assert_eq!(
        session
            .apply_host_event(HlaeHostEvent::GameHookAuthenticated {
                game_process_id: 7400,
            })
            .expect("separate game pid"),
        HlaeSessionState::HookHandshaking
    );
}

#[test]
fn bridge_messages_are_rejected_until_the_game_process_is_externally_bound() {
    let (_fixture, token, mut session) = test_session(0x74);
    for event in [
        HlaeHostEvent::PreparationVerified,
        HlaeHostEvent::LaunchRequested,
        HlaeHostEvent::LoaderStarted { process_id: 7300 },
    ] {
        session.apply_host_event(event).expect("host event");
    }

    assert!(matches!(
        send_bridge(&mut session, &token, 1, 10, HlaeBridgeEvent::Heartbeat,),
        Err(HlaeSessionProtocolError::InvalidHandshake)
    ));
    assert_eq!(session.state(), HlaeSessionState::Failed);
}
