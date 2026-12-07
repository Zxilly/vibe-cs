use std::{
    collections::HashSet,
    fs::{self, File},
    io::Read,
    path::{Component, Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::{BackupState, ManagedFile, TargetState};
use crate::{PlatformError, PlatformResult, io_error};

pub(super) const JOURNAL_FILE_NAME: &str = "managed-files.json";
const MAXIMUM_MANAGED_FILES: usize = 128;
const MAXIMUM_JOURNAL_BYTES: u64 = 256 * 1024;

#[derive(Debug)]
pub(super) struct RestoreAction {
    pub(super) target: PathBuf,
    pub(super) observed: Option<String>,
    pub(super) operation: RestoreOperation,
}

#[derive(Debug)]
pub(super) enum RestoreOperation {
    None,
    Write(Vec<u8>),
    Remove,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Journal {
    pub(super) transaction_id: Uuid,
    pub(super) entries: Vec<JournalEntry>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct JournalEntry {
    pub(super) target: PathBuf,
    pub(super) replacement_sha256: String,
    pub(super) original: OriginalState,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum OriginalState {
    Absent,
    Present {
        sha256: String,
        size: u64,
        backup_name: Option<String>,
    },
}

pub(super) fn load_journal(path: &Path) -> PlatformResult<Option<Journal>> {
    if !path
        .try_exists()
        .map_err(|error| io_error("checking recovery journal", path, error))?
    {
        return Ok(None);
    }
    let bytes = read_bounded_file(path, MAXIMUM_JOURNAL_BYTES)?;
    let journal: Journal = serde_json::from_slice(&bytes)?;
    if journal.entries.is_empty() || journal.entries.len() > MAXIMUM_MANAGED_FILES {
        return Err(PlatformError::BackupIntegrity {
            path: path.to_path_buf(),
            reason: "journal entry count is invalid".to_owned(),
        });
    }
    let managed = journal
        .entries
        .iter()
        .map(|entry| ManagedFile {
            target: entry.target.clone(),
            replacement_sha256: entry.replacement_sha256.clone(),
        })
        .collect::<Vec<_>>();
    validate_managed_files(&managed)?;
    Ok(Some(journal))
}

pub(super) fn backup_state(
    recovery_dir: &Path,
    maximum_file_bytes: u64,
    index: usize,
    entry: &JournalEntry,
) -> BackupState {
    let OriginalState::Present {
        sha256: expected_hash,
        size,
        backup_name: Some(recorded_name),
    } = &entry.original
    else {
        return if matches!(entry.original, OriginalState::Absent) {
            BackupState::NotRequired
        } else {
            BackupState::Tampered
        };
    };
    let expected_name = backup_name(index, &entry.target);
    if recorded_name != &expected_name {
        return BackupState::Tampered;
    }
    let path = recovery_dir.join(expected_name);
    match read_bounded_file(&path, maximum_file_bytes) {
        Ok(bytes)
            if u64::try_from(bytes.len()).ok() == Some(*size)
                && sha256(&bytes) == *expected_hash =>
        {
            BackupState::Verified
        }
        Err(PlatformError::Io { source, .. }) if source.kind() == std::io::ErrorKind::NotFound => {
            BackupState::Missing
        }
        Ok(_) | Err(_) => BackupState::Tampered,
    }
}

pub(super) fn target_state(
    entry: &JournalEntry,
    maximum_file_bytes: u64,
) -> PlatformResult<TargetState> {
    let Some(hash) = optional_file_hash(&entry.target, maximum_file_bytes)? else {
        return Ok(TargetState::Missing);
    };
    if let OriginalState::Present {
        sha256: original, ..
    } = &entry.original
        && hash == *original
    {
        return Ok(TargetState::Original);
    }
    if hash == entry.replacement_sha256 {
        Ok(TargetState::Managed)
    } else {
        Ok(TargetState::Diverged)
    }
}

pub(super) fn verify_restored(journal: &Journal, maximum_file_bytes: u64) -> PlatformResult<()> {
    for entry in &journal.entries {
        let current = optional_file_hash(&entry.target, maximum_file_bytes)?;
        let valid = match &entry.original {
            OriginalState::Absent => current.is_none(),
            OriginalState::Present { sha256, .. } => current.as_deref() == Some(sha256),
        };
        if !valid {
            return Err(PlatformError::RecoveryConflict {
                path: entry.target.clone(),
                reason: "restored target failed final verification".to_owned(),
            });
        }
    }
    Ok(())
}

pub(super) fn validate_managed_files(managed: &[ManagedFile]) -> PlatformResult<()> {
    if managed.is_empty() || managed.len() > MAXIMUM_MANAGED_FILES {
        return Err(PlatformError::InvalidInput(format!(
            "managed file collection must contain 1..={MAXIMUM_MANAGED_FILES} entries"
        )));
    }
    let mut paths = HashSet::with_capacity(managed.len());
    for file in managed {
        validate_absolute_path(&file.target)?;
        let parent = file.target.parent().ok_or_else(|| {
            PlatformError::InvalidInput("managed target has no parent directory".to_owned())
        })?;
        if !parent.is_dir() {
            return Err(PlatformError::InvalidInput(
                "managed target parent must be an existing directory".to_owned(),
            ));
        }
        if !is_sha256(&file.replacement_sha256) {
            return Err(PlatformError::InvalidInput(
                "replacement SHA-256 must be 64 lowercase hexadecimal characters".to_owned(),
            ));
        }
        let key = normalized_path_key(&file.target)?;
        if !paths.insert(key) {
            return Err(PlatformError::InvalidInput(
                "managed file collection contains duplicate targets".to_owned(),
            ));
        }
    }
    Ok(())
}

pub(super) fn validate_absolute_path(path: &Path) -> PlatformResult<()> {
    if !path.is_absolute()
        || path.file_name().is_none()
        || path
            .components()
            .any(|component| matches!(component, Component::ParentDir | Component::CurDir))
    {
        return Err(PlatformError::InvalidInput(
            "managed paths must be absolute, normalized, and named".to_owned(),
        ));
    }
    let text = path.to_str().ok_or_else(|| {
        PlatformError::InvalidInput("managed path is not valid Unicode".to_owned())
    })?;
    if text.chars().any(char::is_control) {
        return Err(PlatformError::InvalidInput(
            "managed path contains control characters".to_owned(),
        ));
    }
    Ok(())
}

fn normalized_path_key(path: &Path) -> PlatformResult<String> {
    let text = path.to_str().ok_or_else(|| {
        PlatformError::InvalidInput("managed path is not valid Unicode".to_owned())
    })?;
    Ok(if cfg!(windows) {
        text.to_lowercase()
    } else {
        text.to_owned()
    })
}

pub(super) fn backup_name(index: usize, target: &Path) -> String {
    let path_hash = sha256(target.to_string_lossy().as_bytes());
    format!("{index:04}-{path_hash}.backup")
}

pub(super) fn optional_file_hash(
    path: &Path,
    maximum_bytes: u64,
) -> PlatformResult<Option<String>> {
    match path.try_exists() {
        Ok(false) => Ok(None),
        Ok(true) => read_bounded_file(path, maximum_bytes).map(|bytes| Some(sha256(&bytes))),
        Err(error) => Err(io_error("checking managed file", path, error)),
    }
}

pub(super) fn read_bounded_file(path: &Path, maximum_bytes: u64) -> PlatformResult<Vec<u8>> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| io_error("reading file metadata", path, error))?;
    if !metadata.file_type().is_file() || metadata.file_type().is_symlink() {
        return Err(PlatformError::BackupIntegrity {
            path: path.to_path_buf(),
            reason: "path is not a regular non-symlink file".to_owned(),
        });
    }
    if metadata.len() > maximum_bytes {
        return Err(PlatformError::BackupIntegrity {
            path: path.to_path_buf(),
            reason: format!("file exceeds the {maximum_bytes}-byte safety limit"),
        });
    }
    let file = File::open(path).map_err(|error| io_error("opening file", path, error))?;
    let mut bytes = Vec::with_capacity(usize::try_from(metadata.len()).unwrap_or(0));
    file.take(maximum_bytes.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|error| io_error("reading file", path, error))?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > maximum_bytes {
        return Err(PlatformError::BackupIntegrity {
            path: path.to_path_buf(),
            reason: format!("file exceeds the {maximum_bytes}-byte safety limit"),
        });
    }
    Ok(bytes)
}

pub(super) fn sha256(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn is_sha256(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}
