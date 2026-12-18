use std::{fs, path::Path, time::Duration};

use vibe_cs_hlae::{
    CaptureObserverContract, CaptureSettings, HlaeError, HlaePlanMode, HlaeSessionProtocolError,
    compile_hlae_plan, compile_hlae_player_pov_capture, estimate_hlae_capture_span_resources,
};
use vibe_cs_platform_windows::PlatformError;

use super::{
    types::{
        CaptureProgramView, RuntimeHlaeCaptureProgram, RuntimeHlaeSessionError,
        RuntimeHlaeSessionRequest,
    },
    user_config::metadata_is_reparse_point,
};

const MINIMUM_TARGET_BITRATE_BPS: u32 = 100_000;
const MAXIMUM_TARGET_BITRATE_BPS: u32 = 100_000_000;
const MAXIMUM_PROTOCOL_TIMEOUT: Duration = Duration::from_hours(1);
const MAXIMUM_BRIDGE_TIMEOUT: Duration = Duration::from_secs(60);
const MAXIMUM_CANCELLATION_GRACE: Duration = Duration::from_secs(60);

pub(super) fn validate_request_mode(request: &RuntimeHlaeSessionRequest) -> Result<(), HlaeError> {
    if matches!(
        &request.capture_program,
        RuntimeHlaeCaptureProgram::Camera(plan) if plan.mode != HlaePlanMode::Capture
    ) {
        return Err(HlaeError::InvalidPlan(
            "managed HLAE sessions require capture mode".to_owned(),
        ));
    }
    Ok(())
}

pub(super) fn validate_request_basics(
    request: &RuntimeHlaeSessionRequest,
) -> Result<(), HlaeError> {
    if u32::try_from(request.take_index)
        .map_or(true, |index| index >= vibe_cs_hlae::HLAE_SESSION_MAX_TAKES)
    {
        return Err(HlaeError::InvalidPlan(
            "managed HLAE take index exceeds the session limit".to_owned(),
        ));
    }
    if !request.managed_job_root.is_absolute()
        || request.managed_job_root.file_name().is_none()
        || request.managed_job_root.exists()
        || request
            .managed_job_root
            .parent()
            .is_none_or(|parent| !parent.is_dir())
    {
        return Err(HlaeError::InvalidPlan(
            "managed job root must be an absent absolute direct child of an existing directory"
                .to_owned(),
        ));
    }
    let user_config_directory = request
        .launch_inputs
        .user_config_directory
        .as_deref()
        .ok_or_else(|| {
            HlaeError::InvalidPlan(
                "managed HLAE launch requires an active Steam user configuration".to_owned(),
            )
        })?;
    let user_config_metadata =
        fs::symlink_metadata(user_config_directory).map_err(|error| HlaeError::ArtifactIo {
            operation: "inspect active Steam user configuration",
            message: error.to_string(),
        })?;
    if !user_config_directory.is_absolute()
        || user_config_metadata.file_type().is_symlink()
        || metadata_is_reparse_point(&user_config_metadata)
        || !user_config_metadata.is_dir()
        || user_config_directory.starts_with(&request.managed_job_root)
        || request.managed_job_root.starts_with(user_config_directory)
    {
        return Err(HlaeError::InvalidPlan(
            "active Steam user configuration must be an existing absolute plain directory outside the managed job"
                .to_owned(),
        ));
    }
    if !request.output_mp4.is_absolute()
        || request.output_mp4.exists()
        || request
            .output_mp4
            .extension()
            .and_then(|extension| extension.to_str())
            .is_none_or(|extension| !extension.eq_ignore_ascii_case("mp4"))
        || request
            .output_mp4
            .parent()
            .is_none_or(|parent| !parent.is_dir())
    {
        return Err(HlaeError::InvalidPlan(
            "MP4 output must be a new absolute .mp4 below an existing directory".to_owned(),
        ));
    }
    if request.output_mp4.starts_with(&request.managed_job_root) {
        return Err(HlaeError::InvalidPlan(
            "MP4 output must remain outside the disposable managed job tree".to_owned(),
        ));
    }
    if !(MINIMUM_TARGET_BITRATE_BPS..=MAXIMUM_TARGET_BITRATE_BPS)
        .contains(&request.target_bitrate_bps)
    {
        return Err(HlaeError::InvalidPlan(
            "native MP4 target bitrate is outside the bounded range".to_owned(),
        ));
    }
    let timeouts = request.timeouts;
    if timeouts.game_discovery.is_zero()
        || timeouts.game_discovery > Duration::from_secs(300)
        || timeouts.bridge_accept.is_zero()
        || timeouts.bridge_accept > MAXIMUM_BRIDGE_TIMEOUT
        || timeouts.bridge_receive.is_zero()
        || timeouts.bridge_receive > MAXIMUM_BRIDGE_TIMEOUT
        || timeouts.protocol.is_zero()
        || timeouts.protocol > MAXIMUM_PROTOCOL_TIMEOUT
        || timeouts.cancellation_grace.is_zero()
        || timeouts.cancellation_grace > MAXIMUM_CANCELLATION_GRACE
    {
        return Err(HlaeError::InvalidPlan(
            "managed HLAE session timeouts are outside their bounded ranges".to_owned(),
        ));
    }
    Ok(())
}

