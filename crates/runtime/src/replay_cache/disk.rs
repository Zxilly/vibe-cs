use std::{
    ffi::{OsStr, OsString},
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::Arc,
    time::SystemTime,
};

use cap_std::fs::Dir;
use chrono::Utc;
use tokio::sync::OwnedMutexGuard;
use vibe_cs_application::{ReplayCacheCleanup, ReplayCacheStatus};
use vibe_cs_domain::DomainError;

use super::{CACHE_FILE_EXTENSION, ReplayCache, WIRE_CACHE_FILE_EXTENSION};
use crate::cache_directory::{
    capability_metadata_is_reparse, ensure_cache_directory_mapping, initialize_cache_directory,
    open_verified_plain_file, remove_verified_file,
};

const MAXIMUM_CACHE_BYTES: u64 = 512 * 1024 * 1024;
const MAXIMUM_CACHE_ENTRIES: usize = 128;
const MAXIMUM_SCAN_ENTRIES: usize = 2_048;

#[derive(Debug)]
pub(super) struct Disk {
    root: PathBuf,
    directory: Result<Dir, String>,
}

impl Disk {
    pub(super) fn new(root: PathBuf) -> Self {
        match initialize_cache_directory(&root) {
            Ok((root, directory)) => Self {
                root,
                directory: Ok(directory),
            },
            Err(error) => Self {
                root,
                directory: Err(error.to_string()),
            },
        }
    }
}

/// Blocking jobs outlive a canceled await. Keep the gate locked until both the
/// request and its final I/O job release the bound directory.
pub(super) struct LockedDisk {
    guard: Arc<OwnedMutexGuard<Disk>>,
}

impl LockedDisk {
    pub(super) async fn run<T: Send + 'static>(
        &self,
        action: &'static str,
        operation: impl FnOnce(&Dir) -> Result<T, DomainError> + Send + 'static,
    ) -> Result<T, DomainError> {
        let disk = Arc::clone(&self.guard);
        tokio::task::spawn_blocking(move || {
            let directory = disk.directory.as_ref().map_err(|message| {
                DomainError::Internal(format!("replay cache initialization failed: {message}"))
            })?;
            ensure_cache_directory_mapping(directory, &disk.root)?;
            let result = operation(directory)?;
            ensure_cache_directory_mapping(directory, &disk.root)?;
            Ok(result)
        })
        .await
        .map_err(|error| {
            DomainError::Internal(format!("replay cache {action} task failed: {error}"))
        })?
    }
}

#[derive(Debug)]
struct CacheEntry {
    name: OsString,
    bytes: u64,
    modified: SystemTime,
}

impl ReplayCache {
    pub(super) async fn lock_disk(&self) -> LockedDisk {
        LockedDisk {
            guard: Arc::new(Arc::clone(&self.disk).lock_owned().await),
        }
    }

    pub(crate) async fn status(&self) -> Result<ReplayCacheStatus, DomainError> {
        let (entries, scan_complete) = self.lock_disk().await.run("status", scan_entries).await?;
        Ok(ReplayCacheStatus {
            entries: u64::try_from(entries.len()).unwrap_or(u64::MAX),
            bytes: entries
                .iter()
                .fold(0_u64, |total, entry| total.saturating_add(entry.bytes)),
            maximum_entries: u64::try_from(MAXIMUM_CACHE_ENTRIES).unwrap_or(u64::MAX),
            maximum_bytes: MAXIMUM_CACHE_BYTES,
            scan_complete,
            checked_at: Utc::now(),
        })
    }

    pub(crate) async fn clear(&self) -> Result<ReplayCacheCleanup, DomainError> {
        let disk = self.lock_disk().await;
        *self.wire_cache.lock().await = None;
        disk.run("clear", clear_entries).await
    }
}

