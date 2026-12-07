use std::{collections::BTreeMap, path::Path};

use crate::validate::validate_safe_path;
use crate::{HlaeError, HlaeInstallation, HlaeLaunchProfile, HlaeSafetyPolicy, LaunchResolution};

/// Creates the fixed, `-insecure` custom-loader profile documented by HLAE.
///
/// No free-form launch option is accepted, so an AI response cannot inject a
/// switch, console command, environment variable, or shell expression.
///
/// # Errors
///
/// Returns [`HlaeError`] when an executable, path, or resolution is invalid.
pub fn build_hlae_launch_profile(
    installation: &HlaeInstallation,
    cs2_executable: &Path,
    steam_executable: &Path,
    moviemaking_config_root: &Path,
    resolution: LaunchResolution,
) -> Result<HlaeLaunchProfile, HlaeError> {
    if !installation.executable.is_file()
        || !installation.source2_hook.is_file()
        || !installation
            .executable
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.eq_ignore_ascii_case("HLAE.exe"))
        || !installation
            .source2_hook
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.eq_ignore_ascii_case("AfxHookSource2.dll"))
    {
        return Err(HlaeError::InvalidInstallation(
            "HLAE.exe or x64/AfxHookSource2.dll is invalid".to_owned(),
        ));
    }
    validate_safe_path(cs2_executable, "gameExecutable", true)?;
    validate_safe_path(steam_executable, "steamExecutable", true)?;
    validate_safe_path(moviemaking_config_root, "moviemakingConfigRoot", true)?;
    if !cs2_executable.is_file()
        || !cs2_executable
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.eq_ignore_ascii_case("cs2.exe"))
    {
        return Err(HlaeError::InvalidInstallation(
            "game executable must be an existing cs2.exe".to_owned(),
        ));
    }
    if !steam_executable.is_file()
        || !steam_executable
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.eq_ignore_ascii_case("steam.exe"))
    {
        return Err(HlaeError::InvalidInstallation(
            "Steam executable must be an existing steam.exe".to_owned(),
        ));
    }
    if !(320..=4_096).contains(&resolution.width) || !(240..=2_304).contains(&resolution.height) {
        return Err(HlaeError::InvalidPlan(
            "launch resolution is outside the supported range".to_owned(),
        ));
    }
    if !resolution.width.is_multiple_of(2) || !resolution.height.is_multiple_of(2) {
        return Err(HlaeError::InvalidPlan(
            "launch resolution must use even dimensions for native MP4 output".to_owned(),
        ));
    }

    let mut environment = BTreeMap::new();
    let steam_root = steam_executable.parent().ok_or_else(|| {
        HlaeError::InvalidInstallation("Steam executable has no parent directory".to_owned())
    })?;
    environment.insert("SteamAppId".to_owned(), "730".to_owned());
    environment.insert("SteamClientLaunch".to_owned(), "1".to_owned());
    environment.insert("SteamGameId".to_owned(), "730".to_owned());
    environment.insert("SteamOverlayGameId".to_owned(), "730".to_owned());
    environment.insert(
        "SteamPath".to_owned(),
        steam_root.to_string_lossy().into_owned(),
    );
    environment.insert(
        "USRLOCALCSGO".to_owned(),
        // HLAE forwards this value into Source 2's search paths. Windows
        // verbatim paths are valid for Win32 file APIs but not as Source 2
        // search-path strings, so expose the ordinary DOS form.
        dunce::simplified(moviemaking_config_root)
            .to_string_lossy()
            .into_owned(),
    );
    Ok(HlaeLaunchProfile {
        hlae_executable: installation.executable.clone(),
        hook_library: installation.source2_hook.clone(),
        game_executable: cs2_executable.to_path_buf(),
        arguments: vec![
            "-steam".to_owned(),
            "-worldwide".to_owned(),
            "-insecure".to_owned(),
            "+sv_lan".to_owned(),
            "1".to_owned(),
            "-console".to_owned(),
            "-sw".to_owned(),
            "-w".to_owned(),
            resolution.width.to_string(),
            "-h".to_owned(),
            resolution.height.to_string(),
            "-afxFixNetCon".to_owned(),
            "-afxDisableSteamStorage".to_owned(),
        ],
        environment,
        safety: HlaeSafetyPolicy {
            insecure_mode_required: true,
            vac_servers_prohibited: true,
            demo_playback_only: true,
        },
    })
}
