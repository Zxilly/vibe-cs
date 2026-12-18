use std::path::Path;

use uuid::Uuid;
use vibe_cs_domain::{DomainError, EventKind, MatchAnalysis};

use super::{
    super::{authoritative_tick_rate, build_segment_plan},
    fixtures::fixture,
};

#[tokio::test]
async fn segment_mapping_uses_analysis_rate_rolls_and_unique_safe_outputs() {
    let (_root, storage, _port, job) = fixture(false).await;
    let request = &job.items[0];
    let demo = storage
        .get_demo(request.demo_id)
        .await
        .expect("read demo")
        .expect("demo");
    let mut request = request.clone();
    request.title = "Ace / ../ dangerous : title".to_owned();
    request.start_tick = 640;
    request.end_tick = 1_280;
    request.pre_roll_seconds = 1.0;
    request.post_roll_seconds = 0.5;
    let analysis = MatchAnalysis {
        demo_id: demo.id,
        map_name: "de_test".to_owned(),
        tick_rate: 128.0,
        duration_seconds: 30.0,
        verified_total_ticks: Some(3_840),
        timeline_events: std::collections::BTreeMap::new(),
        teams: Vec::new(),
        players: vec![vibe_cs_domain::PlayerStats {
            steam_id: "player".to_owned(),
            spectator_slot: Some(7),
            name: "Player".to_owned(),
            team: "T".to_owned(),
            kills: 0,
            deaths: 0,
            assists: 0,
            headshots: 0,
            damage: 0,
            adr: 0.0,
            kill_death_ratio: 0.0,
            score: 0,
        }],
        rounds: Vec::new(),
        highlights: Vec::new(),
    };
    let tick_rate = authoritative_tick_rate(Some(&analysis)).expect("authoritative tick rate");
    assert!((tick_rate - 128.0).abs() < f64::EPSILON);
    assert!(matches!(
        authoritative_tick_rate(None),
        Err(DomainError::DependencyUnavailable(message)) if message.contains("reanalyzed")
    ));

    let demo_path = std::path::absolute(&demo.path).expect("absolute demo path");
    let first = build_segment_plan(
        &request,
        &demo,
        Some(&analysis),
        demo_path.clone(),
        tick_rate,
        Uuid::from_u128(1),
    )
    .expect("first segment");
    let second = build_segment_plan(
        &request,
        &demo,
        Some(&analysis),
        demo_path.clone(),
        tick_rate,
        Uuid::from_u128(2),
    )
    .expect("second segment");

    assert_eq!(first.start_tick, 512);
    assert_eq!(first.end_tick, 1_344);
    assert!((first.tick_rate - 128.0).abs() < f64::EPSILON);
    assert_eq!(first.metadata["tick_rate_source"], "persisted_analysis");
    for retired in [
        "show_keyboard_requested",
        "show_kill_fx_requested",
        "fade_requested",
        "kill_track",
        "input_track",
        "input_state_bus",
    ] {
        assert!(first.metadata.get(retired).is_none());
    }
    assert_eq!(first.spectator_slot, Some(7));
    assert_eq!(first.verified_total_ticks, Some(3_840));
    let mut ambiguous_analysis = analysis.clone();
    let mut conflicting_player = ambiguous_analysis.players[0].clone();
    conflicting_player.steam_id = "another-player".to_owned();
    ambiguous_analysis.players.push(conflicting_player);
    let ambiguous = build_segment_plan(
        &request,
        &demo,
        Some(&ambiguous_analysis),
        std::path::absolute(&demo.path).expect("absolute demo path"),
        tick_rate,
        Uuid::from_u128(4),
    )
    .expect("ambiguous analysis remains representable for fail-closed preflight");
    assert_eq!(ambiguous.spectator_slot, None);
    assert_ne!(first.output_file_name, second.output_file_name);
    assert!(
        Path::new(&first.output_file_name)
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("mp4"))
    );
    assert_eq!(
        Path::new(&first.output_file_name)
            .file_name()
            .and_then(|name| name.to_str()),
        Some(first.output_file_name.as_str())
    );
    assert!(!first.output_file_name.contains(['/', '\\', ':']));
}

