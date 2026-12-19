use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    time::SystemTime,
};

use uuid::Uuid;
use vibe_cs_demo::ValidatedDemo;
use vibe_cs_domain::DomainError;

use crate::cache_directory::metadata_is_reparse;

const PLAYBACK_CACHE_DIRECTORY: &str = "playback-cache";
const MAXIMUM_PLAYBACK_CACHE_ENTRIES: usize = 8;
const MAXIMUM_PLAYBACK_CACHE_BYTES: u64 = 8 * 1024 * 1024 * 1024;

pub(super) async fn stage_managed_playback(
    data_dir: &Path,
    validated: &ValidatedDemo,
) -> Result<PathBuf, DomainError> {
    if !data_dir.is_absolute() {
        return Err(DomainError::InvalidInput(
            "playback data directory must be an absolute path".to_owned(),
        ));
    }
    let cache_dir = data_dir.join(PLAYBACK_CACHE_DIRECTORY);
    tokio::fs::create_dir_all(&cache_dir)
        .await
        .map_err(|error| {
            DomainError::DependencyUnavailable(format!(
                "unable to create playback cache directory {}: {error}",
                cache_dir.display()
            ))
        })?;
    let cache_meta = tokio::fs::symlink_metadata(&cache_dir)
        .await
        .map_err(|error| {
            DomainError::DependencyUnavailable(format!(
                "unable to inspect playback cache directory {}: {error}",
                cache_dir.display()
            ))
        })?;
    if !cache_meta.is_dir()
        || cache_meta.file_type().is_symlink()
        || metadata_is_reparse(&cache_meta)
    {
        return Err(DomainError::Conflict(
            "playback cache directory must be a plain non-link directory".to_owned(),
        ));
    }

    let file_name = format!("{}.dem", validated.sha256.to_ascii_lowercase());
    let destination = cache_dir.join(&file_name);
    if let Ok(existing) = tokio::fs::symlink_metadata(&destination).await
        && existing.is_file()
        && !existing.file_type().is_symlink()
        && !metadata_is_reparse(&existing)
        && existing.len() == validated.size
    {
        return Ok(destination);
    }

    let temp_path = cache_dir.join(format!(
        ".{}-{}.tmp",
        &validated.sha256[..16],
        Uuid::new_v4().simple()
    ));
    let copied = tokio::fs::copy(&validated.path, &temp_path).await;
    let copied_bytes = match copied {
        Ok(bytes) => bytes,
        Err(error) => {
            let _ = tokio::fs::remove_file(&temp_path).await;
            return Err(DomainError::DependencyUnavailable(format!(
                "unable to stage managed playback copy: {error}"
            )));
        }
    };
    if copied_bytes != validated.size {
        let _ = tokio::fs::remove_file(&temp_path).await;
        return Err(DomainError::Conflict(
            "demo size changed while staging playback copy".to_owned(),
        ));
    }
    if let Err(error) = tokio::fs::rename(&temp_path, &destination).await {
        let _ = tokio::fs::remove_file(&temp_path).await;
        return Err(DomainError::Internal(format!(
            "unable to publish managed playback copy: {error}"
        )));
    }

    let prune_dir = cache_dir.clone();
    let protected = OsString::from(&file_name);
    let _ = tokio::task::spawn_blocking(move || prune_playback_cache(&prune_dir, &protected)).await;
    Ok(destination)
}

fn prune_playback_cache(cache_dir: &Path, protected: &OsString) {
    let Ok(read_dir) = std::fs::read_dir(cache_dir) else {
        return;
    };
    let mut entries = Vec::<(OsString, u64, SystemTime)>::new();
    for entry in read_dir.take(256).flatten() {
        let name = entry.file_name();
        let Some(text) = name.to_str() else {
            continue;
        };
        let path = Path::new(text);
        if text.starts_with('.')
            && path
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("tmp"))
        {
            let _ = std::fs::remove_file(entry.path());
            continue;
        }
        if !path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("dem"))
        {
            continue;
        }
        let Ok(meta) = std::fs::symlink_metadata(entry.path()) else {
            continue;
        };
        if meta.is_file() && !meta.file_type().is_symlink() && !metadata_is_reparse(&meta) {
            entries.push((
                name,
                meta.len(),
                meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
            ));
        }
    }
    entries.sort_by_key(|entry| entry.2);
    let mut total_bytes: u64 = entries.iter().map(|entry| entry.1).sum();
    let mut remaining = entries.len();
    for (name, bytes, _) in entries {
        if remaining <= MAXIMUM_PLAYBACK_CACHE_ENTRIES
            && total_bytes <= MAXIMUM_PLAYBACK_CACHE_BYTES
        {
            break;
        }
        if &name == protected {
            continue;
        }
        if std::fs::remove_file(cache_dir.join(&name)).is_ok() {
            total_bytes = total_bytes.saturating_sub(bytes);
            remaining -= 1;
        }
    }
}
