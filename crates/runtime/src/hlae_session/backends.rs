use std::{fmt, path::Path, time::Duration};

use async_trait::async_trait;
use vibe_cs_hlae::HlaeCustomLoaderInvocation;
#[cfg(windows)]
use vibe_cs_platform_windows::{DesktopBackend, SystemDesktopBackend};
use vibe_cs_platform_windows::{
    HlaeDiskSpaceEvidence, HlaeDiskSpacePreflightError, PlatformError, ProcessCancellation,
};

use crate::{
    HlaeTakeMp4EncodeError, HlaeTakeMp4EncodeEvidence, HlaeTakeMp4EncodeRequest,
    RuntimeHlaeSequenceEncoder, RuntimeManagedHlaeProcess,
};

use super::types::HlaeBridgeLaunchContext;

#[cfg(windows)]
const STEAM_CLIENT_STARTUP_TIMEOUT: Duration = Duration::from_secs(30);
#[cfg(windows)]
const STEAM_CLIENT_POLL_INTERVAL: Duration = Duration::from_millis(100);

#[async_trait]
pub(super) trait HlaeSessionProcessLauncher: fmt::Debug + Send + Sync {
    async fn launch(
        &self,
        invocation: &HlaeCustomLoaderInvocation,
        expected_cs2_executable: &Path,
        game_discovery_timeout: Duration,
        cancellation: &ProcessCancellation,
        context: &HlaeBridgeLaunchContext,
    ) -> Result<Box<dyn HlaeSessionProcess>, PlatformError>;
}

#[async_trait]
pub(super) trait HlaeSessionProcess: fmt::Debug + Send + Sync {
    fn loader_process_id(&self) -> u32;
    fn game_process_id(&self) -> u32;
    async fn wait_loader(
        &self,
        cancellation: &ProcessCancellation,
    ) -> Result<vibe_cs_platform_windows::ProcessTreeExit, PlatformError>;
    fn close(self: Box<Self>) -> Result<(), PlatformError>;
}

#[async_trait]
pub(super) trait HlaeSteamClientReadiness: fmt::Debug + Send + Sync {
    async fn ensure_ready(
        &self,
        steam_executable: &Path,
        cancellation: &ProcessCancellation,
    ) -> Result<(), PlatformError>;
}

pub(super) trait HlaeSessionEncoder: fmt::Debug + Send + Sync {
    fn encode(
        &self,
        request: &HlaeTakeMp4EncodeRequest,
        cancellation: &ProcessCancellation,
    ) -> Result<HlaeTakeMp4EncodeEvidence, HlaeTakeMp4EncodeError>;
}

pub(super) trait HlaeSessionDiskPreflight: fmt::Debug + Send + Sync {
    fn preflight(
        &self,
        staging_directory: &Path,
        staging_bytes: u64,
    ) -> Result<HlaeDiskSpaceEvidence, HlaeDiskSpacePreflightError>;
}

#[derive(Debug, Default)]
pub(super) struct SystemHlaeSessionProcessLauncher;

#[derive(Debug, Default)]
pub(super) struct SystemHlaeSteamClientReadiness;

#[async_trait]
impl HlaeSteamClientReadiness for SystemHlaeSteamClientReadiness {
    async fn ensure_ready(
        &self,
        steam_executable: &Path,
        cancellation: &ProcessCancellation,
    ) -> Result<(), PlatformError> {
        ensure_system_steam_client_ready(steam_executable, cancellation).await
    }
}

#[cfg(test)]
#[derive(Debug, Default)]
pub(super) struct TestHlaeSteamClientReadiness;

#[cfg(test)]
#[async_trait]
impl HlaeSteamClientReadiness for TestHlaeSteamClientReadiness {
    async fn ensure_ready(
        &self,
        _steam_executable: &Path,
        _cancellation: &ProcessCancellation,
    ) -> Result<(), PlatformError> {
        Ok(())
    }
}

#[async_trait]
impl HlaeSessionProcessLauncher for SystemHlaeSessionProcessLauncher {
    async fn launch(
        &self,
        invocation: &HlaeCustomLoaderInvocation,
        expected_cs2_executable: &Path,
        game_discovery_timeout: Duration,
        cancellation: &ProcessCancellation,
        _context: &HlaeBridgeLaunchContext,
    ) -> Result<Box<dyn HlaeSessionProcess>, PlatformError> {
        RuntimeManagedHlaeProcess::launch(
            invocation,
            expected_cs2_executable,
            game_discovery_timeout,
            cancellation,
        )
        .await
        .map(|process| Box::new(process) as Box<dyn HlaeSessionProcess>)
    }
}

