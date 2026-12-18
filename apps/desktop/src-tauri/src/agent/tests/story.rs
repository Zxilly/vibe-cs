use std::collections::HashMap;

use serde_json::json;
use uuid::Uuid;
use vibe_cs_domain::{HlaeCameraStyle, RecordingVoicePolicy, TimelineClipMaterial};

use super::story_input;
use crate::agent::{
    story::{
        StoryCameraIntent, StoryClipInput, StoryPresentationInput, reuse_compatible_story_take,
    },
    types::{AgentChatInput, validate_workspace_context},
};

#[test]
fn story_source_offset_is_explicit_and_does_not_change_timeline_duration() {
    let input: StoryClipInput = serde_json::from_value(json!({
        "name":"Winning shot", "demoId":Uuid::new_v4(), "playerId":"76561198041683378",
        "startTick":173_150, "endTick":173_950, "preRollSeconds":2.0, "postRollSeconds":0.5,
        "sourceInSeconds":0.75, "durationSeconds":14.0, "cameraStyle":"pov",
        "cameraIntent":"player_pov", "rationale":"retain the winning kill in the visible slice"
    }))
    .expect("explicit source offset");
    let clip = input.into_timeline_clip(30.0);
    assert!((clip.placement.source_in - 0.75).abs() < f64::EPSILON);
    assert!((clip.placement.source_out - 14.75).abs() < f64::EPSILON);
    assert!((clip.placement.duration - 14.0).abs() < f64::EPSILON);
    assert!((clip.placement.start - 30.0).abs() < f64::EPSILON);
}

#[test]
fn used_window_coverage_excludes_an_event_exactly_at_source_out() {
    use vibe_cs_domain::{
        EventKind, Highlight, HighlightKind, MatchAnalysis, RoundSummary, TimelineEvent,
    };
    let mut input = story_input();
    input.start_tick = 173_150;
    input.end_tick = 173_950;
    input.pre_roll_seconds = 2.0;
    input.post_roll_seconds = 0.5;
    input.duration_seconds = 14.0;
    let mut clip = input.into_timeline_clip(30.0);
    clip.placement.source_in = 0.25;
    clip.placement.source_out = 14.25;
    let capture = clip.capture_intent.as_ref().unwrap();
    let analysis = MatchAnalysis {
        demo_id: capture.demo_id,
        map_name: "de_mirage".to_owned(),
        tick_rate: 64.0,
        duration_seconds: 3000.0,
        verified_total_ticks: Some(200_000),
        timeline_events: std::collections::BTreeMap::new(),
        teams: Vec::new(),
        players: Vec::new(),
        rounds: vec![RoundSummary {
            number: 7,
            start_tick: 170_000,
            end_tick: 173_950,
            winner: "A".to_owned(),
            reason: "elimination".to_owned(),
            team_a_score: 4,
            team_b_score: 3,
            events: vec![TimelineEvent {
                id: "winning-kill".to_owned(),
                tick: 173_950,
                seconds: 0.0,
                kind: EventKind::Kill,
                actor: Some(capture.player_id.clone()),
                target: Some("opponent".to_owned()),
                weapon: None,
                headshot: true,
                penetrated: false,
                position: None,
                detail: json!({}),
            }],
        }],
        highlights: vec![Highlight {
            id: capture.highlight_id.clone().unwrap(),
            player_id: capture.player_id.clone(),
            round: 7,
            start_tick: 173_150,
            end_tick: 173_950,
            kind: HighlightKind::OneTap,
            title: "Winning kill".to_owned(),
            description: String::new(),
            score: 1.0,
            tags: Vec::new(),
            victims: Vec::new(),
        }],
    };
    let missed = crate::agent_context::clip_event_coverage(&clip, &analysis).unwrap();
    assert_eq!(missed["captureRange"]["startTick"], 173_022);
    assert_eq!(
        missed["usedRange"],
        json!({"startTick":173_038,"endTickExclusive":173_934})
    );
    assert_eq!(missed["eventCoverage"]["missingEvents"][0]["tick"], 173_950);
    clip.placement.source_in = 0.5;
    clip.placement.source_out = 14.5;
    let boundary = crate::agent_context::clip_event_coverage(&clip, &analysis).unwrap();
    assert_eq!(boundary["usedRange"]["endTickExclusive"], 173_950);
    assert_eq!(boundary["eventCoverage"]["visibleCount"], 0);
    clip.placement.source_in = 0.75;
    clip.placement.source_out = 14.75;
    let included = crate::agent_context::clip_event_coverage(&clip, &analysis).unwrap();
    assert_eq!(included["eventCoverage"]["visibleCount"], 1);
    assert_eq!(included["eventCoverage"]["status"], "complete");
    assert!((clip.placement.duration - 14.0).abs() < f64::EPSILON);
}

#[test]
fn workspace_context_preserves_timeline_selection_and_validates_time_positions() {
    let project_id = uuid::Uuid::from_u128(1);
    let clip_id = uuid::Uuid::from_u128(2);
    let track_id = uuid::Uuid::from_u128(3);
    let workspace = serde_json::json!({
        "projectId": project_id, "lens":"multitrack", "selectedClipId":clip_id,
        "selectedClipIds":[clip_id], "targetTrackId":track_id, "targetTrackIds":[track_id],
        "playheadSeconds":12.5, "rangeInSeconds":10.0, "rangeOutSeconds":20.0
    });
    let input = serde_json::json!({
        "requestId":uuid::Uuid::new_v4(), "sessionId":uuid::Uuid::new_v4(),
        "projectId":project_id, "message":"Shorten this range", "retryOf":null, "workspaceContext":workspace
    });
    let parsed: AgentChatInput = serde_json::from_value(input.clone()).expect("view context");
    validate_workspace_context(&parsed).expect("valid view times");
    assert_eq!(
        serde_json::to_value(&parsed.workspace_context).unwrap(),
        workspace
    );
    for field in ["playheadSeconds", "rangeInSeconds", "rangeOutSeconds"] {
        let mut invalid = input.clone();
        invalid["workspaceContext"][field] = serde_json::json!(-1);
        let parsed = serde_json::from_value(invalid).expect("numeric context");
        assert!(validate_workspace_context(&parsed).is_err());
    }
}

