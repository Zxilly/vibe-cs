use std::{ffi::OsString, path::PathBuf, process::Stdio};

use uuid::Uuid;
use vibe_cs_domain::DomainError;

#[derive(Debug)]
pub(super) struct ActivePlayback {
    pub(super) token: Uuid,
    pub(super) process_id: u32,
    pub(super) child: tokio::process::Child,
    pub(super) isolated_root: Option<PathBuf>,
}

#[derive(Debug, Default)]
pub(super) enum TrackedPlaybackState {
    #[default]
    Idle,
    Active(Box<ActivePlayback>),
    Stopped {
        token: Uuid,
        process_id: u32,
    },
}

pub(super) fn spawn_managed_hlae_playback(
    executable: &std::path::Path,
    arguments: &[OsString],
) -> Result<tokio::process::Child, DomainError> {
    let mut process = tokio::process::Command::new(executable);
    process
        .args(arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    process.spawn().map_err(|error| {
        DomainError::DependencyUnavailable(format!(
            "failed to launch managed HLAE demo playback: {error}"
        ))
    })
}

pub(super) fn playback_child_error(
    operation: &str,
    process_id: u32,
    error: &std::io::Error,
) -> DomainError {
    DomainError::DependencyUnavailable(format!(
        "unable to {operation} managed demo playback process {process_id}: {error}"
    ))
}
