use std::{
    fs::{self, File as StdFile},
    io::{Read, Seek, SeekFrom, Write},
    path::Path,
};

use cap_std::{
    ambient_authority,
    fs::{Dir, File as CapabilityFile, OpenOptions as CapabilityOpenOptions},
};
use sha2::{Digest, Sha256};
use vibe_cs_demo::{SOURCE2_DEMO_MAGIC, ValidatedDemo};
use vibe_cs_domain::DomainError;

use super::playback_cache::playback_cache_io;

pub(super) fn validate_capability_plain_directory(
    parent: &Dir,
    name: impl AsRef<Path>,
) -> Result<(), DomainError> {
    let metadata = parent
        .symlink_metadata(name.as_ref())
        .map_err(|error| playback_cache_io("inspect playback cache directory", &error))?;
    if !metadata.is_dir() || metadata.is_symlink() || capability_metadata_is_reparse(&metadata) {
        return Err(DomainError::Conflict(
            "managed playback cache is not a plain directory".to_owned(),
        ));
    }
    Ok(())
}

pub(super) fn validate_capability_plain_file(
    directory: &Dir,
    name: impl AsRef<Path>,
) -> Result<(), DomainError> {
    let name = name.as_ref();
    let metadata = directory
        .symlink_metadata(name)
        .map_err(|error| playback_cache_io("inspect managed playback file", &error))?;
    if !metadata.is_file() || metadata.is_symlink() || capability_metadata_is_reparse(&metadata) {
        return Err(DomainError::Conflict(format!(
            "managed playback cache entry {} is not a plain file",
            name.display()
        )));
    }
    Ok(())
}

pub(super) fn validate_ambient_plain_directory(
    path: &Path,
    metadata: &fs::Metadata,
) -> Result<(), DomainError> {
    if !metadata.is_dir()
        || metadata.file_type().is_symlink()
        || ambient_metadata_is_reparse(metadata)
    {
        return Err(DomainError::Conflict(format!(
            "managed playback path {} is not a plain directory",
            path.display()
        )));
    }
    Ok(())
}

fn validate_ambient_plain_file(path: &Path, metadata: &fs::Metadata) -> Result<(), DomainError> {
    if !metadata.is_file()
        || metadata.file_type().is_symlink()
        || ambient_metadata_is_reparse(metadata)
    {
        return Err(DomainError::Conflict(format!(
            "managed playback path {} is not a plain file",
            path.display()
        )));
    }
    Ok(())
}

pub(super) fn ensure_capability_directory_matches_ambient(
    directory: &Dir,
    path: &Path,
    message: &str,
) -> Result<(), DomainError> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| playback_cache_io("inspect ambient playback directory", &error))?;
    validate_ambient_plain_directory(path, &metadata)?;
    let ambient = Dir::open_ambient_dir(path, ambient_authority())
        .map_err(|error| playback_cache_io("open ambient playback directory", &error))?;
    if !capability_directories_are_same(directory, &ambient)? {
        return Err(DomainError::Conflict(message.to_owned()));
    }
    Ok(())
}

fn capability_directories_are_same(first: &Dir, second: &Dir) -> Result<bool, DomainError> {
    let first = same_file::Handle::from_file(
        first
            .try_clone()
            .map_err(|error| playback_cache_io("clone first directory capability", &error))?
            .into_std_file(),
    )
    .map_err(|error| playback_cache_io("identify first directory capability", &error))?;
    let second = same_file::Handle::from_file(
        second
            .try_clone()
            .map_err(|error| playback_cache_io("clone second directory capability", &error))?
            .into_std_file(),
    )
    .map_err(|error| playback_cache_io("identify second directory capability", &error))?;
    Ok(first == second)
}

pub(super) fn capability_file_matches_name(
    directory: &Dir,
    name: impl AsRef<Path>,
    file: &CapabilityFile,
) -> Result<bool, DomainError> {
    let name = name.as_ref();
    validate_capability_plain_file(directory, name)?;
    let named = directory
        .open(name)
        .map_err(|error| playback_cache_io("open managed playback identity", &error))?;
    validate_capability_plain_file(directory, name)?;
    let open_handle = same_file::Handle::from_file(
        file.try_clone()
            .map_err(|error| playback_cache_io("clone managed playback handle", &error))?
            .into_std(),
    )
    .map_err(|error| playback_cache_io("identify managed playback handle", &error))?;
    let named_handle = same_file::Handle::from_file(named.into_std())
        .map_err(|error| playback_cache_io("identify managed playback name", &error))?;
    Ok(open_handle == named_handle)
}

