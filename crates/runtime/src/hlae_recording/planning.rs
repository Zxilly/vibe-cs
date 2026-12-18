use std::path::Path;

use vibe_cs_domain::{AppConfig, DomainError, RecordingRequest, RecordingVoicePolicy};
use vibe_cs_hlae::{
    CaptureSettings, HlaeHudVisibility, HlaePlan, HlaePlanMode, HlaePlayerPovCapturePlan,
    HlaePlayerPovPresentation, HlaeRadarVisibility, HlaeScenePresentation, HlaeVoicePolicy,
    validate_hlae_plan,
};

use crate::{PreparedRecording, RuntimeHlaeCaptureProgram};

use super::{MAXIMUM_NATIVE_BITRATE_BPS, MINIMUM_NATIVE_BITRATE_BPS};

pub(super) fn build_player_pov_plan(
    item: &PreparedRecording,
    managed_job_root: &Path,
    capture: CaptureSettings,
    presentation: HlaePlayerPovPresentation,
) -> Result<HlaePlayerPovCapturePlan, DomainError> {
    let spectator_slot = item.segment.spectator_slot.ok_or_else(|| {
        DomainError::DependencyUnavailable(
            "this Demo must be reanalyzed before its verified CS2 spectator slot can be used"
                .to_owned(),
        )
    })?;
    if !(1..=64).contains(&spectator_slot) {
        return Err(DomainError::InvalidInput(
            "the parser-backed CS2 spectator slot is outside 1..=64".to_owned(),
        ));
    }
    let verified_total_ticks = item.segment.verified_total_ticks.ok_or_else(|| {
        DomainError::DependencyUnavailable(
            "this Demo must be reanalyzed before its authoritative total tick count can be used"
                .to_owned(),
        )
    })?;
    if item.segment.start_tick < 3
        || item.segment.end_tick <= item.segment.start_tick
        || item.segment.end_tick > u64::from(verified_total_ticks)
    {
        return Err(DomainError::InvalidInput(
            "the recording segment is outside the parser-verified Demo tick range".to_owned(),
        ));
    }
    if item.segment.player_id.len() != 17
        || !item
            .segment
            .player_id
            .bytes()
            .all(|byte| byte.is_ascii_digit())
    {
        return Err(DomainError::InvalidInput(
            "player POV capture requires a canonical 17-digit SteamID64".to_owned(),
        ));
    }
    let pre_roll_ticks = item.segment.start_tick.saturating_sub(1).min(128);
    Ok(HlaePlayerPovCapturePlan {
        demo_path: item.segment.demo_path.clone(),
        output_directory: managed_job_root.join("capture"),
        player_id: item.segment.player_id.clone(),
        spectator_slot,
        start_tick: item.segment.start_tick,
        end_tick: item.segment.end_tick,
        pre_roll_ticks,
        tick_rate: item.segment.tick_rate,
        capture,
        presentation,
    })
}

/// Resolves the presentation one take records with.
///
/// A request that carries no presentation of its own follows the global
/// `AppConfig.recording` defaults, which is what `fallback` holds. A request
/// that carries one overrides every one of the six controls at once: the shot
/// inspector always sends a complete presentation, so a partial merge would
/// only invent a state the interface cannot express.
///
/// The mutual exclusion the fallback has to police - "mute everyone" together
/// with "isolate the target" - cannot be spelled by an override at all, because
/// [`RecordingVoicePolicy`] is one closed choice instead of two bools.
pub(crate) fn take_presentation(
    fallback: HlaePlayerPovPresentation,
    request: &RecordingRequest,
) -> HlaePlayerPovPresentation {
    let Some(shot) = request.presentation else {
        return fallback;
    };
    HlaePlayerPovPresentation {
        radar: if shot.show_radar {
            HlaeRadarVisibility::Visible
        } else {
            HlaeRadarVisibility::Hidden
        },
        hud: if shot.show_hud {
            HlaeHudVisibility::Visible
        } else {
            HlaeHudVisibility::DeathNoticesOnly
        },
        camera_fov: shot.camera_fov,
        viewmodel_fov: shot.viewmodel_fov,
        flash_alpha: shot.flash_alpha,
        voice: match shot.voice {
            RecordingVoicePolicy::AllPlayers => HlaeVoicePolicy::AllPlayers,
            RecordingVoicePolicy::Muted => HlaeVoicePolicy::Muted,
            RecordingVoicePolicy::TargetOnly => HlaeVoicePolicy::TargetOnly,
        },
    }
}

