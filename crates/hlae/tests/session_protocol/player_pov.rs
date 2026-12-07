use std::fs;

use tempfile::tempdir;
use vibe_cs_hlae::{
    CS2_OBSERVER_MODE_IN_EYE, CaptureObserverContract, CaptureTickContract, HLAE_SESSION_MAX_TAKES,
    HlaeBridgeControlMessage, HlaeBridgeEvent, HlaeHostEvent, HlaeSessionMachine,
    HlaeSessionProtocolError, HlaeSessionState, SessionToken, ValidatedCapturePaths,
};

use crate::support::{
    SessionFixture, apply_host_handshake, capture_player_pov_take, player_pov_test_session,
    reach_demo_ready_after_seek, send_bridge, send_demo_loaded, tick_contract, token_bytes,
};

#[test]
fn host_controls_are_typed_advance_or_finish_envelopes_without_free_commands() {
    let token = SessionToken::try_from_bytes(&token_bytes(0x34)).expect("token");
    let ticks = CaptureTickContract::try_new(4_096, 512, 512, 640, 4, 4).expect("second ticks");
    let observer =
        CaptureObserverContract::try_new("76561198000000001", 8).expect("second observer");

    assert_eq!(HLAE_SESSION_MAX_TAKES, 64);
    assert!(matches!(
        HlaeBridgeControlMessage::advance_take(
            &token,
            1,
            HLAE_SESSION_MAX_TAKES,
            ticks,
            Some(observer)
        ),
        Err(HlaeSessionProtocolError::InvalidControlEnvelope)
    ));
    let advance = HlaeBridgeControlMessage::advance_take(&token, 1, 1, ticks, Some(observer))
        .expect("typed advance");
    let advance_json: serde_json::Value =
        serde_json::from_slice(&advance.encode().expect("advance envelope")).expect("json");
    assert_eq!(advance_json.as_object().expect("object").len(), 3);
    assert_eq!(advance_json["sequence"], 1);
    assert_eq!(advance_json["control"]["kind"], "advance_take");
    assert_eq!(advance_json["control"]["takeIndex"], 1);
    assert_eq!(advance_json["control"]["seekTargetTick"], 512);
    assert_eq!(advance_json["control"]["captureEndTick"], 640);
    assert_eq!(
        advance_json["control"]["observer"]["steamId64"],
        "76561198000000001"
    );
    assert!(!advance_json.to_string().contains("command"));

    let finish = HlaeBridgeControlMessage::finish_session(&token, 2).expect("typed finish");
    let finish_json: serde_json::Value =
        serde_json::from_slice(&finish.encode().expect("finish envelope")).expect("json");
    assert_eq!(finish_json["control"]["kind"], "finish_session");
    assert!(!finish_json.to_string().contains("command"));
}

#[test]
fn one_authenticated_demo_session_can_capture_two_independent_takes() {
    let (fixture, token, mut session) = player_pov_test_session(0x35);
    let take_one = fixture.output.join("take0000");
    let take_two = fixture.output.join("take0001");
    fs::create_dir(&take_one).expect("first take");
    fs::create_dir(&take_two).expect("second take");

    apply_host_handshake(&mut session);
    send_demo_loaded(&fixture, &token, &mut session);
    capture_player_pov_take(
        &mut session,
        &token,
        2,
        20,
        128,
        128,
        256,
        "76561197960690195",
        &take_one,
    );
    session
        .apply_host_event(HlaeHostEvent::LoaderExited { exit_code: 0 })
        .expect("normal loader exit leaves the authenticated CS2 session reusable");

    let second_observer =
        CaptureObserverContract::try_new("76561198000000001", 8).expect("second observer");
    let second_ticks =
        CaptureTickContract::try_new(4_096, 512, 512, 640, 4, 4).expect("second ticks");
    assert_eq!(
        session
            .apply_host_event(HlaeHostEvent::AdvanceTake {
                ticks: second_ticks,
                observer: Some(second_observer),
            })
            .expect("advance without another launch or demo load"),
        HlaeSessionState::DemoReady
    );
    assert_eq!(session.observer_evidence(), None);
    assert_eq!(session.observed_capture_span(), None);
    assert_eq!(session.capture_take_directory(), None);

    capture_player_pov_take(
        &mut session,
        &token,
        8,
        80,
        512,
        512,
        640,
        "76561198000000001",
        &take_two,
    );
    assert_eq!(session.completed_take_count(), 2);
    let canonical_take_two = fs::canonicalize(&take_two).expect("canonical second take");
    assert_eq!(
        session.capture_take_directory(),
        Some(canonical_take_two.as_path())
    );
    assert_eq!(
        session
            .observer_evidence()
            .expect("second take evidence")
            .steam_id64(),
        76_561_198_000_000_001
    );
    assert_eq!(
        session
            .apply_host_event(HlaeHostEvent::FinalizationCompleted)
            .expect("finish shared session"),
        HlaeSessionState::Completed
    );
}

