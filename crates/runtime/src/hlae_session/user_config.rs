use std::{fs, path::Path};

use vibe_cs_hlae::HlaeError;
use vibe_cs_platform_windows::atomic_write_new;

use super::types::RuntimeHlaeSessionError;

const MAXIMUM_USER_CONFIG_FILES: usize = 32;
const MAXIMUM_USER_CONFIG_FILE_BYTES: u64 = 2 * 1_024 * 1_024;
const MAXIMUM_USER_CONFIG_TOTAL_BYTES: u64 = 8 * 1_024 * 1_024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum InheritedCs2ConfigKind {
    UserConvars,
    UserKeys,
    MachineConvars,
    Video,
}

pub(super) fn inherited_cs2_config_kind(name: &std::ffi::OsStr) -> Option<InheritedCs2ConfigKind> {
    let name = name.to_str()?.to_ascii_lowercase();
    let is_vcfg = Path::new(&name)
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("vcfg"));
    if is_vcfg && !name.contains("_origin") {
        if name.starts_with("cs2_user_convars_") && name.contains("_slot") {
            return Some(InheritedCs2ConfigKind::UserConvars);
        }
        if name.starts_with("cs2_user_keys_") && name.contains("_slot") {
            return Some(InheritedCs2ConfigKind::UserKeys);
        }
        if name.starts_with("cs2_machine_convars") {
            return Some(InheritedCs2ConfigKind::MachineConvars);
        }
    }
    (name == "cs2_video.txt").then_some(InheritedCs2ConfigKind::Video)
}

/// The preview only needs the display exponent used by the managed game.
/// Leave configuration optional and never forward or persist the VCFG.
pub(crate) fn read_display_gamma(source: &Path) -> Option<f32> {
    use std::io::Read;
    let dir = fs::symlink_metadata(source).ok()?;
    if !dir.is_dir() || metadata_is_reparse_point(&dir) {
        return None;
    }
    let path = source.join("cs2_machine_convars.vcfg");
    let meta = fs::symlink_metadata(&path).ok()?;
    if !meta.is_file()
        || metadata_is_reparse_point(&meta)
        || meta.len() > MAXIMUM_USER_CONFIG_FILE_BYTES
    {
        return None;
    }
    let mut config = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(MAXIMUM_USER_CONFIG_FILE_BYTES + 1)
        .read_to_end(&mut config)
        .ok()?;
    if config.len() as u64 > MAXIMUM_USER_CONFIG_FILE_BYTES {
        return None;
    }
    config.split(|b| *b == b'\n').find_map(|line| {
        let mut fields = line.split(|b| *b == b'"');
        if !fields.next()?.trim_ascii().is_empty()
            || !fields.next()?.eq_ignore_ascii_case(b"r_fullscreen_gamma")
            || !fields.next()?.trim_ascii().is_empty()
        {
            return None;
        }
        let gamma = std::str::from_utf8(fields.next()?)
            .ok()?
            .parse::<f32>()
            .ok()?;
        fields.next()?;
        (0.1..=8.0).contains(&gamma).then_some(gamma)
    })
}

#[test]
fn preview_uses_only_valid_active_machine_display_gamma() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("cs2_machine_convars.vcfg");
    let valid = b"\t\"r_fullscreen_gamma\"\t\"2.05\"\r\n";
    fs::write(dir.path().join("cs2_machine_convars_origin.vcfg"), valid).unwrap();
    assert_eq!(read_display_gamma(dir.path()), None);
    for invalid in ["NaN", "0", "-1", "1e9", "inf", ""] {
        fs::write(
            &file,
            format!("// \"r_fullscreen_gamma\" \"2.1\"\n\"r_fullscreen_gamma\" \"{invalid}\"\n"),
        )
        .unwrap();
        assert_eq!(read_display_gamma(dir.path()), None);
    }
    fs::write(&file, valid).unwrap();
    assert_eq!(read_display_gamma(dir.path()), Some(2.05));
    assert_eq!(fs::read(&file).unwrap(), valid);
}

/// Capture at the requested pixel dimensions. A game preference for FSR
/// otherwise lowers the internal resolution even when the window is 1080p.
/// Only the in-memory copy of the engine-written video settings is changed.
fn use_native_resolution(video: &mut [u8]) {
    for line in video.split_mut(|b| *b == b'\n') {
        let mut fields = line.split_mut(|b| *b == b'"');
        if !fields
            .next()
            .is_some_and(|field| field.trim_ascii().is_empty())
            || !fields
                .next()
                .is_some_and(|key| key.eq_ignore_ascii_case(b"setting.videocfg_fsr_detail"))
            || !fields
                .next()
                .is_some_and(|field| field.trim_ascii().is_empty())
        {
            continue;
        }
        if let Some(value) = fields.next()
            && value.iter().all(u8::is_ascii_digit)
        {
            value.fill(b'0');
        }
    }
}

