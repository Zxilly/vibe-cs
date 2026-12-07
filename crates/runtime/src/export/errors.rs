use vibe_cs_domain::{DomainError, JobFailureCode};
use vibe_cs_media::{EditorMediaKind, MediaError};

pub(super) fn editor_media_kind(kind: &str) -> EditorMediaKind {
    let kind = kind.trim().to_ascii_lowercase();
    if kind == "audio" || kind.starts_with("audio/") {
        EditorMediaKind::Audio
    } else if kind == "image" || kind.starts_with("image/") {
        EditorMediaKind::Image
    } else if kind == "font"
        || kind.starts_with("font/")
        || kind.contains("truetype")
        || kind.contains("opentype")
    {
        EditorMediaKind::Font
    } else {
        EditorMediaKind::Video
    }
}

pub(super) fn storage_error(error: &vibe_cs_storage::StorageError) -> DomainError {
    DomainError::Internal(error.to_string())
}

pub(super) fn map_media_error(error: MediaError) -> DomainError {
    match error {
        MediaError::ExecutableNotFound(message) => DomainError::DependencyUnavailable(message),
        MediaError::InvalidInput(message) => DomainError::InvalidInput(message),
        MediaError::Cancelled => DomainError::Conflict("media operation was cancelled".to_owned()),
        MediaError::OutputExists(path) => {
            DomainError::Conflict(format!("output already exists: {}", path.display()))
        }
        error @ (MediaError::OutputLimit { .. }
        | MediaError::ProcessFailed { .. }
        | MediaError::InvalidToolOutput(_)
        | MediaError::NativeFfmpeg(_)
        | MediaError::UnsupportedWave(_)
        | MediaError::EmptyOutput(_)
        | MediaError::Io { .. }
        | MediaError::Json(_)) => DomainError::Internal(error.to_string()),
    }
}

/// Classifies a render failure for 「11 输出与任务记录」.
///
/// The interesting one is `Io`: 「磁盘空间不足」 is the failure the artboard
/// actually draws, and `std::io::ErrorKind::StorageFull` is where that fact
/// exists. Everything else is mapped by what the user would do next, not by
/// which subsystem produced it — `ProcessFailed` and `NativeFfmpeg` are both
/// "`FFmpeg` ran and did not like it", and the message is the only thing that
/// separates them.
pub(super) fn export_failure_code(error: &MediaError) -> JobFailureCode {
    match error {
        MediaError::Cancelled => JobFailureCode::Cancelled,
        MediaError::Io { source, .. } => JobFailureCode::from_io(source.kind()),
        MediaError::ExecutableNotFound(_) => JobFailureCode::DependencyMissing,
        MediaError::InvalidInput(_) | MediaError::UnsupportedWave(_) => {
            JobFailureCode::InvalidInput
        }
        MediaError::EmptyOutput(_) | MediaError::OutputExists(_) => JobFailureCode::Unknown,
        MediaError::ProcessFailed { .. }
        | MediaError::NativeFfmpeg(_)
        | MediaError::InvalidToolOutput(_)
        | MediaError::Json(_)
        | MediaError::OutputLimit { .. } => JobFailureCode::DependencyFailed,
    }
}