#[test]
fn player_pov_session_requires_matching_observer_identity_before_capture() {
    let directory = tempdir().expect("fixture");
    let demo = directory.path().join("match.dem");
    let output_root = directory.path().join("captures");
    let output = output_root.join("session-1");
    let take = output.join("take0000");
    fs::write(&demo, b"PBDEMS2").expect("demo");
    fs::create_dir_all(&take).expect("managed take");
    let paths = ValidatedCapturePaths::verify(&demo, &output_root, &output).expect("paths");
    let token = SessionToken::try_from_bytes(&token_bytes(0x39)).expect("token");
    let observer =
        CaptureObserverContract::try_new("76561197960690195", 7).expect("observer contract");
    let mut session =
        HlaeSessionMachine::new_with_observer(token.clone(), paths, tick_contract(), observer);
    let fixture = SessionFixture {
        _directory: directory,
        demo,
        output,
    };
    reach_demo_ready_after_seek(&fixture, &token, &mut session, 128);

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
        Err(HlaeSessionProtocolError::InvalidBridgeTransition)
    ));

    let directory = tempdir().expect("fixture");
    let demo = directory.path().join("match.dem");
    let output_root = directory.path().join("captures");
    let output = output_root.join("session-1");
    let take = output.join("take0000");
    fs::write(&demo, b"PBDEMS2").expect("demo");
    fs::create_dir_all(&take).expect("managed take");
    let paths = ValidatedCapturePaths::verify(&demo, &output_root, &output).expect("paths");
    let token = SessionToken::try_from_bytes(&token_bytes(0x3a)).expect("token");
    let observer =
        CaptureObserverContract::try_new("76561197960690195", 7).expect("observer contract");
    let mut session =
        HlaeSessionMachine::new_with_observer(token.clone(), paths, tick_contract(), observer);
    let fixture = SessionFixture {
        _directory: directory,
        demo,
        output,
    };
    reach_demo_ready_after_seek(&fixture, &token, &mut session, 128);
    send_bridge(
        &mut session,
        &token,
        4,
        40,
        HlaeBridgeEvent::ObserverVerified {
            steam_id64: "76561197960690195".to_owned(),
            observer_mode: CS2_OBSERVER_MODE_IN_EYE,
            observed_tick: 128,
        },
    )
    .expect("matching observer");
    send_bridge(
        &mut session,
        &token,
        5,
        50,
        HlaeBridgeEvent::CaptureStarted {
            output_directory: take.to_string_lossy().into_owned(),
            observed_tick: 128,
        },
    )
    .expect("capture after observer evidence");
    let evidence = session.observer_evidence().expect("observer evidence");
    assert_eq!(evidence.steam_id64(), 76_561_197_960_690_195);
    assert_eq!(evidence.observer_mode(), CS2_OBSERVER_MODE_IN_EYE);
    assert_eq!(evidence.verified_before_capture_tick(), 128);
    assert_eq!(evidence.verified_at_capture_stop_tick(), None);
}

#[test]
fn player_pov_capture_cannot_stop_without_fresh_matching_observer_evidence() {
    let directory = tempdir().expect("fixture");
    let demo = directory.path().join("match.dem");
    let output_root = directory.path().join("captures");
    let output = output_root.join("session-1");
    let take = output.join("take0000");
    fs::write(&demo, b"PBDEMS2").expect("demo");
    fs::create_dir_all(&take).expect("managed take");
    let paths = ValidatedCapturePaths::verify(&demo, &output_root, &output).expect("paths");
    let token = SessionToken::try_from_bytes(&token_bytes(0x3b)).expect("token");
    let observer =
        CaptureObserverContract::try_new("76561197960690195", 7).expect("observer contract");
    let mut session =
        HlaeSessionMachine::new_with_observer(token.clone(), paths, tick_contract(), observer);
    let fixture = SessionFixture {
        _directory: directory,
        demo,
        output,
    };
    reach_demo_ready_after_seek(&fixture, &token, &mut session, 128);
    send_bridge(
        &mut session,
        &token,
        4,
        40,
        HlaeBridgeEvent::ObserverVerified {
            steam_id64: "76561197960690195".to_owned(),
            observer_mode: CS2_OBSERVER_MODE_IN_EYE,
            observed_tick: 128,
        },
    )
    .expect("matching observer at capture start");
    send_bridge(
        &mut session,
        &token,
        5,
        50,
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
            6,
            60,
            HlaeBridgeEvent::CaptureStopped { observed_tick: 256 },
        ),
        Err(HlaeSessionProtocolError::InvalidObserverEvidence)
    ));
    assert_eq!(session.state(), HlaeSessionState::Failed);
}