#[tokio::test]
async fn winning_kill_post_roll_uses_next_round_and_demo_bounds() {
    let (_root, storage, _port, job) = fixture(false).await;
    let mut request = job.items[0].clone();
    let demo = storage.get_demo(request.demo_id).await.unwrap().unwrap();
    let mut analysis = storage
        .get_analysis(request.demo_id)
        .await
        .unwrap()
        .unwrap();
    analysis.verified_total_ticks = Some(100_000);
    let round = |number, start_tick, end_tick| vibe_cs_domain::RoundSummary {
        number,
        start_tick,
        end_tick,
        winner: "A".to_owned(),
        reason: "elimination".to_owned(),
        team_a_score: number,
        team_b_score: 0,
        events: Vec::new(),
    };
    analysis.rounds = vec![round(12, 91_075, 98_308), round(13, 99_000, 99_950)];
    analysis.rounds[0]
        .events
        .push(vibe_cs_domain::TimelineEvent {
            id: "winning-kill".to_owned(),
            tick: 98_308,
            seconds: 1_536.062_5,
            kind: EventKind::Kill,
            actor: Some("player".to_owned()),
            target: Some("opponent".to_owned()),
            weapon: None,
            headshot: false,
            penetrated: false,
            position: None,
            detail: serde_json::Value::Null,
        });
    request.start_tick = 97_918;
    request.end_tick = 98_308;
    request.post_roll_seconds = 26.0 / 64.0;
    let plan = build_segment_plan(
        &request,
        &demo,
        Some(&analysis),
        std::path::absolute(&demo.path).unwrap(),
        64.0,
        Uuid::new_v4(),
    )
    .expect("post-roll after the winning kill is still playable");
    assert_eq!((plan.start_tick, plan.end_tick), (97_918, 98_334));

    request.post_roll_seconds = 0.0;
    request.start_tick = 98_320;
    request.end_tick = 98_999;
    assert!(
        build_segment_plan(
            &request,
            &demo,
            Some(&analysis),
            std::path::absolute(&demo.path).unwrap(),
            64.0,
            Uuid::new_v4()
        )
        .is_ok()
    );
    request.end_tick = 99_000;
    let error = build_segment_plan(
        &request,
        &demo,
        Some(&analysis),
        std::path::absolute(&demo.path).unwrap(),
        64.0,
        Uuid::new_v4(),
    )
    .expect_err("cannot include the next round reset");
    assert!(matches!(error, DomainError::InvalidInput(message) if message.contains("round")));

    request.start_tick = 99_800;
    request.end_tick = 100_000;
    let plan = build_segment_plan(
        &request,
        &demo,
        Some(&analysis),
        std::path::absolute(&demo.path).unwrap(),
        64.0,
        Uuid::new_v4(),
    )
    .expect("final round can include the remaining verified Demo footage");
    assert_eq!(plan.end_tick, 100_000);
    request.end_tick = 100_001;
    let error = build_segment_plan(
        &request,
        &demo,
        Some(&analysis),
        std::path::absolute(&demo.path).unwrap(),
        64.0,
        Uuid::new_v4(),
    )
    .expect_err("cannot record beyond the verified Demo boundary");
    assert!(matches!(error, DomainError::InvalidInput(message) if message.contains("Demo")));
}

