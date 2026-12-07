use std::{
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

use cap_std::{
    ambient_authority,
    fs::{Dir, File as CapabilityFile},
};
use uuid::Uuid;
use vibe_cs_demo::ValidatedDemo;
use vibe_cs_domain::DomainError;

use super::playback_cache_io::{
    capability_file_matches_name, capability_metadata_is_reparse, copy_playback_snapshot,
    ensure_capability_directory_matches_ambient, open_and_validate_managed_playback,
    validate_ambient_plain_directory, validate_capability_plain_directory,
    validate_capability_plain_file, verify_managed_playback_mapping,
};

const MAXIMUM_PLAYBACK_CACHE_ENTRIES: usize = 4;
const MAXIMUM_PLAYBACK_CACHE_BYTES: u64 = 4 * 1024 * 1024 * 1024;
const MAXIMUM_PLAYBACK_CACHE_SCAN_ENTRIES: usize = 64;
const PLAYBACK_PARTIAL_STALE_AGE: Duration = Duration::from_hours(1);

#[derive(Debug)]
pub(super) enum PlaybackDataDirectory {
    Open(PlaybackDataCapability),
    Unavailable(String),
}

#[derive(Debug)]
pub(super) struct PlaybackDataCapability {
    pub(super) path: PathBuf,
    pub(super) directory: Dir,
}

#[derive(Debug)]
pub(super) struct ManagedPlaybackSnapshot {
    pub(super) path: PathBuf,
    pub(super) directory: Dir,
    pub(super) file: CapabilityFile,
}

#[derive(Debug)]
struct ManagedPlaybackEntry {
    name: OsString,
    bytes: u64,
    modified: std::time::SystemTime,
}

pub(super) fn open_playback_data_directory(
    data_path: &Path,
) -> Result<PlaybackDataCapability, DomainError> {
    let metadata = fs::symlink_metadata(data_path)
        .map_err(|error| playback_cache_io("inspect playback data directory", &error))?;
    validate_ambient_plain_directory(data_path, &metadata)?;
    let directory = Dir::open_ambient_dir(data_path, ambient_authority())
        .map_err(|error| playback_cache_io("open playback data capability", &error))?;
    let opened = directory
        .dir_metadata()
        .map_err(|error| playback_cache_io("inspect playback data capability", &error))?;
    if !opened.is_dir() || capability_metadata_is_reparse(&opened) {
        return Err(DomainError::Conflict(
            "managed playback data capability is not a plain directory".to_owned(),
        ));
    }
    ensure_capability_directory_matches_ambient(
        &directory,
        data_path,
        "managed playback data directory changed while it was opened",
    )?;
    let absolute_path = dunce::canonicalize(data_path)
        .map_err(|error| playback_cache_io("resolve playback data directory", &error))?;
    if !absolute_path.is_absolute() {
        return Err(DomainError::Internal(
            "resolved playback data directory is not absolute".to_owned(),
        ));
    }
    ensure_capability_directory_matches_ambient(
        &directory,
        &absolute_path,
        "resolved playback data directory does not match its capability",
    )?;
    Ok(PlaybackDataCapability {
        path: absolute_path,
        directory,
    })
}

pub(super) fn stage_managed_playback(
    data: &PlaybackDataCapability,
    validated: &ValidatedDemo,
) -> Result<ManagedPlaybackSnapshot, DomainError> {
    if validated.sha256.len() != 64
        || !validated
            .sha256
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit())
    {
        return Err(DomainError::Internal(
            "validated demo returned an invalid content identity".to_owned(),
        ));
    }
    ensure_capability_directory_matches_ambient(
        &data.directory,
        &data.path,
        "managed playback data directory no longer matches its capability",
    )?;
    let directory = open_or_create_playback_cache(&data.directory)?;
    let directory_path = data.path.join("playback-cache");
    ensure_capability_directory_matches_ambient(
        &directory,
        &directory_path,
        "managed playback cache no longer matches its capability",
    )?;
    let target_name = OsString::from(format!("{}.dem", validated.sha256.to_ascii_lowercase()));
    let target_path = directory_path.join(&target_name);
    match directory.symlink_metadata(&target_name) {
        Ok(_) => {
            if let Some(file) =
                open_and_validate_managed_playback(&directory, &target_name, validated)?
            {
                prune_playback_cache(&directory, &target_name)?;
                verify_managed_playback_mapping(&directory, &file, &target_path)?;
                return Ok(ManagedPlaybackSnapshot {
                    path: target_path,
                    directory,
                    file,
                });
            }
            validate_capability_plain_file(&directory, &target_name)?;
            directory
                .remove_file(&target_name)
                .map_err(|error| playback_cache_io("remove invalid cached demo", &error))?;
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(playback_cache_io("inspect managed playback target", &error));
        }
    }

    let temporary_name = OsString::from(format!(
        ".{}.{}.partial.dem",
        validated.sha256,
        Uuid::new_v4()
    ));
    let staging_file =
        match copy_playback_snapshot(&validated.path, &directory, &temporary_name, validated) {
            Ok(file) => file,
            Err(error) => {
                let _ = directory.remove_file(&temporary_name);
                return Err(error);
            }
        };
    let staging_identity =
        match capability_file_matches_name(&directory, &temporary_name, &staging_file) {
            Ok(matches) => matches,
            Err(error) => {
                drop(staging_file);
                let _ = directory.remove_file(&temporary_name);
                return Err(error);
            }
        };
    if !staging_identity {
        drop(staging_file);
        let _ = directory.remove_file(&temporary_name);
        return Err(DomainError::Conflict(
            "managed playback staging file changed before publication".to_owned(),
        ));
    }
    match directory.hard_link(&temporary_name, &directory, &target_name) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            // A concurrent publisher is accepted only after its exact file handle
            // passes the same content and identity checks below.
        }
        Err(error) => {
            drop(staging_file);
            let _ = directory.remove_file(&temporary_name);
            return Err(playback_cache_io(
                "publish managed playback snapshot",
                &error,
            ));
        }
    }
    drop(staging_file);
    directory
        .remove_file(&temporary_name)
        .map_err(|error| playback_cache_io("remove playback snapshot staging file", &error))?;
    let published_file =
        match open_and_validate_managed_playback(&directory, &target_name, validated) {
            Ok(Some(file)) => file,
            Ok(None) => {
                return Err(DomainError::Conflict(
                    "managed playback cache changed during publication".to_owned(),
                ));
            }
            Err(error) => return Err(error),
        };
    prune_playback_cache(&directory, &target_name)?;
    verify_managed_playback_mapping(&directory, &published_file, &target_path)?;
    Ok(ManagedPlaybackSnapshot {
        path: target_path,
        directory,
        file: published_file,
    })
}

