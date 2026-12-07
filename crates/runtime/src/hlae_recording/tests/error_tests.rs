use std::{path::PathBuf, sync::Arc};

use async_trait::async_trait;
use vibe_cs_domain::{AppConfig, DomainError};

use crate::{
    HlaeTakeMp4EncodeError, HlaeTakeStabilityError, RecordingCancellation, RecordingProgressSink,
    RuntimeHlaeBridgeError, RuntimeHlaeSessionError, RuntimeHlaeSessionRequest,
};

use super::super::backend::HlaeRecordingBackend;
use super::super::runner::{HlaeRecordingSessionResult, HlaeSessionRunner};
use super::support::{FakeLaunchEnvironment, fixture, ignored_progress, record_with_session_error};

#[derive(Debug)]
struct InvalidPlanSessionRunner;

#[async_trait]
impl HlaeSessionRunner for InvalidPlanSessionRunner {
    async fn run(
        &self,
        _request: RuntimeHlaeSessionRequest,
        _progress: RecordingProgressSink,
    ) -> Result<HlaeRecordingSessionResult, RuntimeHlaeSessionError> {
        Err(RuntimeHlaeSessionError::Hlae(
            vibe_cs_hlae::HlaeError::InvalidPlan("capture contract rejected".to_owned()),
        ))
    }
}

#[tokio::test]
async fn invalid_hlae_capture_contract_is_reported_as_user_input() {
    let (directory, item) = fixture();
    let backend = HlaeRecordingBackend::with_dependencies(
        directory.path().to_path_buf(),
        Arc::new(InvalidPlanSessionRunner),
        Arc::new(FakeLaunchEnvironment {
            root: directory.path().to_path_buf(),
        }),
    );

    let error = backend
        .record_for_test(
            &AppConfig::default(),
            &item,
            &RecordingCancellation::default(),
            &ignored_progress(),
        )
        .await
        .expect_err("invalid capture contract must not become an internal error");

    assert!(matches!(error, DomainError::InvalidInput(_)));
}

#[tokio::test]
async fn invalid_hlae_protocol_contract_is_reported_as_user_input() {
    let error = record_with_session_error(RuntimeHlaeSessionError::Protocol(
        vibe_cs_hlae::HlaeSessionProtocolError::InvalidTickContract,
    ))
    .await;

    assert!(matches!(error, DomainError::InvalidInput(_)));
    assert!(
        error
            .to_string()
            .contains("capture tick contract is invalid")
    );
}

#[tokio::test]
async fn hlae_protocol_failure_has_a_stable_diagnostic() {
    let error = record_with_session_error(RuntimeHlaeSessionError::Protocol(
        vibe_cs_hlae::HlaeSessionProtocolError::SequenceMismatch {
            expected: 1,
            actual: 2,
        },
    ))
    .await;

    assert!(matches!(error, DomainError::Internal(_)));
    assert!(error.to_string().contains("[HLAE_PROTOCOL_FAILURE]"));
    assert!(error.to_string().contains("expected bridge sequence"));
}

#[tokio::test]
async fn hlae_protocol_timeout_has_a_stable_diagnostic() {
    let error = record_with_session_error(RuntimeHlaeSessionError::ProtocolTimedOut).await;

    assert!(matches!(error, DomainError::Internal(_)));
    assert!(error.to_string().contains("[HLAE_PROTOCOL_TIMEOUT]"));
    assert!(error.to_string().contains("absolute deadline"));
}

#[tokio::test]
async fn failed_hlae_loader_process_has_a_stable_actionable_diagnostic() {
    let error = record_with_session_error(RuntimeHlaeSessionError::LoaderExited {
        exit_code: -1_073_741_515,
    })
    .await;

    assert!(matches!(error, DomainError::DependencyUnavailable(_)));
    assert!(error.to_string().contains("[HLAE_LOADER_EXITED]"));
    assert!(error.to_string().contains("-1073741515"));
    assert!(error.to_string().contains("managed movie engine"));
}

#[tokio::test]
async fn insufficient_hlae_staging_space_is_reported_as_an_unavailable_dependency() {
    let error = record_with_session_error(RuntimeHlaeSessionError::DiskSpace(
        vibe_cs_platform_windows::HlaeDiskSpacePreflightError::Insufficient {
            available_bytes: 512,
            required_bytes: 1_024,
        },
    ))
    .await;

    assert!(matches!(error, DomainError::DependencyUnavailable(_)));
    assert!(error.to_string().contains("512 bytes available"));
    assert!(error.to_string().contains("1024 bytes required"));
}

#[tokio::test]
async fn unavailable_hlae_staging_directory_is_reported_as_an_unavailable_dependency() {
    let error = record_with_session_error(RuntimeHlaeSessionError::DiskSpace(
        vibe_cs_platform_windows::HlaeDiskSpacePreflightError::DirectoryUnavailable {
            path: PathBuf::from(r"C:\missing-hlae-staging"),
            source: std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "staging volume is unavailable",
            ),
        },
    ))
    .await;

    assert!(matches!(error, DomainError::DependencyUnavailable(_)));
    assert!(error.to_string().contains("missing-hlae-staging"));
    assert!(error.to_string().contains("staging volume is unavailable"));
}

#[tokio::test]
async fn invalid_hlae_staging_contract_is_reported_as_user_input() {
    let error = record_with_session_error(RuntimeHlaeSessionError::DiskSpace(
        vibe_cs_platform_windows::HlaeDiskSpacePreflightError::InvalidRequest(
            "staging byte count must be positive".to_owned(),
        ),
    ))
    .await;

    assert!(matches!(error, DomainError::InvalidInput(_)));
    assert!(
        error
            .to_string()
            .contains("staging byte count must be positive")
    );
}

