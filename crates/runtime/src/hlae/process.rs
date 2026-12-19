use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use vibe_cs_platform_windows::{PlatformError, ProcessCancellation};

const MINIMUM_HLAE_GAME_DISCOVERY_TIMEOUT: Duration = Duration::from_millis(1);
const MAXIMUM_HLAE_GAME_DISCOVERY_TIMEOUT: Duration = Duration::from_secs(300);

pub(super) fn managed_hlae_process_tree_spec(
    invocation: &vibe_cs_hlae::HlaeCustomLoaderInvocation,
) -> Result<vibe_cs_platform_windows::ProcessTreeSpec, PlatformError> {
    let mut spec = vibe_cs_platform_windows::ProcessTreeSpec::new(invocation.executable())?;
    for argument in invocation.arguments() {
        spec = spec.arg(argument.clone())?;
    }
    Ok(spec.track_direct_child())
}

fn canonical_expected_cs2_executable(path: &Path) -> Result<PathBuf, PlatformError> {
    if !path.is_absolute()
        || !path.is_file()
        || !path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.eq_ignore_ascii_case("cs2.exe"))
    {
        return Err(PlatformError::InvalidInput(
            "managed HLAE launch expects an existing absolute cs2.exe".to_owned(),
        ));
    }
    let canonical = dunce::canonicalize(path).map_err(|error| {
        PlatformError::InvalidInput(format!(
            "managed HLAE expected cs2.exe could not be canonicalized: {error}"
        ))
    })?;
    if !canonical.is_file()
        || !canonical
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.eq_ignore_ascii_case("cs2.exe"))
    {
        return Err(PlatformError::InvalidInput(
            "managed HLAE expected executable must resolve to cs2.exe".to_owned(),
        ));
    }
    Ok(canonical)
}

fn validate_invocation_cs2_identity(
    invocation: &vibe_cs_hlae::HlaeCustomLoaderInvocation,
    expected_cs2_executable: &Path,
) -> Result<(), PlatformError> {
    let mut program_paths = invocation
        .arguments()
        .windows(2)
        .filter(|pair| pair[0].to_str() == Some("-programPath"))
        .map(|pair| PathBuf::from(&pair[1]));
    let program_path = program_paths.next().ok_or_else(|| {
        PlatformError::InvalidInput(
            "typed HLAE invocation does not contain a -programPath".to_owned(),
        )
    })?;
    if program_paths.next().is_some() {
        return Err(PlatformError::InvalidInput(
            "typed HLAE invocation contains multiple -programPath values".to_owned(),
        ));
    }
    let program_path = canonical_expected_cs2_executable(&program_path)?;
    if !program_path
        .as_os_str()
        .eq_ignore_ascii_case(expected_cs2_executable.as_os_str())
    {
        return Err(PlatformError::InvalidInput(
            "expected cs2.exe differs from the typed HLAE -programPath".to_owned(),
        ));
    }
    Ok(())
}

/// Owns the HLAE custom loader and the exact CS2 process it created.
#[derive(Debug)]
pub struct RuntimeManagedHlaeProcess {
    loader_process_id: u32,
    game_process_id: u32,
    tree: vibe_cs_platform_windows::ManagedProcessTree,
}

impl RuntimeManagedHlaeProcess {
    /// Starts the typed custom loader and waits for exactly one matching CS2
    /// process in the same Windows Job Object.
    ///
    /// # Errors
    ///
    /// Rejects invalid timeouts and returns a platform error when launch or
    /// exact process discovery cannot be completed safely.
    pub async fn launch(
        invocation: &vibe_cs_hlae::HlaeCustomLoaderInvocation,
        expected_cs2_executable: &Path,
        game_discovery_timeout: Duration,
        cancellation: &ProcessCancellation,
    ) -> Result<Self, PlatformError> {
        if !(MINIMUM_HLAE_GAME_DISCOVERY_TIMEOUT..=MAXIMUM_HLAE_GAME_DISCOVERY_TIMEOUT)
            .contains(&game_discovery_timeout)
        {
            return Err(PlatformError::InvalidInput(
                "HLAE game discovery timeout must be between 1 millisecond and 300 seconds"
                    .to_owned(),
            ));
        }
        if cancellation.is_cancelled() {
            return Err(PlatformError::Cancelled { process_id: None });
        }
        let expected_cs2_executable = canonical_expected_cs2_executable(expected_cs2_executable)?;
        validate_invocation_cs2_identity(invocation, &expected_cs2_executable)?;
        let spec = managed_hlae_process_tree_spec(invocation)?;
        let tree = vibe_cs_platform_windows::ManagedProcessTree::spawn(&spec, cancellation)?;
        let loader_process_id = tree.primary_process_id();
        let game_process_id = tree
            .wait_for_unique_process(
                &expected_cs2_executable,
                game_discovery_timeout,
                cancellation,
            )
            .await?;
        if cancellation.is_cancelled() {
            return Err(PlatformError::Cancelled {
                process_id: Some(loader_process_id),
            });
        }
        Ok(Self {
            loader_process_id,
            game_process_id,
            tree,
        })
    }

    /// Returns the primary HLAE custom-loader process identifier.
    #[must_use]
    pub const fn loader_process_id(&self) -> u32 {
        self.loader_process_id
    }

    /// Returns the unique exact-path CS2 process identifier in HLAE's job.
    #[must_use]
    pub const fn game_process_id(&self) -> u32 {
        self.game_process_id
    }

    /// Waits for the HLAE loader while retaining ownership of all descendants.
    ///
    /// # Errors
    ///
    /// Returns a platform or cancellation error. Cancellation terminates the
    /// complete managed process tree.
    pub async fn wait_loader(
        &self,
        cancellation: &ProcessCancellation,
    ) -> Result<vibe_cs_platform_windows::ProcessTreeExit, PlatformError> {
        self.tree.wait(cancellation).await
    }

    /// Terminates HLAE and every process in its Windows Job Object.
    ///
    /// # Errors
    ///
    /// Returns a platform error when the job cannot be terminated cleanly.
    pub fn close(self) -> Result<(), PlatformError> {
        self.tree.close()
    }
}
