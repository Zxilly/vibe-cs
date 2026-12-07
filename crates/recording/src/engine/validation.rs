use std::{
    fs::{self, OpenOptions},
    io::{Read, Write},
    path::{Component, Path},
    time::Duration,
};

use uuid::Uuid;
use vibe_cs_platform_windows::{ConsoleCommand, ProcessInfo};

use super::capture_commands::{capture_command_pairs, validate_capture_metadata};
use crate::{EngineConfig, RecordingError, RecordingResult, SegmentPlan, io_error};

pub(super) fn validate_engine_config(config: &EngineConfig) -> RecordingResult<()> {
    if !config.cs2_executable.is_absolute() || !config.cs2_executable.is_file() {
        return Err(RecordingError::Preflight(
            "CS2 executable must be an existing absolute file".to_owned(),
        ));
    }
    let name = config
        .cs2_executable
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    if !name.eq_ignore_ascii_case("cs2.exe") {
        return Err(RecordingError::Preflight(
            "Windows CS2 executable must be named cs2.exe".to_owned(),
        ));
    }
    let metadata = fs::symlink_metadata(&config.cs2_executable).map_err(|error| {
        io_error(
            "reading CS2 executable metadata",
            &config.cs2_executable,
            error,
        )
    })?;
    if metadata.file_type().is_symlink() || !metadata.file_type().is_file() {
        return Err(RecordingError::Preflight(
            "CS2 executable must be a regular non-symlink file".to_owned(),
        ));
    }
    if config.launch_timeout.is_zero()
        || config.synchronization_timeout.is_zero()
        || config.maximum_segment_duration.is_zero()
        || config.maximum_demo_bytes < 8
        || config.maximum_clip_bytes == 0
        || config.preferred_process_id == Some(0)
    {
        return Err(RecordingError::InvalidInput(
            "recording engine limits are invalid".to_owned(),
        ));
    }
    Ok(())
}

pub(super) fn validate_output_directory(path: &Path) -> RecordingResult<()> {
    if !path.is_absolute() || !path.is_dir() {
        return Err(RecordingError::Preflight(
            "recording output directory must be an existing absolute directory".to_owned(),
        ));
    }
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| io_error("reading output directory metadata", path, error))?;
    if metadata.file_type().is_symlink() || !metadata.file_type().is_dir() {
        return Err(RecordingError::Preflight(
            "recording output directory must not be a symlink".to_owned(),
        ));
    }
    let probe = path.join(format!(".recording-preflight-{}.tmp", Uuid::new_v4()));
    let result: RecordingResult<()> = (|| {
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&probe)
            .map_err(|error| io_error("creating output directory probe", &probe, error))?;
        file.write_all(b"preflight")
            .and_then(|()| file.flush())
            .and_then(|()| file.sync_all())
            .map_err(|error| io_error("synchronizing output directory probe", &probe, error))?;
        Ok(())
    })();
    let cleanup = fs::remove_file(&probe);
    result?;
    cleanup.map_err(|error| io_error("removing output directory probe", &probe, error))
}

pub(super) fn validate_segment(
    segment: &SegmentPlan,
    config: &EngineConfig,
) -> RecordingResult<()> {
    validate_demo(&segment.demo_path, config.maximum_demo_bytes)?;
    if segment.title.trim().is_empty()
        || segment.title.len() > 256
        || segment.title.chars().any(char::is_control)
        || segment.player_id.trim().is_empty()
        || segment.category.trim().is_empty()
        || segment.category.len() > 64
        || segment.category.chars().any(char::is_control)
        || segment.end_tick <= segment.start_tick
        || !segment.tick_rate.is_finite()
        || !(1.0..=256.0).contains(&segment.tick_rate)
    {
        return Err(RecordingError::InvalidInput(
            "segment title, player, ticks, or tick rate is invalid".to_owned(),
        ));
    }
    if segment.player_name.as_ref().is_some_and(|name| {
        name.trim().is_empty() || name.len() > 128 || name.chars().any(char::is_control)
    }) || segment.tags.len() > 32
        || segment
            .tags
            .iter()
            .any(|tag| tag.trim().is_empty() || tag.len() > 64 || tag.chars().any(char::is_control))
        || serde_json::to_vec(&segment.metadata).map_or(true, |bytes| bytes.len() > 256 * 1024)
    {
        return Err(RecordingError::InvalidInput(
            "segment player name, category, tags, or metadata exceeds its safety limit".to_owned(),
        ));
    }
    if planned_duration(segment)? > config.maximum_segment_duration {
        return Err(RecordingError::InvalidInput(
            "planned segment exceeds the configured duration limit".to_owned(),
        ));
    }
    validate_capture_metadata(segment)?;
    validate_output_file_name(&segment.output_file_name)?;
    Ok(())
}

