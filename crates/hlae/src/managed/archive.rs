use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::{BufReader, Cursor},
    path::{Component, Path, PathBuf},
};

use sha2::{Digest as _, Sha256};
use zip::ZipArchive;

use crate::{HlaeError, HlaeInstallation, installation_from_executable};

use super::{
    MANAGED_ARCHIVE_FILE, MAXIMUM_ENTRY_NAME_BYTES, ManagedHlaeRelease, archive_error, artifact_io,
    is_reparse_point, validate_release_archive,
};

pub(super) fn verify_release_directory(
    directory: &Path,
    release: &ManagedHlaeRelease,
) -> Result<HlaeInstallation, HlaeError> {
    let metadata = fs::symlink_metadata(directory)
        .map_err(|error| artifact_io("inspect managed HLAE release directory", &error))?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() || is_reparse_point(&metadata) {
        return Err(HlaeError::InvalidInstallation(
            "managed HLAE release must be a regular directory".to_owned(),
        ));
    }
    let archive_path = directory.join(MANAGED_ARCHIVE_FILE);
    let archive_metadata = fs::symlink_metadata(&archive_path)
        .map_err(|error| artifact_io("inspect managed HLAE source archive", &error))?;
    if !archive_metadata.is_file()
        || archive_metadata.file_type().is_symlink()
        || is_reparse_point(&archive_metadata)
        || archive_metadata.len() != release.archive_size
    {
        return Err(HlaeError::InvalidInstallation(
            "managed HLAE source archive is missing or has drifted".to_owned(),
        ));
    }
    let archive_bytes = fs::read(&archive_path)
        .map_err(|error| artifact_io("read managed HLAE source archive", &error))?;
    validate_release_archive(&archive_bytes, release)?;
    verify_extracted_files(&archive_bytes, directory)?;
    installation_from_executable(&directory.join("HLAE.exe"))
}

fn verify_extracted_files(archive_bytes: &[u8], directory: &Path) -> Result<(), HlaeError> {
    let mut archive = ZipArchive::new(Cursor::new(archive_bytes))
        .map_err(|error| archive_error("open cached managed HLAE archive", &error))?;
    let mut expected_files = BTreeSet::new();
    for index in 0..archive.len() {
        let mut entry = archive
            .by_index(index)
            .map_err(|error| archive_error("read cached managed HLAE entry", &error))?;
        let name = entry
            .name()
            .map_err(|error| archive_error("read cached managed HLAE entry name", &error))?;
        let relative = safe_archive_path(&name)?;
        if entry.is_dir() {
            continue;
        }
        let key = windows_path_key(&relative);
        if !expected_files.insert(key) {
            return Err(HlaeError::InvalidInstallation(
                "managed HLAE archive contains duplicate Windows paths".to_owned(),
            ));
        }
        let extracted = directory.join(&relative);
        let metadata = fs::symlink_metadata(&extracted)
            .map_err(|error| artifact_io("inspect managed HLAE artifact", &error))?;
        if !metadata.is_file()
            || metadata.file_type().is_symlink()
            || is_reparse_point(&metadata)
            || metadata.len() != entry.size()
        {
            return Err(HlaeError::InvalidInstallation(format!(
                "managed HLAE artifact {} is missing or has drifted",
                relative.display()
            )));
        }
        let actual_hash = hash_reader(
            BufReader::new(
                File::open(&extracted)
                    .map_err(|error| artifact_io("open managed HLAE artifact", &error))?,
            ),
            "hash managed HLAE artifact",
        )?;
        let expected_hash = hash_reader(&mut entry, "hash cached managed HLAE entry")?;
        if actual_hash != expected_hash {
            return Err(HlaeError::InvalidInstallation(format!(
                "managed HLAE artifact {} failed integrity verification",
                relative.display()
            )));
        }
    }

    let mut actual_files = BTreeSet::new();
    let mut pending = vec![directory.to_path_buf()];
    while let Some(parent) = pending.pop() {
        for entry in fs::read_dir(&parent)
            .map_err(|error| artifact_io("enumerate managed HLAE release", &error))?
        {
            let entry = entry.map_err(|error| artifact_io("read managed HLAE entry", &error))?;
            let path = entry.path();
            let metadata = fs::symlink_metadata(&path)
                .map_err(|error| artifact_io("inspect managed HLAE entry", &error))?;
            if metadata.file_type().is_symlink() || is_reparse_point(&metadata) {
                return Err(HlaeError::InvalidInstallation(
                    "managed HLAE release contains a link or reparse point".to_owned(),
                ));
            }
            if metadata.is_dir() {
                pending.push(path);
            } else if metadata.is_file() {
                let relative = path.strip_prefix(directory).map_err(|_| {
                    HlaeError::InvalidInstallation(
                        "managed HLAE artifact escaped its release directory".to_owned(),
                    )
                })?;
                let key = windows_path_key(relative);
                if key != MANAGED_ARCHIVE_FILE {
                    actual_files.insert(key);
                }
            } else {
                return Err(HlaeError::InvalidInstallation(
                    "managed HLAE release contains a non-regular entry".to_owned(),
                ));
            }
        }
    }
    if actual_files != expected_files {
        let missing = expected_files
            .difference(&actual_files)
            .take(3)
            .cloned()
            .collect::<Vec<_>>();
        let unexpected = actual_files
            .difference(&expected_files)
            .take(3)
            .cloned()
            .collect::<Vec<_>>();
        return Err(HlaeError::InvalidInstallation(format!(
            "managed HLAE release contains missing {missing:?} or unexpected {unexpected:?} files"
        )));
    }
    Ok(())
}

fn hash_reader(
    mut reader: impl std::io::Read,
    operation: &'static str,
) -> Result<[u8; 32], HlaeError> {
    let mut hasher = Sha256::new();
    let mut buffer = vec![0_u8; 64 * 1024];
    loop {
        let read = reader
            .read(&mut buffer)
            .map_err(|error| artifact_io(operation, &error))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hasher.finalize().into())
}

fn safe_archive_path(name: &str) -> Result<PathBuf, HlaeError> {
    if name.is_empty()
        || name.len() > MAXIMUM_ENTRY_NAME_BYTES
        || !name.is_ascii()
        || name.contains(['\\', ':'])
        || name.bytes().any(|byte| byte.is_ascii_control())
    {
        return Err(HlaeError::InvalidInstallation(
            "managed HLAE archive contains an unsafe entry name".to_owned(),
        ));
    }
    let path = Path::new(name);
    if path.is_absolute()
        || path
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err(HlaeError::InvalidInstallation(
            "managed HLAE archive contains a traversal path".to_owned(),
        ));
    }
    Ok(path.to_path_buf())
}

fn windows_path_key(path: &Path) -> String {
    path.to_string_lossy()
        .replace('\\', "/")
        .to_ascii_lowercase()
}