pub(super) fn verify_managed_playback_mapping(
    directory: &Dir,
    file: &CapabilityFile,
    path: &Path,
) -> Result<(), DomainError> {
    let parent = path.parent().ok_or_else(|| {
        DomainError::Internal("managed playback path has no parent directory".to_owned())
    })?;
    ensure_capability_directory_matches_ambient(
        directory,
        parent,
        "managed playback cache path changed before launch",
    )?;
    let name = path.file_name().ok_or_else(|| {
        DomainError::Internal("managed playback path has no file name".to_owned())
    })?;
    if !capability_file_matches_name(directory, name, file)? {
        return Err(DomainError::Conflict(
            "managed playback cache file changed before launch".to_owned(),
        ));
    }
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| playback_cache_io("inspect ambient managed playback file", &error))?;
    validate_ambient_plain_file(path, &metadata)?;
    let ambient = StdFile::open(path)
        .map_err(|error| playback_cache_io("open ambient managed playback file", &error))?;
    let open_handle = same_file::Handle::from_file(
        file.try_clone()
            .map_err(|error| playback_cache_io("clone playback launch guard", &error))?
            .into_std(),
    )
    .map_err(|error| playback_cache_io("identify playback launch guard", &error))?;
    let ambient_handle = same_file::Handle::from_file(ambient)
        .map_err(|error| playback_cache_io("identify ambient playback file", &error))?;
    if open_handle != ambient_handle {
        return Err(DomainError::Conflict(
            "managed playback path no longer identifies the published file".to_owned(),
        ));
    }
    Ok(())
}

pub(super) fn copy_playback_snapshot(
    source: &Path,
    directory: &Dir,
    temporary_name: &std::ffi::OsStr,
    validated: &ValidatedDemo,
) -> Result<CapabilityFile, DomainError> {
    let source_file =
        StdFile::open(source).map_err(|error| playback_cache_io("open source demo", &error))?;
    let source_metadata = source_file
        .metadata()
        .map_err(|error| playback_cache_io("inspect source demo", &error))?;
    if !source_metadata.is_file() || source_metadata.len() != validated.size {
        return Err(DomainError::Conflict(
            "demo changed after preflight; run preflight again".to_owned(),
        ));
    }
    let mut reader = source_file.take(validated.size.saturating_add(1));
    let mut options = CapabilityOpenOptions::new();
    options.read(true).write(true).create_new(true);
    configure_exclusive_managed_file_options(&mut options);
    let mut writer = directory
        .open_with(temporary_name, &options)
        .map_err(|error| playback_cache_io("create playback snapshot staging file", &error))?;
    let copied = std::io::copy(&mut reader, &mut writer)
        .map_err(|error| playback_cache_io("copy demo into playback cache", &error))?;
    if copied != validated.size {
        return Err(DomainError::Conflict(
            "demo changed while the playback snapshot was copied".to_owned(),
        ));
    }
    writer
        .flush()
        .map_err(|error| playback_cache_io("flush playback snapshot", &error))?;
    writer
        .sync_all()
        .map_err(|error| playback_cache_io("persist playback snapshot", &error))?;
    if !validate_opened_managed_playback(&mut writer, validated)? {
        return Err(DomainError::Conflict(
            "demo changed after preflight; the playback snapshot was rejected".to_owned(),
        ));
    }
    Ok(writer)
}