/// Resolves the scene half of a presentation for an observer take.
///
/// `camera_fov` and `viewmodel_fov` are dropped on purpose: a camera path
/// carries a field of view on every keyframe and draws no viewmodel, so there
/// is nothing here for those two values to control. `RecordingPresentation`
/// already rejects a non-neutral field of view for every non-POV style at the
/// API boundary, which is why this is a silent drop rather than a second,
/// later error.
fn scene_presentation(
    item: &PreparedRecording,
    presentation: HlaePlayerPovPresentation,
) -> Result<HlaeScenePresentation, DomainError> {
    let voice_target_slot = match presentation.voice {
        HlaeVoicePolicy::TargetOnly => {
            let slot = item.segment.spectator_slot.ok_or_else(|| {
                DomainError::DependencyUnavailable(
                    "this Demo must be reanalyzed before its verified CS2 spectator slot can isolate the recorded player's voice"
                        .to_owned(),
                )
            })?;
            if !(1..=64).contains(&slot) {
                return Err(DomainError::InvalidInput(
                    "the parser-backed CS2 spectator slot is outside 1..=64".to_owned(),
                ));
            }
            Some(slot)
        }
        HlaeVoicePolicy::AllPlayers | HlaeVoicePolicy::Muted => None,
    };
    Ok(presentation.scene(voice_target_slot))
}

pub(super) fn camera_scene(
    item: &PreparedRecording,
    capture: &CaptureSettings,
) -> crate::camera_planning::CameraScene {
    crate::camera_planning::CameraScene {
        id: format!("clip_{:02}", item.item_index + 1),
        map_name: item.demo.map_name.clone().unwrap_or_default(),
        frames: item.replay_frames.clone(),
        player_id: item.segment.player_id.clone(),
        start_tick: item.segment.start_tick,
        end_tick: item.segment.end_tick,
        tick_rate: item.segment.tick_rate,
        style: item.request.camera_style,
        camera_keys: item.request.camera_keys.clone(),
        aspect_ratio: f64::from(capture.width) / f64::from(capture.height),
    }
}

#[cfg(test)]
pub(super) fn build_test_camera_plan(
    item: &PreparedRecording,
    root: &Path,
    capture: CaptureSettings,
    presentation: HlaePlayerPovPresentation,
) -> Result<HlaePlan, DomainError> {
    let preview = crate::camera_planning::plan_camera_scene(
        &camera_scene(item, &capture),
        Err("test has no map geometry".to_owned()),
    )?;
    build_camera_plan(item, root, capture, presentation, preview.shot)
}

pub(super) fn build_camera_plan(
    item: &PreparedRecording,
    managed_job_root: &Path,
    capture: CaptureSettings,
    presentation: HlaePlayerPovPresentation,
    shot: vibe_cs_hlae::CameraShot,
) -> Result<HlaePlan, DomainError> {
    let plan = HlaePlan {
        mode: HlaePlanMode::Capture,
        tick_rate: item.segment.tick_rate,
        demo_path: item.segment.demo_path.clone(),
        output_directory: managed_job_root.join("capture"),
        // Allow the two-tick client interpolation reset and camera exposure
        // adaptation to complete before the first image is recorded.
        pre_roll_ticks: item.segment.start_tick.saturating_sub(1).min(256),
        capture,
        presentation: scene_presentation(item, presentation)?,
        shots: vec![shot],
    };
    validate_hlae_plan(&plan).map_err(|error| DomainError::InvalidInput(error.to_string()))?;
    Ok(plan)
}

pub(super) fn capture_program_demo_path(program: &RuntimeHlaeCaptureProgram) -> &Path {
    match program {
        RuntimeHlaeCaptureProgram::Camera(plan) => &plan.demo_path,
        RuntimeHlaeCaptureProgram::PlayerPov(plan) => &plan.demo_path,
    }
}

pub(super) fn parse_resolution(value: &str) -> Result<(u32, u32), DomainError> {
    let (width, height) = value.trim().split_once('x').ok_or_else(|| {
        DomainError::InvalidInput("recording resolution must use WIDTHxHEIGHT".to_owned())
    })?;
    let width = width.parse::<u32>().map_err(|_| {
        DomainError::InvalidInput("recording resolution width is invalid".to_owned())
    })?;
    let height = height.parse::<u32>().map_err(|_| {
        DomainError::InvalidInput("recording resolution height is invalid".to_owned())
    })?;
    if !(320..=4_096).contains(&width)
        || !(240..=2_304).contains(&height)
        || !width.is_multiple_of(2)
        || !height.is_multiple_of(2)
    {
        return Err(DomainError::InvalidInput(
            "recording resolution is outside the native MP4 contract".to_owned(),
        ));
    }
    Ok((width, height))
}

pub(super) fn native_target_bitrate(config: &AppConfig) -> Result<u32, DomainError> {
    let (width, height) = parse_resolution(&config.recording.resolution)?;
    // These are editing sources. Budget half a bit per pixel per frame
    // before the final transcode so motion does not erase texture detail.
    let bitrate = u64::from(width)
        .checked_mul(u64::from(height))
        .and_then(|value| value.checked_mul(u64::from(config.recording.fps)))
        .map(|value| value / 2)
        .ok_or_else(|| DomainError::InvalidInput("recording bitrate overflowed".to_owned()))?
        .clamp(MINIMUM_NATIVE_BITRATE_BPS, MAXIMUM_NATIVE_BITRATE_BPS);
    u32::try_from(bitrate)
        .map_err(|_| DomainError::InvalidInput("recording bitrate is unsupported".to_owned()))
}