fn clear_entries(directory: &Dir) -> Result<ReplayCacheCleanup, DomainError> {
    let mut removed_entries = 0_u64;
    let mut freed_bytes = 0_u64;
    let mut failed_entries = 0_u64;
    let mut scanned = 0_usize;
    let mut entries = directory
        .entries()
        .map_err(|error| cache_io_error("list", &error))?;
    let scan_complete = loop {
        let Some(entry) = entries.next() else {
            break true;
        };
        if scanned >= MAXIMUM_SCAN_ENTRIES {
            break false;
        }
        let entry = entry.map_err(|error| cache_io_error("read directory entry", &error))?;
        scanned += 1;
        let name = entry.file_name();
        let file_name = name.to_string_lossy();
        if !is_managed_cache_name(&file_name) && !is_managed_temporary_name(&file_name) {
            continue;
        }
        let Ok((file, metadata)) = open_verified_plain_file(directory, &name) else {
            failed_entries = failed_entries.saturating_add(1);
            continue;
        };
        let bytes = metadata.len();
        match remove_verified_file(directory, &name, &file) {
            Ok(()) => {
                removed_entries = removed_entries.saturating_add(1);
                freed_bytes = freed_bytes.saturating_add(bytes);
            }
            Err(_) => failed_entries = failed_entries.saturating_add(1),
        }
    };
    Ok(ReplayCacheCleanup {
        removed_entries,
        freed_bytes,
        failed_entries,
        scan_complete,
        completed_at: Utc::now(),
    })
}

pub(super) fn prune(directory: &Dir, protected: &OsStr) -> Result<(), DomainError> {
    let (mut entries, _) = scan_entries(directory)?;
    entries.sort_by_key(|entry| entry.modified);
    let mut total_bytes = entries
        .iter()
        .fold(0_u64, |total, entry| total.saturating_add(entry.bytes));
    let mut remaining = entries.len();
    for oldest in entries {
        if remaining <= MAXIMUM_CACHE_ENTRIES && total_bytes <= MAXIMUM_CACHE_BYTES {
            break;
        }
        if oldest.name == protected {
            continue;
        }
        let (file, _) = open_verified_plain_file(directory, &oldest.name)
            .map_err(|error| cache_io_error("open prune candidate", &error))?;
        remove_verified_file(directory, &oldest.name, &file)
            .map_err(|error| cache_io_error("remove prune candidate", &error))?;
        total_bytes = total_bytes.saturating_sub(oldest.bytes);
        remaining -= 1;
    }
    Ok(())
}

fn scan_entries(directory: &Dir) -> Result<(Vec<CacheEntry>, bool), DomainError> {
    let mut directory_entries = directory
        .entries()
        .map_err(|error| cache_io_error("list", &error))?;
    let mut entries = Vec::new();
    let mut scanned = 0_usize;
    while scanned < MAXIMUM_SCAN_ENTRIES {
        let Some(entry) = directory_entries.next() else {
            return Ok((entries, true));
        };
        let entry = entry.map_err(|error| cache_io_error("read directory entry", &error))?;
        scanned += 1;
        let name = entry.file_name();
        if !is_managed_cache_name(&name.to_string_lossy()) {
            continue;
        }
        let metadata = match directory.symlink_metadata(&name) {
            Ok(metadata)
                if metadata.is_file()
                    && !metadata.is_symlink()
                    && !capability_metadata_is_reparse(&metadata) =>
            {
                metadata
            }
            Ok(_) => continue,
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            Err(error) => return Err(cache_io_error("inspect entry", &error)),
        };
        entries.push(CacheEntry {
            name,
            bytes: metadata.len(),
            modified: metadata
                .modified()
                .map_or(SystemTime::UNIX_EPOCH, cap_std::time::SystemTime::into_std),
        });
    }
    Ok((entries, directory_entries.next().is_none()))
}

fn is_managed_cache_name(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(key, extension)| {
        // Obsolete generated entries still count toward pruning and clearing.
        (extension.eq_ignore_ascii_case(CACHE_FILE_EXTENSION)
            || extension.eq_ignore_ascii_case(WIRE_CACHE_FILE_EXTENSION)
            || extension.eq_ignore_ascii_case("json"))
            && key.len() == 64
            && key.bytes().all(|byte| byte.is_ascii_hexdigit())
    })
}

fn is_managed_temporary_name(name: &str) -> bool {
    name.starts_with('.')
        && Path::new(name)
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("tmp"))
        && name.len() <= 128
}

pub(super) fn cache_io_error(action: &str, error: &std::io::Error) -> DomainError {
    DomainError::Internal(format!("replay cache I/O failed to {action}: {error}"))
}
