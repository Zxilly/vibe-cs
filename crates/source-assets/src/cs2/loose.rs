use std::{
    fs::{self, File, OpenOptions},
    io::Read,
    path::{Path, PathBuf},
};

use same_file::Handle;

use crate::{Result, SourceAssetError};

use super::{
    Cs2AssetStore, RadarResourceDescriptor, RadarResourceKind, RadarResourceOrigin,
    radar::{checked_radar_aggregate_size, enforce_resource_size},
};

const MAX_MAP_NAME_LENGTH: usize = 128;

impl Cs2AssetStore {
    pub(super) fn locate_loose(
        &self,
        kind: RadarResourceKind,
        virtual_path: &str,
    ) -> Result<Option<RadarResourceDescriptor>> {
        let candidate = virtual_path
            .split('/')
            .fold(self.content_root.clone(), |path, component| {
                path.join(component)
            });
        let canonical = match fs::canonicalize(&candidate) {
            Ok(path) => path,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(SourceAssetError::io(&candidate, error)),
        };
        self.ensure_inside_content(&canonical)?;
        let metadata =
            fs::metadata(&canonical).map_err(|error| SourceAssetError::io(&canonical, error))?;
        if !metadata.is_file() {
            return Err(SourceAssetError::io(
                &canonical,
                std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "radar resource is not a regular file",
                ),
            ));
        }
        enforce_resource_size(metadata.len(), self.limits.max_entry_size)?;
        Ok(Some(RadarResourceDescriptor {
            kind,
            virtual_path: virtual_path.to_owned(),
            size: metadata.len(),
            crc32: None,
            origin: RadarResourceOrigin::LooseFile { path: canonical },
        }))
    }

    pub(super) fn read_loose_file(
        &self,
        path: &Path,
        consumed: u64,
        aggregate_limit: u64,
    ) -> Result<Vec<u8>> {
        let canonical =
            fs::canonicalize(path).map_err(|error| SourceAssetError::io(path, error))?;
        self.ensure_inside_content(&canonical)?;
        let file = open_loose_read_only(&canonical)
            .map_err(|error| SourceAssetError::io(&canonical, error))?;
        let mut opened_handle =
            Handle::from_file(file).map_err(|error| SourceAssetError::io(&canonical, error))?;
        let opened_metadata = opened_handle
            .as_file()
            .metadata()
            .map_err(|error| SourceAssetError::io(&canonical, error))?;
        if !opened_metadata.is_file() {
            return Err(changed_resource_error(&canonical));
        }
        let opened_path = fs::canonicalize(&canonical)
            .map_err(|error| SourceAssetError::io(&canonical, error))?;
        self.ensure_inside_content(&opened_path)?;
        let path_handle = Handle::from_path(&opened_path)
            .map_err(|error| SourceAssetError::io(&opened_path, error))?;
        if opened_path != canonical || opened_handle != path_handle {
            return Err(changed_resource_error(&canonical));
        }
        let length = opened_metadata.len();
        enforce_resource_size(length, self.limits.max_entry_size)?;
        checked_radar_aggregate_size(consumed, length, aggregate_limit)?;
        let remaining =
            aggregate_limit
                .checked_sub(consumed)
                .ok_or(SourceAssetError::ArithmeticOverflow(
                    "radar overview remaining budget",
                ))?;
        let bounded_length = self
            .limits
            .max_entry_size
            .min(remaining)
            .checked_add(1)
            .ok_or(SourceAssetError::ArithmeticOverflow("loose resource limit"))?;
        let mut bytes = Vec::new();
        opened_handle
            .as_file_mut()
            .take(bounded_length)
            .read_to_end(&mut bytes)
            .map_err(|error| SourceAssetError::io(&canonical, error))?;
        enforce_resource_size(
            u64::try_from(bytes.len()).unwrap_or(u64::MAX),
            self.limits.max_entry_size,
        )?;
        checked_radar_aggregate_size(
            consumed,
            u64::try_from(bytes.len()).unwrap_or(u64::MAX),
            aggregate_limit,
        )?;
        let final_metadata = opened_handle
            .as_file()
            .metadata()
            .map_err(|error| SourceAssetError::io(&canonical, error))?;
        let final_path = fs::canonicalize(&canonical)
            .map_err(|error| SourceAssetError::io(&canonical, error))?;
        self.ensure_inside_content(&final_path)?;
        let final_path_handle = Handle::from_path(&final_path)
            .map_err(|error| SourceAssetError::io(&final_path, error))?;
        if final_path != canonical
            || opened_handle != final_path_handle
            || final_metadata.len() != length
            || u64::try_from(bytes.len()).unwrap_or(u64::MAX) != length
        {
            return Err(changed_resource_error(&canonical));
        }
        Ok(bytes)
    }

    pub(super) fn ensure_inside_content(&self, path: &Path) -> Result<()> {
        if path == self.content_root || path.starts_with(&self.content_root) {
            return Ok(());
        }
        Err(SourceAssetError::ResourceOutsideContent(path.to_path_buf()))
    }
}

#[cfg(windows)]
fn open_loose_read_only(path: &Path) -> std::io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;

    // Allow other readers, but deny concurrent writers and replacement while this handle is open.
    const FILE_SHARE_READ: u32 = 0x0000_0001;
    OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(path)
}

#[cfg(not(windows))]
fn open_loose_read_only(path: &Path) -> std::io::Result<File> {
    OpenOptions::new().read(true).open(path)
}

fn changed_resource_error(path: &Path) -> SourceAssetError {
    SourceAssetError::io(
        path,
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "radar resource changed while it was being opened or read",
        ),
    )
}

pub(super) fn find_content_root(installation_root: &Path) -> Option<PathBuf> {
    [
        installation_root.join("game/csgo"),
        installation_root.join("csgo"),
        installation_root.to_path_buf(),
    ]
    .into_iter()
    .filter_map(|candidate| fs::canonicalize(candidate).ok())
    .filter(|candidate| candidate == installation_root || candidate.starts_with(installation_root))
    .find(|candidate| {
        candidate.join("pak01_dir.vpk").is_file() || candidate.join("resource/overviews").is_dir()
    })
}

pub(super) fn normalize_map_name(map_name: &str) -> Result<String> {
    if map_name.is_empty()
        || map_name.len() > MAX_MAP_NAME_LENGTH
        || !map_name.is_ascii()
        || !map_name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
    {
        return Err(SourceAssetError::InvalidMapName(map_name.to_owned()));
    }
    Ok(map_name.to_ascii_lowercase())
}