pub(super) fn capture_program_view(
    request: &RuntimeHlaeSessionRequest,
) -> Result<CaptureProgramView, RuntimeHlaeSessionError> {
    let allowed_last_tick = match &request.capture_program {
        RuntimeHlaeCaptureProgram::Camera(plan) => {
            vibe_cs_hlae::validate_hlae_plan(plan)?;
            let first_tick = u32::try_from(
                plan.shots
                    .first()
                    .ok_or_else(|| HlaeError::InvalidPlan("camera plan has no shots".to_owned()))?
                    .start_tick,
            )
            .map_err(|_| HlaeError::InvalidPlan("camera start tick is unsupported".to_owned()))?;
            let last_tick = u32::try_from(
                plan.shots
                    .last()
                    .ok_or_else(|| HlaeError::InvalidPlan("camera plan has no shots".to_owned()))?
                    .end_tick,
            )
            .map_err(|_| HlaeError::InvalidPlan("camera end tick is unsupported".to_owned()))?;
            let seek_tick =
                first_tick.saturating_sub(u32::try_from(plan.pre_roll_ticks).map_err(|_| {
                    HlaeError::InvalidPlan("camera pre-roll is unsupported".to_owned())
                })?);
            let allowed_last_tick = last_tick
                .checked_add(request.max_end_overshoot_ticks)
                .ok_or(HlaeSessionProtocolError::InvalidTickContract)?;
            let first_tick = u32::try_from(vibe_cs_hlae::camera_record_trigger_tick(
                u64::from(first_tick),
                plan.pre_roll_ticks,
            ))
            .expect("camera trigger is bounded by the validated start tick");
            let estimate = estimate_hlae_capture_span_resources(
                first_tick,
                allowed_last_tick,
                plan.tick_rate,
                &plan.capture,
            )?;
            let compiled = compile_hlae_plan(plan, &request.managed_job_root)?;
            return Ok(CaptureProgramView {
                kind: "camera",
                demo_path: plan.demo_path.clone(),
                output_directory: plan.output_directory.clone(),
                seek_tick,
                first_tick,
                last_tick,
                tick_rate: plan.tick_rate,
                capture: plan.capture.clone(),
                command_system: compiled.command_system,
                auxiliary_artifacts: compiled.camera_paths,
                observer: None,
                persistent_pov_commands: None,
                maximum_staging_bytes: estimate.total_bytes,
            });
        }
        RuntimeHlaeCaptureProgram::PlayerPov(plan) => u32::try_from(plan.end_tick)
            .map_err(|_| HlaeError::InvalidPlan("player POV end tick is unsupported".to_owned()))?
            .checked_add(request.max_end_overshoot_ticks)
            .ok_or(HlaeSessionProtocolError::InvalidTickContract)?,
    };

    let RuntimeHlaeCaptureProgram::PlayerPov(plan) = &request.capture_program else {
        unreachable!("camera program returned above")
    };
    let program = compile_hlae_player_pov_capture(plan, &request.managed_job_root)?;
    let observer = CaptureObserverContract::try_new(program.player_id(), program.spectator_slot())?;
    let estimate = estimate_hlae_capture_span_resources(
        program.record_trigger_tick(),
        allowed_last_tick,
        program.tick_rate(),
        program.capture(),
    )?;
    Ok(CaptureProgramView {
        kind: "playerPov",
        demo_path: program.demo_path().to_path_buf(),
        output_directory: program.output_directory().to_path_buf(),
        seek_tick: program.seek_tick(),
        first_tick: program.record_trigger_tick(),
        last_tick: program.last_tick(),
        tick_rate: program.tick_rate(),
        capture: program.capture().clone(),
        command_system: program.command_system().clone(),
        auxiliary_artifacts: program.camera_paths().to_vec(),
        observer: Some(observer),
        persistent_pov_commands: Some(program.persistent_commands().clone()),
        maximum_staging_bytes: estimate.total_bytes,
    })
}

