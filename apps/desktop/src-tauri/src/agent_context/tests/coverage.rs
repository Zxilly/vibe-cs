use serde_json::json;
use uuid::Uuid;
use vibe_cs_domain::ProjectEditOperation;

use super::project;
use crate::agent_context::{
    clip_event_coverage, demo_evidence_with_capture_bounds, reference::editing_reference,
};

#[test]
fn capture_window_validation_is_independent_of_used_events_and_respects_camera_identity() {
    use vibe_cs_domain::{
        CaptureIntent, EventKind, Highlight, HighlightKind, HlaeCameraStyle, MatchAnalysis,
        RoundSummary, TimelineEvent,
    };
    let template = editing_reference(&project(), &json!({"topic":"text"})).unwrap();
    let operation: ProjectEditOperation =
        serde_json::from_value(template["reference"]["examplePatch"]["operations"][0].clone())
            .unwrap();
    let ProjectEditOperation::InsertTrack { mut track, .. } = operation else {
        panic!("clip fixture");
    };
    let mut clip = track.clips.remove(0);
    clip.text = None;
    clip.placement.duration = 6.0;
    clip.placement.source_out = 6.0;
    let demo_id = Uuid::new_v4();
    let player_id = "76561198041683378";
    clip.capture_intent = Some(CaptureIntent {
        demo_id,
        highlight_id: Some("clip-15".to_owned()),
        player_id: player_id.to_owned(),
        start_tick: 97_918,
        end_tick: 98_334,
        pre_roll_seconds: 0.0,
        post_roll_seconds: 0.0,
        victim_pov: false,
        camera_style: HlaeCameraStyle::Pov,
        camera_keys: Vec::new(),
        presentation: None,
    });
    let event = |tick, actor: &str, target: &str| TimelineEvent {
        id: format!("kill-{tick}"),
        tick,
        seconds: 0.0,
        kind: EventKind::Kill,
        actor: Some(actor.to_owned()),
        target: Some(target.to_owned()),
        weapon: None,
        headshot: false,
        penetrated: false,
        position: None,
        detail: json!({}),
    };
    let mut analysis = MatchAnalysis {
        demo_id,
        map_name: "de_anubis".to_owned(),
        tick_rate: 64.0,
        duration_seconds: 1562.5,
        verified_total_ticks: Some(100_000),
        timeline_events: std::collections::BTreeMap::new(),
        players: Vec::new(),
        teams: Vec::new(),
        rounds: vec![
            RoundSummary {
                number: 1,
                start_tick: 97_000,
                end_tick: 98_600,
                winner: String::new(),
                reason: String::new(),
                team_a_score: 1,
                team_b_score: 0,
                events: vec![
                    event(98_280, player_id, "opponent"),
                    event(98_308, "opponent", player_id),
                ],
            },
            RoundSummary {
                number: 2,
                start_tick: 99_000,
                end_tick: 99_500,
                winner: String::new(),
                reason: String::new(),
                team_a_score: 1,
                team_b_score: 1,
                events: Vec::new(),
            },
        ],
        highlights: vec![Highlight {
            id: "clip-15".to_owned(),
            player_id: player_id.to_owned(),
            round: 1,
            start_tick: 98_200,
            end_tick: 98_300,
            kind: HighlightKind::OneTap,
            title: "NiKo kill".to_owned(),
            description: String::new(),
            score: 1.0,
            tags: Vec::new(),
            victims: Vec::new(),
        }],
    };
    let report = clip_event_coverage(&clip, &analysis).unwrap();
    assert_eq!(
        report["usedRange"],
        json!({"startTick":97_918,"endTickExclusive":98_302})
    );
    assert_eq!(report["sourceWindowWithinCapture"], true);
    assert_eq!(report["eventCoverage"]["status"], "complete");
    assert_eq!(report["captureValidation"]["status"], "blocked");
    assert_eq!(
        report["captureValidation"]["issues"],
        json!(["ordinary_pov_reaches_player_death"])
    );
    assert_eq!(
        report["captureValidation"]["limits"]["playerDeathTick"],
        98_308
    );

    clip.capture_intent.as_mut().unwrap().end_tick = 98_308;
    assert_eq!(
        clip_event_coverage(&clip, &analysis).unwrap()["captureValidation"]["status"],
        "blocked"
    );
    clip.capture_intent.as_mut().unwrap().end_tick = 98_306;
    assert_eq!(
        clip_event_coverage(&clip, &analysis).unwrap()["captureValidation"]["status"],
        "within_known_bounds"
    );

    let capture = clip.capture_intent.as_mut().unwrap();
    capture.end_tick = 98_334;
    capture.victim_pov = true;
    let victim = clip_event_coverage(&clip, &analysis).unwrap();
    assert_eq!(victim["captureValidation"]["status"], "requires_preflight");
    assert_eq!(victim["captureValidation"]["issues"], json!([]));
    assert_eq!(
        victim["captureValidation"]["unchecked"],
        json!(["victim_camera_identity_and_death"])
    );
    assert!(victim["captureValidation"]["limits"]["playerDeathTick"].is_null());

    let capture = clip.capture_intent.as_mut().unwrap();
    capture.victim_pov = false;
    capture.end_tick = 100_001;
    let eof = clip_event_coverage(&clip, &analysis).unwrap();
    assert!(
        eof["captureValidation"]["issues"]
            .as_array()
            .unwrap()
            .contains(&json!("after_verified_demo_end"))
    );
    let capture = clip.capture_intent.as_mut().unwrap();
    capture.start_tick = 99_100;
    capture.end_tick = 99_490;
    analysis.verified_total_ticks = None;
    assert_eq!(
        clip_event_coverage(&clip, &analysis).unwrap()["captureValidation"]["status"],
        "requires_preflight"
    );
}

