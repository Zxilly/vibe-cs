//! Generated collision geometry cache (`<cache root>/<map>/<sha256 key>.vmap`)
//! used by camera planning.

use std::{
    ffi::OsStr,
    fs,
    io::{ErrorKind, Read, Write as _},
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

use cap_std::fs::Dir;
use sha2::{Digest, Sha256};
use vibe_cs_application::MapGeometryCacheSummary;
use vibe_cs_domain::DomainError;

use crate::cache_directory::{
    capability_metadata_is_reparse, ensure_cache_directory_mapping, initialize_cache_directory,
    open_verified_plain_file, remove_verified_file, write_atomic,
};

#[derive(Debug)]
pub(super) struct ArtifactKind {
    pub extension: &'static str,
    /// Larger files are not this application's output and are regenerated.
    pub max_bytes: u64,
    /// A subject holds one artifact of this kind, so publishing one retires the
    /// others. Otherwise each key is its own artifact and stays until cleared.
    pub one_per_subject: bool,
}

/// Collision geometry for camera diagnostics.
pub(super) const GEOMETRY: ArtifactKind = ArtifactKind {
    extension: "vmap",
    max_bytes: 128 * 1024 * 1024,
    one_per_subject: true,
};

const KINDS: [&ArtifactKind; 1] = [&GEOMETRY];

fn io_error(context: &str, error: impl std::fmt::Display) -> DomainError {
    DomainError::DependencyUnavailable(format!("{context}: {error}"))
}

/// Add one source package to a cache key: replacing or updating it changes the key.
pub(super) fn hash_package(hash: &mut Sha256, path: &Path) -> Result<(), DomainError> {
    let metadata =
        fs::metadata(path).map_err(|error| io_error("read map package metadata", error))?;
    if !metadata.is_file() {
        return Err(DomainError::InvalidInput(
            "map package is not a regular file".to_owned(),
        ));
    }
    let modified = metadata
        .modified()
        .map_err(|error| io_error("read map package modification time", error))?
        .duration_since(UNIX_EPOCH)
        .map_err(|error| io_error("map package modification time", error))?;
    hash.update(path.to_string_lossy().as_bytes());
    hash.update(metadata.len().to_le_bytes());
    hash.update(modified.as_nanos().to_le_bytes());
    Ok(())
}

/// Where the artifact of one kind, subject and source fingerprint lives.
#[derive(Debug)]
pub(super) struct CacheEntry {
    kind: &'static ArtifactKind,
    pub key: String,
    pub dir: PathBuf,
    pub path: PathBuf,
    directory: Dir,
}

impl CacheEntry {
    /// `subject` must already be validated, as a map's package name or a fixed
    /// name: it becomes a directory below `root`.
    pub(super) fn open(
        root: &Path,
        subject: &str,
        kind: &'static ArtifactKind,
        key: String,
    ) -> Result<Self, DomainError> {
        let (root, root_directory) = initialize_cache_directory(root)?;
        match root_directory.create_dir(subject) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(error) => return Err(io_error("create map cache directory", error)),
        }
        let metadata = root_directory
            .symlink_metadata(subject)
            .map_err(|error| io_error("inspect map cache directory", error))?;
        if !metadata.is_dir() || metadata.is_symlink() || capability_metadata_is_reparse(&metadata)
        {
            return Err(DomainError::Conflict(
                "map cache is not a plain directory".to_owned(),
            ));
        }
        let directory = root_directory
            .open_dir(subject)
            .map_err(|error| io_error("open map cache directory", error))?;
        let dir = root.join(subject);
        ensure_cache_directory_mapping(&directory, &dir)?;
        let path = dir.join(format!("{key}.{}", kind.extension));
        Ok(Self {
            kind,
            key,
            dir,
            path,
            directory,
        })
    }

    /// The published artifact, unless it is absent, oversized or fails `valid`.
    pub(super) fn read(
        &self,
        valid: impl FnOnce(&[u8]) -> bool,
    ) -> Result<Option<Vec<u8>>, DomainError> {
        ensure_cache_directory_mapping(&self.directory, &self.dir)?;
        let (mut file, metadata) = match open_verified_plain_file(&self.directory, self.name()) {
            Ok(opened) => opened,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(io_error("read map cache", error)),
        };
        let max_bytes = self.kind.max_bytes;
        if metadata.len() > max_bytes {
            return Ok(None);
        }
        let mut bytes = Vec::with_capacity(usize::try_from(metadata.len()).unwrap_or(0));
        Read::by_ref(&mut file)
            .take(max_bytes + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| io_error("read map cache", error))?;
        if bytes.len() as u64 > max_bytes || !valid(&bytes) {
            return Ok(None);
        }
        Ok(Some(bytes))
    }

    /// Publish atomically, then retire the subject's older artifacts of the
    /// same kind when it has [one](ArtifactKind::one_per_subject).
    pub(super) fn publish(&self, bytes: &[u8]) -> Result<(), DomainError> {
        ensure_cache_directory_mapping(&self.directory, &self.dir)?;
        write_atomic(
            &self.directory,
            &format!("{}.{}", self.key, self.kind.extension),
            &self.key,
            |file| {
                file.write_all(bytes)
                    .map_err(|error| io_error("write map cache", error))
            },
        )?;
        if !self.kind.one_per_subject {
            return Ok(());
        }
        if let Ok(entries) = self.directory.entries() {
            for entry in entries.take(256).flatten() {
                let name = entry.file_name();
                if name != self.name()
                    && managed_name(&name, self.kind)
                    && let Ok((file, _)) = open_verified_plain_file(&self.directory, &name)
                    && let Err(error) = remove_verified_file(&self.directory, &name, &file)
                {
                    tracing::warn!(%error, ?name, "unable to retire obsolete map cache");
                }
            }
        }
        Ok(())
    }

    fn name(&self) -> &OsStr {
        self.path.file_name().expect("generated cache basename")
    }
}