pub(super) fn snapshot_cs2_user_config(
    source: &Path,
    destination: &Path,
) -> Result<(), RuntimeHlaeSessionError> {
    let source_metadata =
        fs::symlink_metadata(source).map_err(|source_error| RuntimeHlaeSessionError::Io {
            operation: "inspecting Steam user config snapshot source at",
            path: source.to_path_buf(),
            source: source_error,
        })?;
    let destination_metadata =
        fs::symlink_metadata(destination).map_err(|source_error| RuntimeHlaeSessionError::Io {
            operation: "inspecting managed user config snapshot destination at",
            path: destination.to_path_buf(),
            source: source_error,
        })?;
    if source_metadata.file_type().is_symlink()
        || metadata_is_reparse_point(&source_metadata)
        || !source_metadata.is_dir()
        || destination_metadata.file_type().is_symlink()
        || metadata_is_reparse_point(&destination_metadata)
        || !destination_metadata.is_dir()
    {
        return Err(HlaeError::InvalidPlan(
            "CS2 user config snapshot endpoints must be plain directories".to_owned(),
        )
        .into());
    }
    let canonical_source =
        dunce::canonicalize(source).map_err(|source_error| RuntimeHlaeSessionError::Io {
            operation: "canonicalizing Steam user config snapshot source at",
            path: source.to_path_buf(),
            source: source_error,
        })?;
    let canonical_destination =
        dunce::canonicalize(destination).map_err(|source_error| RuntimeHlaeSessionError::Io {
            operation: "canonicalizing managed user config snapshot destination at",
            path: destination.to_path_buf(),
            source: source_error,
        })?;
    if canonical_source == canonical_destination
        || canonical_source.starts_with(&canonical_destination)
        || canonical_destination.starts_with(&canonical_source)
    {
        return Err(HlaeError::InvalidPlan(
            "CS2 user config source and managed snapshot must be separate trees".to_owned(),
        )
        .into());
    }
    let mut entries = fs::read_dir(&canonical_source)
        .map_err(|source_error| RuntimeHlaeSessionError::Io {
            operation: "reading Steam user config snapshot directory at",
            path: canonical_source.clone(),
            source: source_error,
        })?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|source_error| RuntimeHlaeSessionError::Io {
            operation: "enumerating Steam user config snapshot directory at",
            path: canonical_source.clone(),
            source: source_error,
        })?;
    entries.sort_by_key(std::fs::DirEntry::file_name);

    let mut copied_files = 0_usize;
    let mut copied_bytes = 0_u64;
    let mut found_user_convars = false;
    for entry in entries {
        let name = entry.file_name();
        let Some(kind) = inherited_cs2_config_kind(&name) else {
            continue;
        };
        let source_path = entry.path();
        let destination_path = canonical_destination.join(&name);
        let metadata = fs::symlink_metadata(&source_path).map_err(|source_error| {
            RuntimeHlaeSessionError::Io {
                operation: "inspecting Steam user config snapshot entry at",
                path: source_path.clone(),
                source: source_error,
            }
        })?;
        if metadata.file_type().is_symlink() || metadata_is_reparse_point(&metadata) {
            return Err(HlaeError::InvalidPlan(
                "inherited CS2 setting is a linked or reparse-point entry".to_owned(),
            )
            .into());
        }
        if !metadata.is_file() {
            return Err(HlaeError::InvalidPlan(
                "inherited CS2 setting is not a regular file".to_owned(),
            )
            .into());
        }
        copied_files = copied_files.checked_add(1).ok_or_else(|| {
            HlaeError::InvalidPlan("CS2 user config file count overflowed".to_owned())
        })?;
        if copied_files > MAXIMUM_USER_CONFIG_FILES {
            return Err(HlaeError::InvalidPlan(format!(
                "CS2 user settings exceed {MAXIMUM_USER_CONFIG_FILES} files"
            ))
            .into());
        }
        if metadata.len() > MAXIMUM_USER_CONFIG_FILE_BYTES {
            return Err(HlaeError::InvalidPlan(format!(
                "CS2 user configuration contains a file larger than {MAXIMUM_USER_CONFIG_FILE_BYTES} bytes"
            ))
            .into());
        }
        copied_bytes = copied_bytes.checked_add(metadata.len()).ok_or_else(|| {
            HlaeError::InvalidPlan("CS2 user config byte count overflowed".to_owned())
        })?;
        if copied_bytes > MAXIMUM_USER_CONFIG_TOTAL_BYTES {
            return Err(HlaeError::InvalidPlan(format!(
                "CS2 user settings exceed {MAXIMUM_USER_CONFIG_TOTAL_BYTES} bytes"
            ))
            .into());
        }
        let mut bytes =
            fs::read(&source_path).map_err(|source_error| RuntimeHlaeSessionError::Io {
                operation: "reading Steam user config snapshot file at",
                path: source_path.clone(),
                source: source_error,
            })?;
        let after = fs::symlink_metadata(&source_path).map_err(|source_error| {
            RuntimeHlaeSessionError::Io {
                operation: "revalidating Steam user config snapshot file at",
                path: source_path.clone(),
                source: source_error,
            }
        })?;
        if after.file_type().is_symlink()
            || metadata_is_reparse_point(&after)
            || !after.is_file()
            || after.len() != metadata.len()
            || u64::try_from(bytes.len()).ok() != Some(metadata.len())
            || after.modified().ok() != metadata.modified().ok()
        {
            return Err(HlaeError::InvalidPlan(
                "CS2 user configuration changed while its isolated snapshot was being read"
                    .to_owned(),
            )
            .into());
        }
        if kind == InheritedCs2ConfigKind::Video {
            use_native_resolution(&mut bytes);
        }
        atomic_write_new(&destination_path, &bytes)?;
        found_user_convars |= kind == InheritedCs2ConfigKind::UserConvars;
    }
    if !found_user_convars {
        return Err(HlaeError::InvalidPlan(
            "active Steam user configuration has no current CS2 user convar file".to_owned(),
        )
        .into());
    }
    if dunce::canonicalize(source).ok().as_deref() != Some(canonical_source.as_path())
        || dunce::canonicalize(destination).ok().as_deref() != Some(canonical_destination.as_path())
    {
        return Err(HlaeError::InvalidPlan(
            "CS2 user config snapshot endpoint changed during publication".to_owned(),
        )
        .into());
    }
    Ok(())
}

