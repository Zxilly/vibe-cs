//! Plain-file and atomic-publication helpers for managed cache directories.

use std::{
    fs::{self, File, Metadata},
    io::{self, ErrorKind},
    path::{Path, PathBuf},
};

use uuid::Uuid;
use vibe_cs_domain::DomainError;

pub(crate) fn initialize_cache_directory(root: &Path) -> Result<PathBuf, DomainError> {
    if !root.is_absolute() {
        return Err(DomainError::InvalidInput(
            "cache directory must be an absolute path".to_owned(),
        ));
    }
    fs::create_dir_all(root).map_err(|error| {
        DomainError::DependencyUnavailable(format!(
            "unable to create cache directory {}: {error}",
            root.display()
        ))
    })?;
    let metadata = fs::symlink_metadata(root).map_err(|error| {
        DomainError::DependencyUnavailable(format!(
            "unable to inspect cache directory {}: {error}",
            root.display()
        ))
    })?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() || metadata_is_reparse(&metadata) {
        return Err(DomainError::Conflict(
            "cache root must be a plain non-link directory".to_owned(),
        ));
    }
    dunce::canonicalize(root).map_err(|error| {
        DomainError::DependencyUnavailable(format!(
            "unable to resolve cache directory {}: {error}",
            root.display()
        ))
    })
}

pub(crate) fn open_verified_plain_file(
    directory: &Path,
    name: impl AsRef<Path>,
) -> io::Result<(File, Metadata)> {
    let path = directory.join(name.as_ref());
    let metadata = fs::symlink_metadata(&path)?;
    if !metadata.is_file() || metadata.file_type().is_symlink() || metadata_is_reparse(&metadata) {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            "cache entry is not a plain regular file",
        ));
    }
    let file = File::open(&path)?;
    let opened = file.metadata()?;
    if !opened.is_file() || opened.len() != metadata.len() {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            "cache entry changed while opening",
        ));
    }
    Ok((file, opened))
}

pub(crate) fn remove_verified_file(directory: &Path, name: impl AsRef<Path>) -> io::Result<()> {
    let path = directory.join(name.as_ref());
    let metadata = fs::symlink_metadata(&path)?;
    if !metadata.is_file() || metadata.file_type().is_symlink() || metadata_is_reparse(&metadata) {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            "refusing to remove non-plain cache entry",
        ));
    }
    match fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

pub(crate) fn write_atomic(
    directory: &Path,
    name: &str,
    key: &str,
    write: impl FnOnce(&mut File) -> Result<(), DomainError>,
) -> Result<u64, DomainError> {
    let prefix = &key[..key.len().min(16)];
    let temporary_name = format!(".{prefix}-{}.tmp", Uuid::new_v4().simple());
    let temporary_path = directory.join(&temporary_name);
    let destination = directory.join(name);
    let result = (|| -> Result<u64, DomainError> {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary_path)
            .map_err(|error| {
                DomainError::Internal(format!("unable to create temporary cache file: {error}"))
            })?;
        write(&mut file)?;
        file.sync_data().map_err(|error| {
            DomainError::Internal(format!("unable to flush temporary cache file: {error}"))
        })?;
        let bytes = file
            .metadata()
            .map_err(|error| {
                DomainError::Internal(format!("unable to inspect temporary cache file: {error}"))
            })?
            .len();
        drop(file);
        if let Ok(existing) = fs::symlink_metadata(&destination)
            && (!existing.is_file()
                || existing.file_type().is_symlink()
                || metadata_is_reparse(&existing))
        {
            return Err(DomainError::Conflict(
                "cache destination is not a plain file".to_owned(),
            ));
        }
        fs::rename(&temporary_path, &destination).map_err(|error| {
            DomainError::Internal(format!("unable to publish cache entry: {error}"))
        })?;
        Ok(bytes)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary_path);
    }
    result
}

#[cfg(windows)]
pub(crate) fn metadata_is_reparse(metadata: &Metadata) -> bool {
    use std::os::windows::fs::MetadataExt as _;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
pub(crate) fn metadata_is_reparse(_metadata: &Metadata) -> bool {
    false
}
