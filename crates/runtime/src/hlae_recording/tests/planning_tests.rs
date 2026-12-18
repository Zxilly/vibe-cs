use vibe_cs_domain::{AppConfig, DomainError, RecordingVoicePolicy};
use vibe_cs_hlae::{
    HlaeHudVisibility, HlaePlanMode, HlaePlayerPovPresentation, HlaeRadarVisibility,
    HlaeScenePresentation, HlaeVoicePolicy,
};
use vibe_cs_platform_windows::HlaeSequenceEncoderCapabilityReport;

use super::super::backend::HlaeRecordingBackend;
use super::super::planning::{
    build_player_pov_plan, build_test_camera_plan, native_target_bitrate, take_presentation,
};
use super::support::{capture, cinematic_fixture, fixture};

#[test]
fn recording_sources_preserve_motion_detail_within_the_encoder_budget() {
    let mut config = AppConfig::default();
    for (resolution, fps, bitrate) in [
        ("1280x720", 30, 13_824_000),
        ("1920x1080", 60, 62_208_000),
        ("3840x2160", 60, 80_000_000),
    ] {
        config.recording.resolution = resolution.to_owned();
        config.recording.fps = fps;
        assert_eq!(native_target_bitrate(&config).unwrap(), bitrate);
    }
}

#[test]
fn queue_item_becomes_a_closed_parser_backed_player_pov_plan() {
    let (directory, item) = fixture();
    let job = directory.path().join("job-not-created-yet");

    let plan = build_player_pov_plan(&item, &job, capture(), HlaePlayerPovPresentation::default())
        .expect("verified analysis evidence should produce a closed plan");

    assert_eq!(plan.demo_path, item.segment.demo_path);
    assert_eq!(plan.output_directory, job.join("capture"));
    assert_eq!(plan.player_id, "76561197960690195");
    assert_eq!(plan.spectator_slot, 7);
    assert_eq!((plan.start_tick, plan.end_tick), (1_000, 1_320));
    assert_eq!(plan.pre_roll_ticks, 128);
    assert!((plan.tick_rate - 64.0).abs() <= f64::EPSILON);
    assert_eq!(plan.capture, capture());
    assert!(!job.exists());
}

#[test]
fn cinematic_queue_item_becomes_an_evidence_backed_camera_plan() {
    let (directory, item) = cinematic_fixture();
    let job = directory.path().join("camera-job");

    let plan = build_test_camera_plan(&item, &job, capture(), HlaePlayerPovPresentation::default())
        .expect("camera plan");

    assert_eq!(plan.mode, HlaePlanMode::Capture);
    assert_eq!(plan.output_directory, job.join("capture"));
    assert_eq!(plan.shots.len(), 1);
    assert_eq!(plan.pre_roll_ticks, 256);
    assert_eq!(plan.shots[0].keyframes.len(), 4);
    assert_eq!(plan.shots[0].start_tick, item.segment.start_tick);
    assert_eq!(plan.shots[0].end_tick, item.segment.end_tick);
    assert_ne!(
        plan.shots[0].keyframes[0].position,
        plan.shots[0].keyframes[1].position
    );
}

#[test]
fn a_shot_without_a_presentation_records_with_the_global_defaults() {
    let mut config = AppConfig::default();
    config.recording.show_radar = false;
    config.recording.flash_alpha = 102;
    config.recording.voice = vibe_cs_domain::RecordingVoicePolicy::TargetOnly;
    let fallback = HlaeRecordingBackend::presentation(&config);
    let (_directory, item) = fixture();
    assert_eq!(item.request.presentation, None);

    assert_eq!(take_presentation(fallback, &item.request), fallback);
    assert_eq!(fallback.radar, HlaeRadarVisibility::Hidden);
    assert_eq!(fallback.voice, HlaeVoicePolicy::TargetOnly);
    assert_eq!(fallback.flash_alpha, 102);
}

#[test]
fn every_global_voice_policy_reaches_the_capture_as_itself() {
    // The old test here asserted that two booleans could not both be set.
    // They no longer exist: `RecordingDefaults.voice` is a three-valued
    // enum, so the illegal combination is unrepresentable rather than
    // rejected, and what is worth pinning now is the mapping.
    for (policy, expected) in [
        (
            vibe_cs_domain::RecordingVoicePolicy::AllPlayers,
            HlaeVoicePolicy::AllPlayers,
        ),
        (
            vibe_cs_domain::RecordingVoicePolicy::Muted,
            HlaeVoicePolicy::Muted,
        ),
        (
            vibe_cs_domain::RecordingVoicePolicy::TargetOnly,
            HlaeVoicePolicy::TargetOnly,
        ),
    ] {
        let mut config = AppConfig::default();
        config.recording.voice = policy;
        assert_eq!(HlaeRecordingBackend::presentation(&config).voice, expected);
    }
}