fn managed_name(name: &OsStr, kind: &ArtifactKind) -> bool {
    name.to_str().is_some_and(|name| {
        name.len() == 65 + kind.extension.len()
            && Path::new(name)
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case(kind.extension))
            && name.as_bytes()[..64].iter().all(u8::is_ascii_hexdigit)
    })
}

/// Inspect or remove only generated `.vmap` files, without requiring a game installation.
pub(super) fn cache_contents(
    root: &Path,
    clear: bool,
) -> Result<MapGeometryCacheSummary, DomainError> {
    let (root, directory) = initialize_cache_directory(root)?;
    let mut summary = MapGeometryCacheSummary::default();
    for entry in directory
        .entries()
        .map_err(|error| io_error("list map cache", error))?
    {
        let entry = entry.map_err(|error| io_error("read map cache entry", error))?;
        let name = entry.file_name();
        let metadata = directory
            .symlink_metadata(&name)
            .map_err(|error| io_error("inspect map cache directory", error))?;
        if !metadata.is_dir() || metadata.is_symlink() || capability_metadata_is_reparse(&metadata)
        {
            continue;
        }
        let dir = directory
            .open_dir(&name)
            .map_err(|error| io_error("open map cache directory", error))?;
        ensure_cache_directory_mapping(&dir, &root.join(&name))?;
        for file in dir
            .entries()
            .map_err(|error| io_error("list map cache", error))?
        {
            let name = file
                .map_err(|error| io_error("read map cache entry", error))?
                .file_name();
            if !KINDS.iter().any(|kind| managed_name(&name, kind)) {
                continue;
            }
            let (file, metadata) = match open_verified_plain_file(&dir, &name) {
                Ok(opened) => opened,
                Err(error) if !clear || error.kind() == ErrorKind::NotFound => continue,
                Err(error) => return Err(io_error("inspect generated map cache", error)),
            };
            if clear {
                remove_verified_file(&dir, &name, &file)
                    .map_err(|error| io_error("clear generated map cache", error))?;
            } else {
                summary.files += 1;
                summary.bytes += metadata.len();
            }
        }
    }
    Ok(summary)
}
