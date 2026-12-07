use vibe_cs_domain::DomainError;

use crate::{
    HlaeTakeMp4EncodeError, HlaeTakeStabilityError, RuntimeHlaeBridgeError, RuntimeHlaeSessionError,
};

pub(super) fn session_error(error: RuntimeHlaeSessionError) -> DomainError {
    match error {
        RuntimeHlaeSessionError::Hlae(
            vibe_cs_hlae::HlaeError::UnsupportedPlatform
            | vibe_cs_hlae::HlaeError::InvalidInstallation(_),
        )
        | RuntimeHlaeSessionError::DiskSpace(
            vibe_cs_platform_windows::HlaeDiskSpacePreflightError::Insufficient { .. }
            | vibe_cs_platform_windows::HlaeDiskSpacePreflightError::DirectoryUnavailable {
                ..
            },
        )
        | RuntimeHlaeSessionError::Encode(HlaeTakeMp4EncodeError::Platform(
            vibe_cs_platform_windows::PlatformError::Unsupported
            | vibe_cs_platform_windows::PlatformError::ProcessNotFound(_),
        ))
        | RuntimeHlaeSessionError::Platform(
            vibe_cs_platform_windows::PlatformError::Unsupported
            | vibe_cs_platform_windows::PlatformError::ProcessNotFound(_),
        )
        | RuntimeHlaeSessionError::Bridge(RuntimeHlaeBridgeError::Platform(
            vibe_cs_platform_windows::PlatformError::Unsupported
            | vibe_cs_platform_windows::PlatformError::ProcessNotFound(_),
        )) => DomainError::DependencyUnavailable(error.to_string()),
        RuntimeHlaeSessionError::Hlae(
            vibe_cs_hlae::HlaeError::InvalidPlan(_) | vibe_cs_hlae::HlaeError::UnsafePath { .. },
        )
        | RuntimeHlaeSessionError::Protocol(
            vibe_cs_hlae::HlaeSessionProtocolError::InvalidPath(_)
            | vibe_cs_hlae::HlaeSessionProtocolError::InvalidTickContract,
        )
        | RuntimeHlaeSessionError::DiskSpace(
            vibe_cs_platform_windows::HlaeDiskSpacePreflightError::InvalidRequest(_),
        )
        | RuntimeHlaeSessionError::Encode(HlaeTakeMp4EncodeError::Platform(
            vibe_cs_platform_windows::PlatformError::InvalidInput(_),
        ))
        | RuntimeHlaeSessionError::Stability(HlaeTakeStabilityError::InvalidPolicy(_))
        | RuntimeHlaeSessionError::Platform(
            vibe_cs_platform_windows::PlatformError::InvalidInput(_),
        )
        | RuntimeHlaeSessionError::Bridge(RuntimeHlaeBridgeError::Platform(
            vibe_cs_platform_windows::PlatformError::InvalidInput(_),
        )) => DomainError::InvalidInput(error.to_string()),
        RuntimeHlaeSessionError::Hlae(
            vibe_cs_hlae::HlaeError::ArtifactBundleExists(_)
            | vibe_cs_hlae::HlaeError::ArtifactBundleConflict { .. },
        ) => DomainError::Conflict(error.to_string()),
        RuntimeHlaeSessionError::Stability(HlaeTakeStabilityError::Cancelled)
        | RuntimeHlaeSessionError::Encode(HlaeTakeMp4EncodeError::Platform(
            vibe_cs_platform_windows::PlatformError::Cancelled { .. },
        ))
        | RuntimeHlaeSessionError::Platform(vibe_cs_platform_windows::PlatformError::Cancelled {
            ..
        })
        | RuntimeHlaeSessionError::Bridge(RuntimeHlaeBridgeError::Platform(
            vibe_cs_platform_windows::PlatformError::Cancelled { .. },
        )) => DomainError::Conflict("recording was cancelled".to_owned()),
        RuntimeHlaeSessionError::Protocol(error) => DomainError::Internal(format!(
            "[HLAE_PROTOCOL_FAILURE] managed HLAE protocol failed: {error}"
        )),
        RuntimeHlaeSessionError::Stability(HlaeTakeStabilityError::TimedOut { timeout }) => {
            DomainError::Internal(format!(
                "[HLAE_TAKE_TIMEOUT] managed HLAE take did not stabilize within {timeout:?}"
            ))
        }
        RuntimeHlaeSessionError::Bridge(RuntimeHlaeBridgeError::Timeout { operation }) => {
            DomainError::Internal(format!(
                "[HLAE_BRIDGE_TIMEOUT] managed HLAE bridge {operation} timed out"
            ))
        }
        RuntimeHlaeSessionError::Bridge(error) => DomainError::Internal(format!(
            "[HLAE_BRIDGE_FAILURE] managed HLAE bridge failed: {error}"
        )),
        RuntimeHlaeSessionError::ProtocolTimedOut => DomainError::Internal(
            "[HLAE_PROTOCOL_TIMEOUT] managed HLAE protocol did not finalize before its absolute deadline"
                .to_owned(),
        ),
        RuntimeHlaeSessionError::LoaderExited { exit_code } => {
            DomainError::DependencyUnavailable(format!(
                "[HLAE_LOADER_EXITED] the managed movie engine exited before capture completed (exit code {exit_code}); verify or repair the app-managed HLAE runtime"
            ))
        }
        RuntimeHlaeSessionError::Cleanup { primary, cleanup } => DomainError::CleanupFailed(
            format!("[HLAE_CLEANUP_FAILURE] cleanup failed after {primary}: {cleanup}"),
        ),
        RuntimeHlaeSessionError::CancellationTimedOut { phase, timeout } => {
            DomainError::CleanupFailed(format!(
                "[HLAE_CANCELLATION_TIMEOUT] cancellation timed out while {phase} after {timeout:?}"
            ))
        }
        other => DomainError::Internal(format!("managed HLAE capture failed: {other}")),
    }
}
