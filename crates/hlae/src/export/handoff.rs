use std::path::Path;

use crate::{
    GeneratedArtifact, HLAE_BUNDLE_LAUNCH_PROFILE_FILE, HLAE_BUNDLE_MANIFEST_FILE,
    HLAE_BUNDLE_README_FILE, HlaeBundleLaunchHandoff, HlaeBundleLaunchInputs, HlaeError, HlaePlan,
    build_hlae_launch_profile,
};

pub(super) fn compile_handoff(
    plan: &HlaePlan,
    destination: &Path,
    inputs: &HlaeBundleLaunchInputs,
) -> Result<[GeneratedArtifact; 2], HlaeError> {
    let profile = build_hlae_launch_profile(
        &inputs.installation,
        &inputs.game_executable,
        &inputs.steam_executable,
        destination,
        inputs.resolution,
    )?;
    let instructions = vec![
        "Review README.txt, the completion manifest, and every generated artifact before use."
            .to_owned(),
        "Enter the typed launch-profile paths, arguments, and environment values as separate fields in the official HLAE custom loader; never use a shell."
            .to_owned(),
        "Launch only an offline demo session with -insecure; VAC-protected servers are prohibited."
            .to_owned(),
        "Open the target demo, then enter the reviewed vibe_cs_hlae.cfg lines in the CS2 console in their listed order."
            .to_owned(),
    ];
    let handoff = HlaeBundleLaunchHandoff {
        launch_profile: profile,
        demo_path: plan.demo_path.clone(),
        bootstrap_config: "vibe_cs_hlae.cfg".to_owned(),
        instructions,
    };
    let launch_profile =
        serde_json::to_string_pretty(&handoff).map_err(|error| HlaeError::ArtifactIo {
            operation: "serialize HLAE launch handoff",
            message: error.to_string(),
        })? + "\n";
    let readme = format!(
        "Vibe CS — HLAE offline demo handoff\n\nSAFETY BOUNDARY\n- Offline demo playback only.\n- -insecure is mandatory.\n- VAC-protected servers are prohibited.\n- Vibe CS does not launch HLAE, CS2, a shell, or console commands.\n\nTARGETS\n- HLAE: {}\n- Source 2 hook: {}\n- CS2: {}\n- Demo: {}\n- Bootstrap: {}\n- Typed profile: {}\n\nSTEPS\n1. Review {} and all files covered by it.\n2. Open the official HLAE custom loader. Copy each path, argument, and environment value from {} into its matching field. Keep -insecure enabled.\n3. Start CS2 only for offline demo playback; do not connect to a VAC-protected server.\n4. Open the target demo, then enter the reviewed lines from {} in the CS2 console in their listed order.\n5. Preview mode draws the camera path; capture mode writes the configured lossless image sequence and optional WAV.\n",
        handoff.launch_profile.hlae_executable.display(),
        handoff.launch_profile.hook_library.display(),
        handoff.launch_profile.game_executable.display(),
        handoff.demo_path.display(),
        handoff.bootstrap_config,
        HLAE_BUNDLE_LAUNCH_PROFILE_FILE,
        HLAE_BUNDLE_MANIFEST_FILE,
        HLAE_BUNDLE_LAUNCH_PROFILE_FILE,
        handoff.bootstrap_config,
    );
    let handoff_bytes = readme
        .len()
        .checked_add(launch_profile.len())
        .ok_or_else(|| HlaeError::InvalidPlan("HLAE handoff size overflow".to_owned()))?;
    if handoff_bytes > 256 * 1024 {
        return Err(HlaeError::InvalidPlan(
            "HLAE handoff exceeds the 256 KiB limit".to_owned(),
        ));
    }
    Ok([
        GeneratedArtifact {
            path: destination.join(HLAE_BUNDLE_README_FILE),
            media_type: "text/plain".to_owned(),
            contents: readme,
        },
        GeneratedArtifact {
            path: destination.join(HLAE_BUNDLE_LAUNCH_PROFILE_FILE),
            media_type: "application/json".to_owned(),
            contents: launch_profile,
        },
    ])
}