pub(super) fn remove_user_config_snapshot(
    job_root: &Path,
    managed_config_contents: &[u8],
) -> Result<(), RuntimeHlaeSessionError> {
    let job_metadata =
        fs::symlink_metadata(job_root).map_err(|source| RuntimeHlaeSessionError::Io {
            operation: "revalidating managed job before user config cleanup at",
            path: job_root.to_path_buf(),
            source,
        })?;
    let config_directory = job_root.join("cfg");
    let config_metadata =
        fs::symlink_metadata(&config_directory).map_err(|source| RuntimeHlaeSessionError::Io {
            operation: "revalidating isolated user config before cleanup at",
            path: config_directory.clone(),
            source,
        })?;
    if job_metadata.file_type().is_symlink()
        || metadata_is_reparse_point(&job_metadata)
        || !job_metadata.is_dir()
        || config_metadata.file_type().is_symlink()
        || metadata_is_reparse_point(&config_metadata)
        || !config_metadata.is_dir()
    {
        return Err(HlaeError::InvalidPlan(
            "managed job or isolated user config changed to a linked path before cleanup"
                .to_owned(),
        )
        .into());
    }
    let canonical_job =
        dunce::canonicalize(job_root).map_err(|source| RuntimeHlaeSessionError::Io {
            operation: "canonicalizing managed job before user config cleanup at",
            path: job_root.to_path_buf(),
            source,
        })?;
    let canonical_config =
        dunce::canonicalize(&config_directory).map_err(|source| RuntimeHlaeSessionError::Io {
            operation: "canonicalizing isolated user config before cleanup at",
            path: config_directory.clone(),
            source,
        })?;
    if canonical_config.parent() != Some(canonical_job.as_path()) {
        return Err(HlaeError::InvalidPlan(
            "isolated user config escaped the managed job before cleanup".to_owned(),
        )
        .into());
    }
    fs::remove_dir_all(&canonical_config).map_err(|source| RuntimeHlaeSessionError::Io {
        operation: "removing isolated user config snapshot at",
        path: canonical_config.clone(),
        source,
    })?;
    fs::create_dir(&canonical_config).map_err(|source| RuntimeHlaeSessionError::Io {
        operation: "recreating sanitized managed cfg directory at",
        path: canonical_config.clone(),
        source,
    })?;
    atomic_write_new(
        &canonical_job.join(vibe_cs_hlae::HLAE_MANAGED_SESSION_CONFIG_RELATIVE_PATH),
        managed_config_contents,
    )?;
    Ok(())
}

#[cfg(windows)]
pub(super) fn metadata_is_reparse_point(metadata: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt as _;

    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
pub(super) fn metadata_is_reparse_point(_metadata: &fs::Metadata) -> bool {
    false
}