#[test]
fn every_take_of_one_job_resolves_its_own_presentation() {
    let (directory, mut muted) = fixture();
    let fallback = HlaeRecordingBackend::presentation(&AppConfig::default());
    muted.request.presentation = Some(vibe_cs_domain::RecordingPresentation {
        voice: RecordingVoicePolicy::Muted,
        show_hud: false,
        ..vibe_cs_domain::RecordingPresentation::default()
    });
    let mut team_voice = muted.clone();
    team_voice.item_index = 1;
    team_voice.request.presentation = Some(vibe_cs_domain::RecordingPresentation {
        voice: RecordingVoicePolicy::AllPlayers,
        ..vibe_cs_domain::RecordingPresentation::default()
    });

    let first = take_presentation(fallback, &muted.request);
    let second = take_presentation(fallback, &team_voice.request);
    assert_ne!(first, second);
    assert_eq!(first.voice, HlaeVoicePolicy::Muted);
    assert_eq!(first.hud, HlaeHudVisibility::DeathNoticesOnly);
    assert_eq!(second.voice, HlaeVoicePolicy::AllPlayers);
    assert_eq!(second.hud, HlaeHudVisibility::Visible);

    // The two takes of the same job compile into two different programs.
    let first_plan =
        build_player_pov_plan(&muted, &directory.path().join("take-0"), capture(), first)
            .expect("first take");
    let second_plan = build_player_pov_plan(
        &team_voice,
        &directory.path().join("take-1"),
        capture(),
        second,
    )
    .expect("second take");
    assert_ne!(first_plan.presentation, second_plan.presentation);
    assert_eq!(first_plan.presentation.voice, HlaeVoicePolicy::Muted);
    assert_eq!(second_plan.presentation.voice, HlaeVoicePolicy::AllPlayers);
}

#[test]
fn an_observer_take_carries_hud_radar_flash_and_voice_into_its_camera_plan() {
    let (directory, mut item) = cinematic_fixture();
    item.request.presentation = Some(vibe_cs_domain::RecordingPresentation {
        show_hud: false,
        show_radar: false,
        flash_alpha: 102,
        voice: RecordingVoicePolicy::TargetOnly,
        ..vibe_cs_domain::RecordingPresentation::default()
    });
    let fallback = HlaeRecordingBackend::presentation(&AppConfig::default());
    let presentation = take_presentation(fallback, &item.request);

    let plan = build_test_camera_plan(
        &item,
        &directory.path().join("camera-job"),
        capture(),
        presentation,
    )
    .expect("camera plan");

    assert_eq!(
        plan.presentation,
        HlaeScenePresentation {
            radar: HlaeRadarVisibility::Hidden,
            hud: HlaeHudVisibility::DeathNoticesOnly,
            flash_alpha: 102,
            voice: HlaeVoicePolicy::TargetOnly,
            voice_target_slot: item.segment.spectator_slot,
        }
    );
}

#[test]
fn an_observer_take_never_isolates_a_voice_without_parser_evidence() {
    let (directory, mut item) = cinematic_fixture();
    item.segment.spectator_slot = None;
    item.request.presentation = Some(vibe_cs_domain::RecordingPresentation {
        voice: RecordingVoicePolicy::TargetOnly,
        ..vibe_cs_domain::RecordingPresentation::default()
    });
    let fallback = HlaeRecordingBackend::presentation(&AppConfig::default());
    let presentation = take_presentation(fallback, &item.request);

    let error = build_test_camera_plan(
        &item,
        &directory.path().join("camera-job"),
        capture(),
        presentation,
    )
    .expect_err("an isolated voice needs the parser-backed spectator slot");

    assert!(matches!(error, DomainError::DependencyUnavailable(_)));
    assert!(error.to_string().contains("reanalyzed"));

    // Every other voice policy still records without that evidence.
    item.request.presentation = Some(vibe_cs_domain::RecordingPresentation {
        voice: RecordingVoicePolicy::Muted,
        ..vibe_cs_domain::RecordingPresentation::default()
    });
    let muted = take_presentation(fallback, &item.request);
    build_test_camera_plan(
        &item,
        &directory.path().join("camera-job"),
        capture(),
        muted,
    )
    .expect("muting everyone needs no spectator slot");
}

#[test]
fn missing_or_conflicting_parser_evidence_never_guesses_a_spectator_target() {
    let (directory, mut item) = fixture();
    let job = directory.path().join("job");
    item.segment.spectator_slot = None;
    let slot_error =
        build_player_pov_plan(&item, &job, capture(), HlaePlayerPovPresentation::default())
            .expect_err("missing current observer evidence must require reanalysis");
    assert!(slot_error.to_string().contains("reanalyzed"));

    item.segment.spectator_slot = Some(7);
    item.segment.verified_total_ticks = None;
    let ticks_error =
        build_player_pov_plan(&item, &job, capture(), HlaePlayerPovPresentation::default())
            .expect_err("estimated total ticks must not be accepted");
    assert!(ticks_error.to_string().contains("reanalyzed"));
}

#[test]
fn native_encoder_inventory_requires_both_h264_and_aac_before_capture() {
    let report = HlaeSequenceEncoderCapabilityReport {
        status:
            vibe_cs_platform_windows::HlaeSequenceEncoderProbeStatus::EncoderCandidatesRegistered,
        media_foundation_started: true,
        registered_h264_encoder_count: 1,
        registered_hardware_h264_encoder_count: 0,
        registered_aac_encoder_count: 0,
        end_to_end_mp4_encode_verified: false,
        detail: "test inventory".to_owned(),
    };
    let error = HlaeRecordingBackend::verify_native_encoder_candidates(&report, true)
        .expect_err("capture with game audio must require an AAC encoder");
    assert!(matches!(error, DomainError::DependencyUnavailable(_)));
    assert!(error.to_string().contains("AAC"));

    let video_only = HlaeRecordingBackend::verify_native_encoder_candidates(&report, false);
    assert!(video_only.is_ok());
}