#[test]
fn agent_story_clip_preserves_complex_hlae_camera_design() {
    let mut input = story_input();
    input.camera_style = HlaeCameraStyle::Crane;
    input.camera_intent = StoryCameraIntent::RiseAfterClimax;
    input.rationale =
        "Rise above the verified final engagement after the last elimination.".to_owned();
    input.presentation = Some(StoryPresentationInput {
        camera_fov: 90.0,
        viewmodel_fov: 68.0,
        flash_alpha: 96,
        show_hud: false,
        show_radar: false,
        voice: RecordingVoicePolicy::Muted,
    });

    input
        .validate_camera_design()
        .expect("purposeful camera design");
    let clip = input.into_timeline_clip(0.0);
    let capture = clip.capture_intent.expect("Capture Intent");
    assert_eq!(capture.camera_style, HlaeCameraStyle::Crane);
    assert_eq!(
        capture
            .presentation
            .expect("per-shot presentation")
            .flash_alpha,
        96
    );
    assert_eq!(clip.metadata["camera_intent"], "rise_after_climax");
    assert!(
        clip.metadata["camera_rationale"]
            .as_str()
            .is_some_and(|value| value.contains("final engagement"))
    );
}

#[test]
fn agent_story_clip_rejects_a_camera_style_that_does_not_match_its_intent() {
    let mut input = story_input();
    input.camera_style = HlaeCameraStyle::Flyby;
    input.camera_intent = StoryCameraIntent::HoldCrossfire;

    let error = input
        .validate_camera_design()
        .expect_err("a flyby cannot hold a readable crossfire");
    assert!(error.contains("does not express its camera intent"));
    assert!(error.contains("hold_crossfire"));
    assert!(error.contains("[\"static\"]"));
}

#[test]
fn whole_story_replan_reuses_a_covering_take_once_without_changing_target_timing() {
    let mut recorded = story_input()
        .into_timeline_clip(0.0)
        .with_recorded_take(Uuid::from_u128(20), Uuid::from_u128(21), 20.0)
        .expect("recorded Story Take");
    recorded.id = Uuid::from_u128(22);
    recorded.placement.volume = 0.5;
    recorded.metadata["review"] = json!("keep");
    let fingerprint = recorded
        .capture_intent
        .as_ref()
        .expect("Capture Intent")
        .fingerprint()
        .expect("fingerprint");
    let mut candidates = HashMap::from([(fingerprint, vec![recorded.clone()])]);

    let reused =
        reuse_compatible_story_take(story_input().into_timeline_clip(30.0), &mut candidates)
            .expect("compatible Take");

    assert_eq!(reused.id, recorded.id);
    assert!((reused.placement.start - 30.0).abs() < f64::EPSILON);
    assert!((reused.placement.duration - 12.0).abs() < f64::EPSILON);
    assert!((reused.placement.source_out - 12.0).abs() < f64::EPSILON);
    assert!((reused.placement.volume - 0.5).abs() < f64::EPSILON);
    assert_eq!(reused.metadata["review"], "keep");
    assert_eq!(
        reused.materialization_state().expect("material state"),
        vibe_cs_domain::TimelineClipMaterializationState::Recorded
    );

    let duplicate =
        reuse_compatible_story_take(story_input().into_timeline_clip(42.0), &mut candidates)
            .expect("duplicate Story clip");
    assert!(matches!(duplicate.material, TimelineClipMaterial::Planned));
    assert_ne!(duplicate.id, recorded.id);
}

#[test]
fn story_take_reuse_skips_short_candidates_and_preserves_them_for_shorter_placements() {
    let target = story_input().into_timeline_clip(30.0);
    let short = story_input()
        .into_timeline_clip(0.0)
        .with_recorded_take(Uuid::from_u128(30), Uuid::from_u128(31), 6.0)
        .unwrap();
    let long = story_input()
        .into_timeline_clip(0.0)
        .with_recorded_take(Uuid::from_u128(40), Uuid::from_u128(41), 20.0)
        .unwrap();
    let fingerprint = target
        .capture_intent
        .as_ref()
        .unwrap()
        .fingerprint()
        .unwrap();
    let mut candidates = HashMap::from([(fingerprint.clone(), vec![short.clone()])]);
    let planned = reuse_compatible_story_take(target.clone(), &mut candidates).unwrap();
    assert_eq!(planned, target);
    candidates
        .get_mut(&fingerprint)
        .unwrap()
        .insert(0, long.clone());
    let reused = reuse_compatible_story_take(target.clone(), &mut candidates).unwrap();
    assert_eq!(reused.id, long.id);
    assert_eq!(reused.placement, target.placement);
    assert_eq!(
        reused.materialization_state().unwrap(),
        vibe_cs_domain::TimelineClipMaterializationState::Recorded
    );
    let mut shorter = story_input();
    shorter.duration_seconds = 4.0;
    let reused_short =
        reuse_compatible_story_take(shorter.into_timeline_clip(42.0), &mut candidates).unwrap();
    assert_eq!(reused_short.id, short.id);
    assert_eq!(
        reused_short.materialization_state().unwrap(),
        vibe_cs_domain::TimelineClipMaterializationState::Recorded
    );
}