pub(super) fn open_or_create_playback_cache(data_directory: &Dir) -> Result<Dir, DomainError> {
    match data_directory.create_dir("playback-cache") {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(playback_cache_io("create playback cache", &error)),
    }
    validate_capability_plain_directory(data_directory, "playback-cache")?;
    let directory = data_directory
        .open_dir("playback-cache")
        .map_err(|error| playback_cache_io("open playback cache capability", &error))?;
    let metadata = directory
        .dir_metadata()
        .map_err(|error| playback_cache_io("inspect playback cache capability", &error))?;
    if !metadata.is_dir() || capability_metadata_is_reparse(&metadata) {
        return Err(DomainError::Conflict(
            "managed playback cache capability is not a plain directory".to_owned(),
        ));
    }
    validate_capability_plain_directory(data_directory, "playback-cache")?;
    Ok(directory)
}

pub(super) fn prune_playback_cache(
    directory: &Dir,
    protected_name: &std::ffi::OsStr,
) -> Result<(), DomainError> {
    let mut entries = Vec::new();
    let mut scanned = 0_usize;
    for entry in directory
        .entries()
        .map_err(|error| playback_cache_io("list playback cache", &error))?
    {
        scanned = scanned.saturating_add(1);
        if scanned > MAXIMUM_PLAYBACK_CACHE_SCAN_ENTRIES {
            return Err(DomainError::Conflict(
                "managed playback cache contains too many entries".to_owned(),
            ));
        }
        let entry =
            entry.map_err(|error| playback_cache_io("read playback cache entry", &error))?;
        let file_name = entry.file_name();
        let Some(file_name_text) = file_name.to_str() else {
            continue;
        };
        if is_managed_playback_partial_name(file_name_text) {
            let metadata = directory
                .symlink_metadata(&file_name)
                .map_err(|error| playback_cache_io("inspect playback staging entry", &error))?;
            if metadata.is_file()
                && !metadata.is_symlink()
                && !capability_metadata_is_reparse(&metadata)
                && metadata
                    .modified()
                    .ok()
                    .and_then(|modified| modified.into_std().elapsed().ok())
                    .is_some_and(|age| age >= PLAYBACK_PARTIAL_STALE_AGE)
            {
                let _ = directory.remove_file(&file_name);
            }
            continue;
        }
        if !is_managed_playback_name(file_name_text) {
            continue;
        }
        let metadata = directory
            .symlink_metadata(&file_name)
            .map_err(|error| playback_cache_io("inspect playback cache entry", &error))?;
        if !metadata.is_file() || metadata.is_symlink() || capability_metadata_is_reparse(&metadata)
        {
            continue;
        }
        entries.push(ManagedPlaybackEntry {
            name: file_name,
            bytes: metadata.len(),
            modified: metadata
                .modified()
                .map_or(std::time::UNIX_EPOCH, cap_std::time::SystemTime::into_std),
        });
    }
    entries.sort_by_key(|entry| entry.modified);
    let mut total_bytes = entries
        .iter()
        .fold(0_u64, |total, entry| total.saturating_add(entry.bytes));
    while entries.len() > MAXIMUM_PLAYBACK_CACHE_ENTRIES
        || total_bytes > MAXIMUM_PLAYBACK_CACHE_BYTES
    {
        let Some(index) = entries
            .iter()
            .position(|entry| entry.name != protected_name)
        else {
            break;
        };
        let entry = entries.remove(index);
        if validate_capability_plain_file(directory, &entry.name).is_err() {
            continue;
        }
        match directory.remove_file(&entry.name) {
            Ok(()) => total_bytes = total_bytes.saturating_sub(entry.bytes),
            Err(error) => {
                tracing::warn!(
                    %error,
                    name = %entry.name.to_string_lossy(),
                    "unable to prune a managed playback cache entry"
                );
            }
        }
    }
    Ok(())
}

pub(super) fn is_managed_playback_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    bytes.len() == 68
        && bytes[..64].iter().all(u8::is_ascii_hexdigit)
        && bytes[64..].eq_ignore_ascii_case(b".dem")
}

fn is_managed_playback_partial_name(name: &str) -> bool {
    let Some(rest) = name.strip_prefix('.') else {
        return false;
    };
    let Some((hash, rest)) = rest.split_once('.') else {
        return false;
    };
    let Some(uuid) = rest.strip_suffix(".partial.dem") else {
        return false;
    };
    hash.len() == 64
        && hash.bytes().all(|byte| byte.is_ascii_hexdigit())
        && Uuid::parse_str(uuid).is_ok()
}

pub(super) fn playback_cache_io(operation: &str, error: &std::io::Error) -> DomainError {
    DomainError::Internal(format!("{operation}: {error}"))
}
