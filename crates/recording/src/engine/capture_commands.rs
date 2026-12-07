use vibe_cs_platform_windows::ConsoleCommand;

use crate::{RecordingError, RecordingResult, SegmentPlan};

pub(super) fn validate_capture_metadata(segment: &SegmentPlan) -> RecordingResult<()> {
    let Some(capture) = segment.metadata.get("capture") else {
        return Ok(());
    };
    let capture = capture.as_object().ok_or_else(|| {
        RecordingError::InvalidInput("segment capture metadata must be an object".to_owned())
    })?;
    let _ = capture;
    for (target, restore) in capture_command_pairs(segment)? {
        vibe_cs_platform_windows::build_console_input(&target)?;
        vibe_cs_platform_windows::build_console_input(&restore)?;
    }
    Ok(())
}

pub(super) fn capture_command_pairs(
    segment: &SegmentPlan,
) -> RecordingResult<Vec<(ConsoleCommand, ConsoleCommand)>> {
    let Some(capture) = segment.metadata.get("capture") else {
        return Ok(Vec::new());
    };
    let capture = capture.as_object().ok_or_else(|| {
        RecordingError::InvalidInput("segment capture metadata must be an object".to_owned())
    })?;
    let mut commands = Vec::new();
    let boolean_pair = |target: &str, restore: &str| -> RecordingResult<Option<(bool, bool)>> {
        if !capture.contains_key(target) {
            return Ok(None);
        }
        let target = capture.get(target).and_then(serde_json::Value::as_bool);
        let restore = capture.get(restore).and_then(serde_json::Value::as_bool);
        target.zip(restore).map(Some).ok_or_else(|| {
            RecordingError::InvalidInput(
                "capture changes require explicit boolean target and restore states".to_owned(),
            )
        })
    };
    let number_pair = |target: &str, restore: &str| -> RecordingResult<Option<(f64, f64)>> {
        if !capture.contains_key(target) {
            return Ok(None);
        }
        let target = capture.get(target).and_then(serde_json::Value::as_f64);
        let restore = capture.get(restore).and_then(serde_json::Value::as_f64);
        target.zip(restore).map(Some).ok_or_else(|| {
            RecordingError::InvalidInput(
                "capture changes require explicit numeric target and restore states".to_owned(),
            )
        })
    };
    if let Some((target, restore)) = boolean_pair("show_radar", "radar_restore_visible")? {
        commands.push((
            ConsoleCommand::RadarVisibility(target),
            ConsoleCommand::RadarVisibility(restore),
        ));
    }
    if let Some((target, restore)) = boolean_pair("show_hud", "hud_restore_visible")? {
        commands.push((
            ConsoleCommand::HudVisibility(target),
            ConsoleCommand::HudVisibility(restore),
        ));
    }
    if let Some((target, restore)) =
        boolean_pair("grenade_trajectory", "grenade_trajectory_restore")?
    {
        commands.push((
            ConsoleCommand::GrenadeTrajectory(target),
            ConsoleCommand::GrenadeTrajectory(restore),
        ));
    }
    if let Some((target, restore)) = number_pair("camera_fov", "camera_fov_restore")? {
        commands.push((
            ConsoleCommand::CameraFov(target),
            ConsoleCommand::CameraFov(restore),
        ));
    }
    if let Some((target, restore)) = number_pair("viewmodel_fov", "viewmodel_fov_restore")? {
        commands.push((
            ConsoleCommand::ViewmodelFov(target),
            ConsoleCommand::ViewmodelFov(restore),
        ));
    }
    if capture.contains_key("flash_alpha") {
        let target = capture
            .get("flash_alpha")
            .and_then(serde_json::Value::as_u64)
            .and_then(|value| u8::try_from(value).ok())
            .ok_or_else(|| {
                RecordingError::InvalidInput(
                    "flash alpha must be an integer from 0 to 255".to_owned(),
                )
            })?;
        let restore = capture
            .get("flash_alpha_restore")
            .and_then(serde_json::Value::as_u64)
            .and_then(|value| u8::try_from(value).ok())
            .ok_or_else(|| {
                RecordingError::InvalidInput(
                    "flash restore alpha must be an integer from 0 to 255".to_owned(),
                )
            })?;
        commands.push((
            ConsoleCommand::FlashAlpha(target),
            ConsoleCommand::FlashAlpha(restore),
        ));
    }
    let restore_volume = capture
        .get("voice_restore_volume")
        .and_then(serde_json::Value::as_f64);
    if capture
        .get("mute_voice")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false)
    {
        let restore = restore_volume.ok_or_else(|| {
            RecordingError::InvalidInput(
                "voice muting requires an explicit restore volume".to_owned(),
            )
        })?;
        commands.push((
            ConsoleCommand::VoiceVolume(0.0),
            ConsoleCommand::VoiceVolume(restore),
        ));
    }
    if capture
        .get("isolate_target_voice")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false)
    {
        let restore = restore_volume.ok_or_else(|| {
            RecordingError::InvalidInput(
                "voice isolation requires an explicit restore volume".to_owned(),
            )
        })?;
        let participants = capture
            .get("voice_participants")
            .and_then(serde_json::Value::as_array)
            .ok_or_else(|| {
                RecordingError::InvalidInput(
                    "voice isolation requires evidence-backed participant identities".to_owned(),
                )
            })?;
        if participants.is_empty() || participants.len() > 64 {
            return Err(RecordingError::InvalidInput(
                "voice isolation requires 1..=64 participant identities".to_owned(),
            ));
        }
        for participant in participants {
            let player_id = participant.as_str().ok_or_else(|| {
                RecordingError::InvalidInput(
                    "voice participant identity must be a string".to_owned(),
                )
            })?;
            let target = if player_id == segment.player_id {
                1.0
            } else {
                0.0
            };
            commands.push((
                ConsoleCommand::VoicePlayerVolume {
                    player_id: player_id.to_owned(),
                    volume: target,
                },
                ConsoleCommand::VoicePlayerVolume {
                    player_id: player_id.to_owned(),
                    volume: restore,
                },
            ));
        }
    }
    Ok(commands)
}
