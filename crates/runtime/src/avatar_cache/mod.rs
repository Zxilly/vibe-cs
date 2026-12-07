mod storage;
#[cfg(test)]
mod tests;

use std::{
    future::Future,
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::Arc,
    time::SystemTime,
};

use chrono::{DateTime, Utc};
use tokio::sync::Mutex;
use vibe_cs_application::{AvatarCacheCleanup, AvatarCacheStatus, PlayerAvatar};
use vibe_cs_domain::DomainError;
use vibe_cs_integrations::{
    MAXIMUM_STEAM_AVATAR_BYTES, SteamAvatarImage, detect_steam_avatar_mime, is_steam_id,
};

use storage::{
    cache_io_error, entry_name, hex_digest, is_temporary_name, mime_extension, parse_entry_name,
    read_bounded, validate_image, write_atomic,
};

const MAXIMUM_AVATAR_CACHE_BYTES: u64 = 64 * 1024 * 1024;
const MAXIMUM_AVATAR_CACHE_ENTRIES: usize = 500;
const MAXIMUM_AVATAR_SCAN_ENTRIES: usize = 2_048;

#[derive(Debug, Clone)]
pub(crate) struct AvatarCache {
    root: PathBuf,
    gate: Arc<Mutex<()>>,
}

#[derive(Debug)]
struct AvatarEntry {
    path: PathBuf,
    steam_id: String,
    hash: String,
    extension: &'static str,
    bytes: u64,
    modified: SystemTime,
}

impl AvatarCache {
    pub(crate) fn new(root: PathBuf) -> Self {
        Self {
            root,
            gate: Arc::new(Mutex::new(())),
        }
    }

    pub(crate) async fn resolve<F, Fut>(
        &self,
        steam_id: &str,
        fetch: F,
    ) -> Result<PlayerAvatar, DomainError>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<SteamAvatarImage, DomainError>>,
    {
        if !is_steam_id(steam_id) {
            return Err(DomainError::InvalidInput(
                "Steam ID must contain exactly 17 digits".to_owned(),
            ));
        }
        let _guard = self.gate.lock().await;
        tokio::fs::create_dir_all(&self.root)
            .await
            .map_err(|error| cache_io_error(&error))?;
        if let Some(avatar) = self.load(steam_id).await? {
            return Ok(avatar);
        }

        let image = fetch().await?;
        validate_image(&image)?;
        let hash = hex_digest(&image.bytes);
        let extension = mime_extension(image.mime_type).ok_or_else(|| {
            DomainError::InvalidInput("Steam avatar MIME type is unsupported".to_owned())
        })?;
        let destination = self.root.join(entry_name(steam_id, &hash, extension));
        write_atomic(&self.root, &destination, steam_id, &image.bytes).await?;
        self.remove_older_for_player(steam_id, &destination).await?;
        self.prune(&destination).await?;
        Ok(PlayerAvatar {
            bytes: image.bytes,
            content_type: image.mime_type.to_owned(),
            etag: format!("\"sha256-{hash}\""),
            last_modified: Utc::now(),
            cached: false,
        })
    }

    pub(crate) async fn status(&self) -> Result<AvatarCacheStatus, DomainError> {
        let _guard = self.gate.lock().await;
        let (entries, scan_complete) = self.scan_entries().await?;
        Ok(AvatarCacheStatus {
            entries: u64::try_from(entries.len()).unwrap_or(u64::MAX),
            bytes: entries
                .iter()
                .fold(0_u64, |total, entry| total.saturating_add(entry.bytes)),
            maximum_entries: u64::try_from(MAXIMUM_AVATAR_CACHE_ENTRIES).unwrap_or(u64::MAX),
            maximum_bytes: MAXIMUM_AVATAR_CACHE_BYTES,
            scan_complete,
            checked_at: Utc::now(),
        })
    }

    pub(crate) async fn clear(&self) -> Result<AvatarCacheCleanup, DomainError> {
        let _guard = self.gate.lock().await;
        let mut directory = match tokio::fs::read_dir(&self.root).await {
            Ok(directory) => directory,
            Err(error) if error.kind() == ErrorKind::NotFound => {
                return Ok(AvatarCacheCleanup {
                    removed_entries: 0,
                    freed_bytes: 0,
                    failed_entries: 0,
                    scan_complete: true,
                    completed_at: Utc::now(),
                });
            }
            Err(error) => return Err(cache_io_error(&error)),
        };
        let mut removed_entries = 0_u64;
        let mut freed_bytes = 0_u64;
        let mut failed_entries = 0_u64;
        let mut scanned = 0_usize;
        let scan_complete = loop {
            if scanned >= MAXIMUM_AVATAR_SCAN_ENTRIES {
                break directory
                    .next_entry()
                    .await
                    .map_err(|error| cache_io_error(&error))?
                    .is_none();
            }
            let Some(entry) = directory
                .next_entry()
                .await
                .map_err(|error| cache_io_error(&error))?
            else {
                break true;
            };
            scanned += 1;
            let file_name = entry.file_name().to_string_lossy().into_owned();
            if parse_entry_name(&file_name).is_none() && !is_temporary_name(&file_name) {
                continue;
            }
            let Ok(metadata) = tokio::fs::symlink_metadata(entry.path()).await else {
                failed_entries = failed_entries.saturating_add(1);
                continue;
            };
            match tokio::fs::remove_file(entry.path()).await {
                Ok(()) => {
                    removed_entries = removed_entries.saturating_add(1);
                    freed_bytes = freed_bytes.saturating_add(metadata.len());
                }
                Err(_) => failed_entries = failed_entries.saturating_add(1),
            }
        };
        Ok(AvatarCacheCleanup {
            removed_entries,
            freed_bytes,
            failed_entries,
            scan_complete,
            completed_at: Utc::now(),
        })
    }