#[async_trait]
impl HlaeSessionProcess for RuntimeManagedHlaeProcess {
    fn loader_process_id(&self) -> u32 {
        self.loader_process_id()
    }

    fn game_process_id(&self) -> u32 {
        self.game_process_id()
    }

    async fn wait_loader(
        &self,
        cancellation: &ProcessCancellation,
    ) -> Result<vibe_cs_platform_windows::ProcessTreeExit, PlatformError> {
        self.wait_loader(cancellation).await
    }

    fn close(self: Box<Self>) -> Result<(), PlatformError> {
        (*self).close()
    }
}

#[derive(Debug, Default)]
pub(super) struct SystemHlaeSessionEncoder;

impl HlaeSessionEncoder for SystemHlaeSessionEncoder {
    fn encode(
        &self,
        request: &HlaeTakeMp4EncodeRequest,
        cancellation: &ProcessCancellation,
    ) -> Result<HlaeTakeMp4EncodeEvidence, HlaeTakeMp4EncodeError> {
        RuntimeHlaeSequenceEncoder::encode(request, cancellation)
    }
}

#[derive(Debug, Default)]
pub(super) struct SystemHlaeSessionDiskPreflight;

impl HlaeSessionDiskPreflight for SystemHlaeSessionDiskPreflight {
    fn preflight(
        &self,
        staging_directory: &Path,
        staging_bytes: u64,
    ) -> Result<HlaeDiskSpaceEvidence, HlaeDiskSpacePreflightError> {
        vibe_cs_platform_windows::preflight_hlae_staging_disk_space(
            staging_directory,
            staging_bytes,
        )
    }
}

async fn ensure_system_steam_client_ready(
    steam_executable: &Path,
    cancellation: &ProcessCancellation,
) -> Result<(), PlatformError> {
    if !steam_executable.is_absolute()
        || !steam_executable.is_file()
        || !steam_executable
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.eq_ignore_ascii_case("steam.exe"))
    {
        return Err(PlatformError::InvalidInput(
            "managed HLAE launch expects an existing absolute steam.exe".to_owned(),
        ));
    }
    if cancellation.is_cancelled() {
        return Err(PlatformError::Cancelled { process_id: None });
    }

    #[cfg(not(windows))]
    {
        let _ = steam_executable;
        return Err(PlatformError::Unsupported);
    }

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;

        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let backend = SystemDesktopBackend;
        // TerminateJobObject returns before Windows removes the previous take's
        // process. Never launch alongside an existing game or terminate one here.
        let exit_deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while !backend.discover_processes("cs2.exe")?.is_empty() {
            if cancellation.is_cancelled() {
                return Err(PlatformError::Cancelled { process_id: None });
            }
            if tokio::time::Instant::now() >= exit_deadline {
                return Err(PlatformError::InvalidInput(
                    "Counter-Strike 2 is already running; close it before rendering so global game settings stay isolated"
                        .to_owned(),
                ));
            }
            tokio::time::sleep(STEAM_CLIENT_POLL_INTERVAL).await;
        }
        let steam_running = !backend.discover_processes("steam.exe")?.is_empty();
        let helper_running = !backend.discover_processes("steamwebhelper.exe")?.is_empty();
        if steam_running && helper_running {
            return Ok(());
        }
        if !steam_running {
            let mut command = std::process::Command::new(steam_executable);
            command.arg("-silent").creation_flags(CREATE_NO_WINDOW);
            command.spawn().map_err(|source| PlatformError::Io {
                operation: "starting Steam client at",
                path: steam_executable.to_path_buf(),
                source,
            })?;
        }

        let deadline = tokio::time::Instant::now() + STEAM_CLIENT_STARTUP_TIMEOUT;
        loop {
            if cancellation.is_cancelled() {
                return Err(PlatformError::Cancelled { process_id: None });
            }
            let steam_running = !backend.discover_processes("steam.exe")?.is_empty();
            let helper_running = !backend.discover_processes("steamwebhelper.exe")?.is_empty();
            if steam_running && helper_running {
                return Ok(());
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(PlatformError::ProcessNotFound(
                    "Steam client did not become ready within 30 seconds".to_owned(),
                ));
            }
            tokio::time::sleep(STEAM_CLIENT_POLL_INTERVAL).await;
        }
    }
}
