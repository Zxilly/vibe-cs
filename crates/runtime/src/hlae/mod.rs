mod encoder;
mod process;
mod stability;

#[cfg(test)]
mod tests;

use std::path::Path;

use vibe_cs_hlae::{
    CompiledHlaePlan, ExportedHlaePlan, HlaeBundleLaunchInputs, HlaeDiscovery, HlaeError,
    HlaeLaunchProfile, HlaeNotice, HlaePlan, LaunchResolution, build_hlae_launch_profile,
    compile_hlae_plan, discover_managed_hlae, export_hlae_plan, validate_hlae_plan,
};

pub use encoder::{
    HlaeTakeMp4EncodeError, HlaeTakeMp4EncodeEvidence, HlaeTakeMp4EncodeRequest,
    RuntimeHlaeSequenceEncoder,
};
pub use process::RuntimeManagedHlaeProcess;
pub use stability::{HlaeTakeStabilityError, HlaeTakeStabilityPolicy, wait_for_stable_hlae_take};

/// Process-free HLAE adapter used by desktop commands and AI tool boundaries.
///
/// Deliberately has no launch or execute method. A caller can discover an
/// installation, validate a typed plan, and preview the exact generated files.
#[derive(Debug, Default)]
pub struct RuntimeHlaePort;

impl RuntimeHlaePort {
    /// Locates the integrity-verified application-managed release without
    /// loading or running its binaries.
    #[must_use]
    pub fn discover(managed_root: &Path) -> HlaeDiscovery {
        discover_managed_hlae(managed_root)
    }

    /// Produces a dry-run bundle for review without writing or executing it.
    ///
    /// # Errors
    ///
    /// Returns [`HlaeError`] when the plan or artifact path is invalid.
    pub fn compile(
        plan: &HlaePlan,
        artifact_directory: &Path,
    ) -> Result<CompiledHlaePlan, HlaeError> {
        compile_hlae_plan(plan, artifact_directory)
    }

    /// Validates a typed camera plan and returns non-blocking review notices.
    ///
    /// # Errors
    ///
    /// Returns [`HlaeError`] when the plan contains unsafe or invalid values.
    pub fn validate(plan: &HlaePlan) -> Result<Vec<HlaeNotice>, HlaeError> {
        validate_hlae_plan(plan)
    }

    /// Atomically writes a no-clobber bundle below an application-managed root.
    ///
    /// # Errors
    ///
    /// Returns [`HlaeError`] when validation, safe staging, or atomic
    /// publication fails. Existing bundles are never replaced.
    pub fn export(
        plan: &HlaePlan,
        managed_root: &Path,
        bundle_name: &str,
        launch_inputs: &HlaeBundleLaunchInputs,
    ) -> Result<ExportedHlaePlan, HlaeError> {
        export_hlae_plan(plan, managed_root, bundle_name, launch_inputs)
    }

    /// Produces fixed official custom-loader fields with `-insecure` enforced.
    ///
    /// # Errors
    ///
    /// Returns [`HlaeError`] when an installation path, CS2 path, config root,
    /// or resolution is invalid.
    pub fn launch_profile(
        installation: &vibe_cs_hlae::HlaeInstallation,
        cs2_executable: &Path,
        steam_executable: &Path,
        moviemaking_config_root: &Path,
        resolution: LaunchResolution,
    ) -> Result<HlaeLaunchProfile, HlaeError> {
        build_hlae_launch_profile(
            installation,
            cs2_executable,
            steam_executable,
            moviemaking_config_root,
            resolution,
        )
    }
}