#[tokio::test]
async fn capture_plan_rejects_unsafe_ranges_instead_of_shortening_them() {
    let (_root, storage, _port, job) = fixture(false).await;
    let demo = storage
        .get_demo(job.items[0].demo_id)
        .await
        .expect("read demo")
        .expect("demo");
    let mut request = job.items[0].clone();
    request.highlight_id = Some("round-one-highlight".to_owned());
    request.start_tick = 1_000;
    request.end_tick = 1_200;
    request.pre_roll_seconds = 1.0;
    request.post_roll_seconds = 2.0;
    let analysis = MatchAnalysis {
        demo_id: demo.id,
        map_name: "de_test".to_owned(),
        tick_rate: 64.0,
        duration_seconds: 30.0,
        verified_total_ticks: Some(1_920),
        timeline_events: std::collections::BTreeMap::new(),
        teams: Vec::new(),
        players: vec![vibe_cs_domain::PlayerStats {
            steam_id: "player".to_owned(),
            spectator_slot: Some(7),
            name: "Player".to_owned(),
            team: "T".to_owned(),
            kills: 0,
            deaths: 0,
            assists: 0,
            headshots: 0,
            damage: 0,
            adr: 0.0,
            kill_death_ratio: 0.0,
            score: 0,
        }],
        rounds: vec![vibe_cs_domain::RoundSummary {
            number: 1,
            start_tick: 900,
            end_tick: 1_250,
            winner: "A".to_owned(),
            reason: "elimination".to_owned(),
            team_a_score: 1,
            team_b_score: 0,
            events: vec![vibe_cs_domain::TimelineEvent {
                id: "player-death".to_owned(),
                tick: 1_220,
                seconds: 19.0625,
                kind: EventKind::Kill,
                actor: Some("opponent".to_owned()),
                target: Some("player".to_owned()),
                weapon: Some("ak47".to_owned()),
                headshot: false,
                penetrated: false,
                position: None,
                detail: serde_json::Value::Null,
            }],
        }],
        highlights: vec![vibe_cs_domain::Highlight {
            id: "round-one-highlight".to_owned(),
            player_id: "player".to_owned(),
            round: 1,
            start_tick: 1_000,
            end_tick: 1_200,
            kind: vibe_cs_domain::HighlightKind::MultiKill,
            title: "4K".to_owned(),
            description: String::new(),
            score: 1.0,
            tags: Vec::new(),
            victims: Vec::new(),
        }],
    };

    let mut analysis = analysis;
    let mut next_round = analysis.rounds[0].clone();
    next_round.number = 2;
    next_round.start_tick = 1_300;
    next_round.end_tick = 1_500;
    next_round.events.clear();
    analysis.rounds.push(next_round);

    let error = build_segment_plan(
        &request,
        &demo,
        Some(&analysis),
        std::path::absolute(&demo.path).expect("absolute demo path"),
        64.0,
        Uuid::from_u128(5),
    )
    .expect_err("cross-round request must not silently produce a shorter Take");
    assert!(matches!(error, DomainError::InvalidInput(message) if message.contains("round")));

    request.post_roll_seconds = 0.5;
    let error = build_segment_plan(
        &request,
        &demo,
        Some(&analysis),
        std::path::absolute(&demo.path).expect("absolute demo path"),
        64.0,
        Uuid::from_u128(6),
    )
    .expect_err("POV request crossing player death must not be shortened");
    assert!(matches!(error, DomainError::InvalidInput(message) if message.contains("death")));

    request.camera_style = vibe_cs_domain::HlaeCameraStyle::Static;
    let segment = build_segment_plan(
        &request,
        &demo,
        Some(&analysis),
        std::path::absolute(&demo.path).unwrap(),
        64.0,
        Uuid::new_v4(),
    )
    .expect("observer cameras retain their legal post-death interval");
    assert_eq!(segment.end_tick, 1_232);
    assert_eq!(segment.recordable_end_tick, Some(1_299));
    request.camera_style = vibe_cs_domain::HlaeCameraStyle::Pov;

    let mut victim_analysis = analysis.clone();
    let mut victim = victim_analysis.players[0].clone();
    victim.steam_id = "victim".to_owned();
    victim.spectator_slot = Some(8);
    victim_analysis.players.push(victim);
    victim_analysis.highlights[0]
        .victims
        .push("victim".to_owned());
    let mut death = victim_analysis.rounds[0].events[0].clone();
    death.id = "victim-death".to_owned();
    death.tick = 1_210;
    death.seconds = 1_210.0 / 64.0;
    death.actor = Some("player".to_owned());
    death.target = Some("victim".to_owned());
    victim_analysis.rounds[0].events.push(death);
    request.victim_pov = true;
    let segment = build_segment_plan(
        &request,
        &demo,
        Some(&victim_analysis),
        std::path::absolute(&demo.path).unwrap(),
        64.0,
        Uuid::new_v4(),
    )
    .expect("an explicitly requested victim reaction retains its existing capture semantics");
    assert_eq!(segment.player_id, "victim");
    assert_eq!(segment.end_tick, 1_232);
    assert_eq!(segment.recordable_end_tick, Some(1_299));
    request.victim_pov = false;

    request.pre_roll_seconds = 0.0;
    request.post_roll_seconds = 0.0;
    let segment = build_segment_plan(
        &request,
        &demo,
        Some(&analysis),
        std::path::absolute(&demo.path).expect("absolute demo path"),
        64.0,
        Uuid::from_u128(7),
    )
    .expect("explicit safe capture span");
    assert_eq!((segment.start_tick, segment.end_tick), (1_000, 1_200));
    assert_eq!(segment.recordable_end_tick, Some(1_219));

    request.highlight_id = None;
    request.end_tick = 1_230;
    let error = build_segment_plan(
        &request,
        &demo,
        Some(&analysis),
        std::path::absolute(&demo.path).expect("absolute demo path"),
        64.0,
        Uuid::from_u128(8),
    )
    .expect_err("manual capture must obey the same POV evidence");
    assert!(matches!(error, DomainError::InvalidInput(message) if message.contains("death")));

    request.highlight_id = Some("round-one-highlight".to_owned());
    request.start_tick = 1_320;
    request.end_tick = 1_400;
    let segment = build_segment_plan(
        &request,
        &demo,
        Some(&analysis),
        std::path::absolute(&demo.path).expect("absolute demo path"),
        64.0,
        Uuid::from_u128(9),
    )
    .expect("a highlight label must not replace the explicit capture interval");
    assert_eq!((segment.start_tick, segment.end_tick), (1_320, 1_400));
}