fn declared_capture_fields(
    request: &RuntimeHlaeSessionRequest,
) -> (&Path, &Path, &CaptureSettings) {
    match &request.capture_program {
        RuntimeHlaeCaptureProgram::Camera(plan) => {
            (&plan.demo_path, &plan.output_directory, &plan.capture)
        }
        RuntimeHlaeCaptureProgram::PlayerPov(plan) => {
            (&plan.demo_path, &plan.output_directory, &plan.capture)
        }
    }
}

pub(super) fn validate_declared_capture_contract(
    request: &RuntimeHlaeSessionRequest,
) -> Result<(), RuntimeHlaeSessionError> {
    let (demo_path, output_directory, capture) = declared_capture_fields(request);
    if !demo_path.is_absolute()
        || !demo_path.is_file()
        || demo_path
            .extension()
            .and_then(|extension| extension.to_str())
            .is_none_or(|extension| !extension.eq_ignore_ascii_case("dem"))
    {
        return Err(HlaeError::InvalidPlan(
            "managed capture demo must be an existing absolute .dem file".to_owned(),
        )
        .into());
    }
    if output_directory != request.managed_job_root.join("capture") {
        return Err(HlaeError::InvalidPlan(
            "capture output must be the fixed capture child of the managed job".to_owned(),
        )
        .into());
    }
    if capture.width != request.launch_inputs.resolution.width
        || capture.height != request.launch_inputs.resolution.height
    {
        return Err(HlaeError::InvalidPlan(
            "capture dimensions must match the managed CS2 launch resolution".to_owned(),
        )
        .into());
    }
    if !capture.layers.screen || capture.layers.world || capture.layers.depth {
        return Err(HlaeError::InvalidPlan(
            "the native managed session currently requires a screen-only capture".to_owned(),
        )
        .into());
    }
    Ok(())
}

pub(super) fn claim_managed_job(
    request: &RuntimeHlaeSessionRequest,
) -> Result<(), RuntimeHlaeSessionError> {
    if request.cancellation.is_cancelled() {
        return Err(PlatformError::Cancelled { process_id: None }.into());
    }
    fs::create_dir(&request.managed_job_root).map_err(|source| RuntimeHlaeSessionError::Io {
        operation: "claiming managed job directory at",
        path: request.managed_job_root.clone(),
        source,
    })?;
    let capture_directory = request.managed_job_root.join("capture");
    if let Err(source) = fs::create_dir(&capture_directory) {
        let _ = fs::remove_dir(&request.managed_job_root);
        return Err(RuntimeHlaeSessionError::Io {
            operation: "creating capture directory at",
            path: capture_directory,
            source,
        });
    }
    Ok(())
}

pub(super) fn validate_compiled_capture_contract(
    request: &RuntimeHlaeSessionRequest,
    program: &CaptureProgramView,
) -> Result<(), RuntimeHlaeSessionError> {
    if program.output_directory != request.managed_job_root.join("capture") {
        return Err(HlaeError::InvalidPlan(
            "compiled capture output changed after the managed job was claimed".to_owned(),
        )
        .into());
    }
    Ok(())
}