#[tokio::test]
async fn invalid_native_encoder_contract_is_reported_as_user_input() {
    let error = record_with_session_error(RuntimeHlaeSessionError::Encode(
        HlaeTakeMp4EncodeError::Platform(vibe_cs_platform_windows::PlatformError::InvalidInput(
            "validated take has no audio stream".to_owned(),
        )),
    ))
    .await;

    assert!(matches!(error, DomainError::InvalidInput(_)));
    assert!(
        error
            .to_string()
            .contains("validated take has no audio stream")
    );
}

#[tokio::test]
async fn invalid_take_stability_contract_is_reported_as_user_input() {
    let error = record_with_session_error(RuntimeHlaeSessionError::Stability(
        HlaeTakeStabilityError::InvalidPolicy("unchanged poll count must be positive".to_owned()),
    ))
    .await;

    assert!(matches!(error, DomainError::InvalidInput(_)));
    assert!(
        error
            .to_string()
            .contains("unchanged poll count must be positive")
    );
}

#[tokio::test]
async fn hlae_take_stability_timeout_has_a_stable_diagnostic() {
    let error = record_with_session_error(RuntimeHlaeSessionError::Stability(
        HlaeTakeStabilityError::TimedOut {
            timeout: std::time::Duration::from_secs(30),
        },
    ))
    .await;

    assert!(matches!(error, DomainError::Internal(_)));
    assert!(error.to_string().contains("[HLAE_TAKE_TIMEOUT]"));
    assert!(error.to_string().contains("30s"));
}

#[tokio::test]
async fn cancelled_hlae_take_stability_is_reported_as_cancellation() {
    let error = record_with_session_error(RuntimeHlaeSessionError::Stability(
        HlaeTakeStabilityError::Cancelled,
    ))
    .await;

    assert!(matches!(error, DomainError::Conflict(_)));
    assert!(error.to_string().contains("recording was cancelled"));
}

#[tokio::test]
async fn invalid_windows_launch_contract_is_reported_as_user_input() {
    let error = record_with_session_error(RuntimeHlaeSessionError::Platform(
        vibe_cs_platform_windows::PlatformError::InvalidInput(
            "game process identifier must be non-zero".to_owned(),
        ),
    ))
    .await;

    assert!(matches!(error, DomainError::InvalidInput(_)));
    assert!(
        error
            .to_string()
            .contains("game process identifier must be non-zero")
    );
}

#[tokio::test]
async fn missing_managed_game_process_is_reported_as_an_unavailable_dependency() {
    let error = record_with_session_error(RuntimeHlaeSessionError::Platform(
        vibe_cs_platform_windows::PlatformError::ProcessNotFound("managed CS2 process".to_owned()),
    ))
    .await;

    assert!(matches!(error, DomainError::DependencyUnavailable(_)));
    assert!(error.to_string().contains("managed CS2 process"));
}

#[tokio::test]
async fn unavailable_windows_media_foundation_is_reported_as_an_unavailable_dependency() {
    let error = record_with_session_error(RuntimeHlaeSessionError::Encode(
        HlaeTakeMp4EncodeError::Platform(vibe_cs_platform_windows::PlatformError::Unsupported),
    ))
    .await;

    assert!(matches!(error, DomainError::DependencyUnavailable(_)));
    assert!(
        error
            .to_string()
            .contains("Windows platform capability is unsupported")
    );
}

#[tokio::test]
async fn hlae_bridge_timeout_has_a_stable_diagnostic() {
    let error = record_with_session_error(RuntimeHlaeSessionError::Bridge(
        RuntimeHlaeBridgeError::Timeout {
            operation: "accept",
        },
    ))
    .await;

    assert!(matches!(error, DomainError::Internal(_)));
    assert!(error.to_string().contains("[HLAE_BRIDGE_TIMEOUT]"));
    assert!(error.to_string().contains("accept"));
}

#[tokio::test]
async fn hlae_bridge_failure_has_a_stable_diagnostic() {
    let error = record_with_session_error(RuntimeHlaeSessionError::Bridge(
        RuntimeHlaeBridgeError::Closed,
    ))
    .await;

    assert!(matches!(error, DomainError::Internal(_)));
    assert!(error.to_string().contains("[HLAE_BRIDGE_FAILURE]"));
    assert!(error.to_string().contains("connection closed"));
}

#[tokio::test]
async fn hlae_cleanup_failure_keeps_cleanup_severity_and_both_causes() {
    let error = record_with_session_error(RuntimeHlaeSessionError::Cleanup {
        primary: "bridge disconnected".to_owned(),
        cleanup: "managed process tree remained alive".to_owned(),
    })
    .await;

    assert!(matches!(error, DomainError::CleanupFailed(_)));
    assert!(error.to_string().contains("[HLAE_CLEANUP_FAILURE]"));
    assert!(error.to_string().contains("bridge disconnected"));
    assert!(
        error
            .to_string()
            .contains("managed process tree remained alive")
    );
}

#[tokio::test]
async fn invalid_hlae_bridge_contract_is_reported_as_user_input() {
    let error = record_with_session_error(RuntimeHlaeSessionError::Bridge(
        RuntimeHlaeBridgeError::Platform(vibe_cs_platform_windows::PlatformError::InvalidInput(
            "bridge endpoint is outside the contract".to_owned(),
        )),
    ))
    .await;

    assert!(matches!(error, DomainError::InvalidInput(_)));
    assert!(
        error
            .to_string()
            .contains("bridge endpoint is outside the contract")
    );
}