#[test]
fn capture_bounds_come_from_matching_rounds_and_player_death_events_before_filtering() {
    use vibe_cs_domain::{
        EventKind, Highlight, HighlightKind, MatchAnalysis, PlayerStats, RoundSummary,
        TimelineEvent,
    };
    let event = |tick, kind, target: &str| TimelineEvent {
        id: format!("event-{tick}"),
        tick,
        seconds: f64::from(u32::try_from(tick).expect("fixture tick")) / 64.0,
        kind,
        actor: Some("opponent".to_owned()),
        target: Some(target.to_owned()),
        weapon: None,
        headshot: false,
        penetrated: false,
        position: None,
        detail: json!({}),
    };
    let highlight = |id: &str, player: &str, round, start_tick, score| Highlight {
        id: id.to_owned(),
        player_id: player.to_owned(),
        round,
        start_tick,
        end_tick: start_tick + 50,
        kind: HighlightKind::OneTap,
        title: id.to_owned(),
        description: String::new(),
        score,
        tags: Vec::new(),
        victims: Vec::new(),
    };
    let analysis = MatchAnalysis {
        demo_id: Uuid::new_v4(),
        map_name: "de_mirage".to_owned(),
        tick_rate: 64.0,
        duration_seconds: 30.0,
        verified_total_ticks: Some(1920),
        timeline_events: std::collections::BTreeMap::new(),
        teams: Vec::new(),
        players: vec![PlayerStats {
            steam_id: "niko".to_owned(),
            spectator_slot: Some(1),
            name: "NiKo".to_owned(),
            team: "team".to_owned(),
            kills: 1,
            deaths: 1,
            assists: 0,
            headshots: 1,
            damage: 100,
            adr: 50.0,
            kill_death_ratio: 1.0,
            score: 0,
        }],
        rounds: vec![
            RoundSummary {
                number: 1,
                start_tick: 100,
                end_tick: 900,
                winner: String::new(),
                reason: String::new(),
                team_a_score: 1,
                team_b_score: 0,
                events: vec![
                    event(300, EventKind::Damage, "niko"),
                    event(400, EventKind::Kill, "other"),
                    event(550, EventKind::Kill, "niko"),
                    event(500, EventKind::Kill, "niko"),
                ],
            },
            RoundSummary {
                number: 2,
                start_tick: 1000,
                end_tick: 1800,
                winner: String::new(),
                reason: String::new(),
                team_a_score: 1,
                team_b_score: 1,
                events: vec![event(1200, EventKind::Kill, "other")],
            },
        ],
        highlights: vec![
            highlight("first", "niko", 1, 350, 0.8),
            highlight("second", "niko", 2, 1100, 0.9),
            highlight("missing", "niko", 99, 1850, 0.1),
            highlight("other", "other", 1, 400, 1.0),
        ],
    };
    let evidence = demo_evidence_with_capture_bounds(&analysis).expect("analysis evidence");
    assert_eq!(
        evidence["highlights"][0]["captureBounds"],
        json!({
            "roundStartTick":100, "roundEndTick":900, "playerDeathTick":500,
            "recordableEndTick":999,"nextRoundStartTick":1000,"demoEndTick":1920
        })
    );
    assert_eq!(
        evidence["highlights"][2]["captureBounds"],
        json!({
            "roundStartTick":null, "roundEndTick":null, "playerDeathTick":null,
            "recordableEndTick":null,"nextRoundStartTick":null,"demoEndTick":null
        })
    );
    let selected = vibe_cs_agent::query_demo_evidence(
        &evidence,
        &json!({"playerName":"NiKo","kinds":["one_tap"],"maximumHighlights":1}),
    )
    .expect("targeted evidence");
    assert_eq!(selected["highlights"].as_array().unwrap().len(), 1);
    assert_eq!(selected["highlights"][0]["id"], "second");
    assert_eq!(
        selected["highlights"][0]["captureBounds"],
        json!({
            "roundStartTick":1000, "roundEndTick":1800, "playerDeathTick":null,
            "recordableEndTick":1920,"nextRoundStartTick":null,"demoEndTick":1920
        })
    );
    assert_eq!(selected["rounds"].as_array().unwrap().len(), 0);
    assert!(selected["evidence_query"]["truncated"].as_bool().unwrap());
}