#[test]
fn player_pov_capture_accepts_only_a_matching_end_observer_check() {
    let directory = tempdir().expect("fixture");
    let demo = directory.path().join("match.dem");
    let output_root = directory.path().join("captures");
    let output = output_root.join("session-1");
    let take = output.join("take0000");
    fs::write(&demo, b"PBDEMS2").expect("demo");
    fs::create_dir_all(&take).expect("managed take");
    let paths = ValidatedCapturePaths::verify(&demo, &output_root, &output).expect("paths");
    let token = SessionToken::try_from_bytes(&token_bytes(0x3c)).expect("token");
    let observer =
        CaptureObserverContract::try_new("76561197960690195", 7).expect("observer contract");
    let mut session =
        HlaeSessionMachine::new_with_observer(token.clone(), paths, tick_contract(), observer);
    let fixture = SessionFixture {
        _directory: directory,
        demo,
        output,
    };
    reach_demo_ready_after_seek(&fixture, &token, &mut session, 128);
    for (sequence, event) in [
        HlaeBridgeEvent::ObserverVerified {
            steam_id64: "76561197960690195".to_owned(),
            observer_mode: CS2_OBSERVER_MODE_IN_EYE,
            observed_tick: 128,
        },
        HlaeBridgeEvent::CaptureStarted {
            output_directory: take.to_string_lossy().into_owned(),
            observed_tick: 128,
        },
        HlaeBridgeEvent::ObserverVerified {
            steam_id64: "76561197960690195".to_owned(),
            observer_mode: CS2_OBSERVER_MODE_IN_EYE,
            observed_tick: 256,
        },
        HlaeBridgeEvent::CaptureStopped { observed_tick: 256 },
    ]
    .into_iter()
    .enumerate()
    {
        send_bridge(
            &mut session,
            &token,
            u64::try_from(sequence).expect("sequence") + 4,
            u64::try_from(sequence).expect("arrival") * 10 + 40,
            event,
        )
        .expect("bounded player POV event");
    }

    assert_eq!(session.state(), HlaeSessionState::Finalizing);
    let evidence = session
        .observer_evidence()
        .expect("closed observer evidence");
    assert_eq!(evidence.verified_before_capture_tick(), 128);
    assert_eq!(evidence.verified_at_capture_stop_tick(), Some(256));
}

#[test]
fn player_pov_session_rejects_a_non_first_person_observer_mode() {
    let (fixture, token, mut session) = player_pov_test_session(0x3d);
    reach_demo_ready_after_seek(&fixture, &token, &mut session, 128);

    assert!(matches!(
        send_bridge(
            &mut session,
            &token,
            4,
            40,
            HlaeBridgeEvent::ObserverVerified {
                steam_id64: "76561197960690195".to_owned(),
                observer_mode: 4,
                observed_tick: 128,
            },
        ),
        Err(HlaeSessionProtocolError::InvalidObserverEvidence)
    ));
    assert_eq!(session.state(), HlaeSessionState::Failed);
}

#[test]
fn observer_contract_rejects_an_unbounded_spectator_slot() {
    for slot in [0, 65, u8::MAX] {
        assert!(matches!(
            CaptureObserverContract::try_new("76561197960690195", slot),
            Err(HlaeSessionProtocolError::InvalidObserverEvidence)
        ));
    }
}

#[test]
fn player_pov_session_rejects_observer_drift_at_capture_stop() {
    let (fixture, token, mut session) = player_pov_test_session(0x3e);
    let take = fixture.output.join("take0000");
    fs::create_dir(&take).expect("take");
    reach_demo_ready_after_seek(&fixture, &token, &mut session, 128);
    for (sequence, event) in [
        HlaeBridgeEvent::ObserverVerified {
            steam_id64: "76561197960690195".to_owned(),
            observer_mode: CS2_OBSERVER_MODE_IN_EYE,
            observed_tick: 128,
        },
        HlaeBridgeEvent::CaptureStarted {
            output_directory: take.to_string_lossy().into_owned(),
            observed_tick: 128,
        },
    ]
    .into_iter()
    .enumerate()
    {
        send_bridge(
            &mut session,
            &token,
            u64::try_from(sequence).expect("sequence") + 4,
            u64::try_from(sequence).expect("arrival") * 10 + 40,
            event,
        )
        .expect("capture start evidence");
    }

    assert!(matches!(
        send_bridge(
            &mut session,
            &token,
            6,
            60,
            HlaeBridgeEvent::ObserverVerified {
                steam_id64: "76561197960690196".to_owned(),
                observer_mode: CS2_OBSERVER_MODE_IN_EYE,
                observed_tick: 256,
            },
        ),
        Err(HlaeSessionProtocolError::InvalidObserverEvidence)
    ));
    assert_eq!(session.state(), HlaeSessionState::Failed);
}