pub(super) fn open_and_validate_managed_playback(
    directory: &Dir,
    name: impl AsRef<Path>,
    expected: &ValidatedDemo,
) -> Result<Option<CapabilityFile>, DomainError> {
    let name = name.as_ref();
    validate_capability_plain_file(directory, name)?;
    let mut options = CapabilityOpenOptions::new();
    options.read(true);
    configure_exclusive_managed_file_options(&mut options);
    let mut file = directory
        .open_with(name, &options)
        .map_err(|error| playback_cache_io("open managed playback demo", &error))?;
    let metadata = file
        .metadata()
        .map_err(|error| playback_cache_io("inspect opened managed playback demo", &error))?;
    if !metadata.is_file() || capability_metadata_is_reparse(&metadata) {
        return Err(DomainError::Conflict(
            "managed playback cache contains a non-regular demo".to_owned(),
        ));
    }
    if !capability_file_matches_name(directory, name, &file)? {
        return Err(DomainError::Conflict(
            "managed playback cache entry changed while it was opened".to_owned(),
        ));
    }
    let valid = validate_opened_managed_playback(&mut file, expected)?;
    if !capability_file_matches_name(directory, name, &file)? {
        return Err(DomainError::Conflict(
            "managed playback cache entry changed while it was validated".to_owned(),
        ));
    }
    Ok(valid.then_some(file))
}

fn validate_opened_managed_playback(
    file: &mut CapabilityFile,
    expected: &ValidatedDemo,
) -> Result<bool, DomainError> {
    let initial = file
        .metadata()
        .map_err(|error| playback_cache_io("inspect managed playback demo", &error))?;
    if !initial.is_file()
        || capability_metadata_is_reparse(&initial)
        || initial.len() != expected.size
    {
        return Ok(false);
    }
    let initial_modified = initial.modified().ok();
    file.seek(SeekFrom::Start(0))
        .map_err(|error| playback_cache_io("rewind managed playback demo", &error))?;
    let mut hasher = Sha256::new();
    let mut magic = [0_u8; 8];
    file.read_exact(&mut magic)
        .map_err(|error| playback_cache_io("read managed playback header", &error))?;
    if &magic != SOURCE2_DEMO_MAGIC {
        return Ok(false);
    }
    hasher.update(magic);
    let mut buffer = vec![0_u8; 64 * 1024];
    let mut total = u64::try_from(magic.len()).unwrap_or(u64::MAX);
    let maximum = expected.size.saturating_add(1);
    loop {
        let remaining = maximum.saturating_sub(total);
        if remaining == 0 {
            break;
        }
        let limit = usize::try_from(remaining)
            .unwrap_or(usize::MAX)
            .min(buffer.len());
        let count = file
            .read(&mut buffer[..limit])
            .map_err(|error| playback_cache_io("hash managed playback demo", &error))?;
        if count == 0 {
            break;
        }
        total = total
            .checked_add(u64::try_from(count).unwrap_or(u64::MAX))
            .ok_or_else(|| {
                DomainError::Internal(
                    "managed playback byte count overflowed while hashing".to_owned(),
                )
            })?;
        hasher.update(&buffer[..count]);
    }
    let final_metadata = file
        .metadata()
        .map_err(|error| playback_cache_io("reinspect managed playback demo", &error))?;
    let modified_changed = initial_modified
        .zip(final_metadata.modified().ok())
        .is_some_and(|(before, after)| before != after);
    file.seek(SeekFrom::Start(0))
        .map_err(|error| playback_cache_io("reset managed playback demo", &error))?;
    Ok(total == expected.size
        && final_metadata.len() == expected.size
        && !modified_changed
        && hex::encode(hasher.finalize()).eq_ignore_ascii_case(&expected.sha256))
}

#[cfg(windows)]
fn configure_exclusive_managed_file_options(options: &mut CapabilityOpenOptions) {
    use cap_std::fs::OpenOptionsExt as _;

    const FILE_SHARE_READ: u32 = 0x0000_0001;
    options.share_mode(FILE_SHARE_READ);
}

#[cfg(not(windows))]
fn configure_exclusive_managed_file_options(_options: &mut CapabilityOpenOptions) {}

#[cfg(windows)]
pub(super) fn capability_metadata_is_reparse(metadata: &cap_std::fs::Metadata) -> bool {
    use cap_std::fs::MetadataExt as _;

    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
pub(super) fn capability_metadata_is_reparse(_metadata: &cap_std::fs::Metadata) -> bool {
    false
}

#[cfg(windows)]
fn ambient_metadata_is_reparse(metadata: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt as _;

    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
fn ambient_metadata_is_reparse(_metadata: &fs::Metadata) -> bool {
    false
}