    async fn load(&self, steam_id: &str) -> Result<Option<PlayerAvatar>, DomainError> {
        let (mut entries, _) = self.scan_entries().await?;
        entries.retain(|entry| entry.steam_id == steam_id);
        entries.sort_by_key(|entry| std::cmp::Reverse(entry.modified));
        for entry in entries {
            let valid_metadata =
                tokio::fs::symlink_metadata(&entry.path)
                    .await
                    .is_ok_and(|metadata| {
                        metadata.is_file()
                            && !metadata.file_type().is_symlink()
                            && metadata.len()
                                <= u64::try_from(MAXIMUM_STEAM_AVATAR_BYTES).unwrap_or(u64::MAX)
                    });
            let bytes = if valid_metadata {
                read_bounded(&entry.path).await.ok()
            } else {
                None
            };
            if let Some(bytes) = bytes {
                let mime_type = detect_steam_avatar_mime(&bytes);
                let hash = hex_digest(&bytes);
                if mime_type.and_then(mime_extension) == Some(entry.extension) && hash == entry.hash
                {
                    return Ok(Some(PlayerAvatar {
                        bytes,
                        content_type: mime_type.unwrap_or_default().to_owned(),
                        etag: format!("\"sha256-{hash}\""),
                        last_modified: DateTime::<Utc>::from(entry.modified),
                        cached: true,
                    }));
                }
            }
            tokio::fs::remove_file(&entry.path)
                .await
                .map_err(|error| cache_io_error(&error))?;
        }
        Ok(None)
    }

    async fn remove_older_for_player(
        &self,
        steam_id: &str,
        keep: &Path,
    ) -> Result<(), DomainError> {
        let (entries, _) = self.scan_entries().await?;
        for entry in entries
            .into_iter()
            .filter(|entry| entry.steam_id == steam_id && entry.path != keep)
        {
            tokio::fs::remove_file(entry.path)
                .await
                .map_err(|error| cache_io_error(&error))?;
        }
        Ok(())
    }

    async fn prune(&self, protected: &Path) -> Result<(), DomainError> {
        let (mut entries, _) = self.scan_entries().await?;
        entries.sort_by_key(|entry| entry.modified);
        let mut total_bytes = entries
            .iter()
            .fold(0_u64, |total, entry| total.saturating_add(entry.bytes));
        while entries.len() > MAXIMUM_AVATAR_CACHE_ENTRIES
            || total_bytes > MAXIMUM_AVATAR_CACHE_BYTES
        {
            let Some(index) = entries.iter().position(|entry| entry.path != protected) else {
                break;
            };
            let oldest = entries.remove(index);
            tokio::fs::remove_file(oldest.path)
                .await
                .map_err(|error| cache_io_error(&error))?;
            total_bytes = total_bytes.saturating_sub(oldest.bytes);
        }
        Ok(())
    }

    async fn scan_entries(&self) -> Result<(Vec<AvatarEntry>, bool), DomainError> {
        let mut directory = match tokio::fs::read_dir(&self.root).await {
            Ok(directory) => directory,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok((Vec::new(), true)),
            Err(error) => return Err(cache_io_error(&error)),
        };
        let mut entries = Vec::new();
        let mut scanned = 0_usize;
        while scanned < MAXIMUM_AVATAR_SCAN_ENTRIES {
            let Some(entry) = directory
                .next_entry()
                .await
                .map_err(|error| cache_io_error(&error))?
            else {
                return Ok((entries, true));
            };
            scanned += 1;
            let file_name = entry.file_name().to_string_lossy().into_owned();
            let Some((steam_id, hash, extension)) = parse_entry_name(&file_name) else {
                continue;
            };
            let metadata = match tokio::fs::symlink_metadata(entry.path()).await {
                Ok(metadata) if metadata.is_file() && !metadata.file_type().is_symlink() => {
                    metadata
                }
                Ok(_) => continue,
                Err(error) if error.kind() == ErrorKind::NotFound => continue,
                Err(error) => return Err(cache_io_error(&error)),
            };
            entries.push(AvatarEntry {
                path: entry.path(),
                steam_id,
                hash,
                extension,
                bytes: metadata.len(),
                modified: metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH),
            });
        }
        Ok((
            entries,
            directory
                .next_entry()
                .await
                .map_err(|error| cache_io_error(&error))?
                .is_none(),
        ))
    }
}