fn validate_demo(path: &Path, maximum_bytes: u64) -> RecordingResult<()> {
    if !path.is_absolute()
        || path
            .extension()
            .and_then(|extension| extension.to_str())
            .is_none_or(|extension| !extension.eq_ignore_ascii_case("dem"))
    {
        return Err(RecordingError::InvalidInput(
            "demo must be an existing absolute .dem file".to_owned(),
        ));
    }
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| io_error("reading demo metadata", path, error))?;
    if metadata.file_type().is_symlink()
        || !metadata.file_type().is_file()
        || metadata.len() < 7
        || metadata.len() > maximum_bytes
    {
        return Err(RecordingError::InvalidInput(
            "demo must be a bounded regular non-symlink file".to_owned(),
        ));
    }
    let mut magic = [0_u8; 7];
    fs::File::open(path)
        .and_then(|mut file| file.read_exact(&mut magic))
        .map_err(|error| io_error("reading demo magic", path, error))?;
    if &magic != b"PBDEMS2" {
        return Err(RecordingError::InvalidInput(
            "demo does not contain the CS2 PBDEMS2 magic".to_owned(),
        ));
    }
    Ok(())
}

fn validate_output_file_name(name: &str) -> RecordingResult<()> {
    let path = Path::new(name);
    let stem = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or_default();
    let reserved = matches!(
        stem.to_ascii_uppercase().as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    );
    let extension_allowed = path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            matches!(
                extension.to_ascii_lowercase().as_str(),
                "mkv" | "mp4" | "mov" | "webm" | "flv"
            )
        });
    if name.is_empty()
        || name.len() > 240
        || path.file_name().and_then(|value| value.to_str()) != Some(name)
        || path
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
        || name.chars().any(char::is_control)
        || name.contains(['/', '\\', ':'])
        || name.ends_with(['.', ' '])
        || reserved
        || !extension_allowed
    {
        return Err(RecordingError::InvalidInput(
            "output must be one safe file name with a supported video extension".to_owned(),
        ));
    }
    Ok(())
}

pub(super) fn validate_segment_commands(segment: &SegmentPlan) -> RecordingResult<()> {
    for command in [
        ConsoleCommand::PlayDemo(segment.demo_path.clone()),
        ConsoleCommand::Pause,
        ConsoleCommand::GoToTick(segment.start_tick),
        ConsoleCommand::SpectatePlayer(segment.player_id.clone()),
        ConsoleCommand::RadarVisibility(true),
        ConsoleCommand::RadarVisibility(false),
        ConsoleCommand::VoiceVolume(0.0),
        ConsoleCommand::VoiceVolume(1.0),
        ConsoleCommand::Resume,
        ConsoleCommand::Disconnect,
    ] {
        vibe_cs_platform_windows::build_console_input(&command)?;
    }
    for (target, restore) in capture_command_pairs(segment)? {
        vibe_cs_platform_windows::build_console_input(&target)?;
        vibe_cs_platform_windows::build_console_input(&restore)?;
    }
    Ok(())
}

pub(super) fn planned_duration(segment: &SegmentPlan) -> RecordingResult<Duration> {
    let ticks =
        u32::try_from(segment.end_tick.saturating_sub(segment.start_tick)).map_err(|_| {
            RecordingError::InvalidInput("segment tick span exceeds the supported range".to_owned())
        })?;
    let ticks = f64::from(ticks);
    let seconds = ticks / segment.tick_rate;
    if !seconds.is_finite() || seconds <= 0.0 {
        return Err(RecordingError::InvalidInput(
            "planned segment duration is invalid".to_owned(),
        ));
    }
    Duration::try_from_secs_f64(seconds).map_err(|_| {
        RecordingError::InvalidInput("planned segment duration is out of range".to_owned())
    })
}

pub(super) fn select_process(
    processes: &[ProcessInfo],
    preferred: Option<u32>,
) -> RecordingResult<Option<u32>> {
    if processes.iter().any(|process| {
        process.process_id == 0 || !process.executable_name.eq_ignore_ascii_case("cs2.exe")
    }) {
        return Err(RecordingError::Preflight(
            "game controller returned an invalid CS2 process identity".to_owned(),
        ));
    }
    if let Some(preferred) = preferred {
        return processes
            .iter()
            .any(|process| process.process_id == preferred)
            .then_some(Some(preferred))
            .ok_or_else(|| {
                RecordingError::Preflight(format!(
                    "preferred CS2 process {preferred} is not running"
                ))
            });
    }
    match processes {
        [] => Ok(None),
        [process] => Ok(Some(process.process_id)),
        _ => Err(RecordingError::Preflight(
            "multiple CS2 processes are running; select one explicitly".to_owned(),
        )),
    }
}
