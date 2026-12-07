use std::{collections::BTreeMap, path::Path};

use crate::{Result, SourceAssetError};

use super::{
    VPK_INLINE_ARCHIVE_INDEX, VPK_V2_HEADER_LENGTH, VpkArchiveLocation, VpkEntry, VpkLimits,
};

pub(super) fn parse_directory_tree(
    tree: &[u8],
    file_data_section_size: u32,
    limits: VpkLimits,
) -> Result<BTreeMap<String, VpkEntry>> {
    let mut cursor = TreeCursor::new(tree);
    let mut entries = BTreeMap::new();
    loop {
        let extension = cursor.read_cstring(limits.max_path_length)?.to_owned();
        if extension.is_empty() {
            break;
        }
        validate_leaf_fragment(&extension, "extension")?;
        loop {
            let directory = cursor.read_cstring(limits.max_path_length)?.to_owned();
            if directory.is_empty() {
                break;
            }
            loop {
                let filename = cursor.read_cstring(limits.max_path_length)?.to_owned();
                if filename.is_empty() {
                    break;
                }
                validate_leaf_fragment(&filename, "filename")?;
                let path = assemble_virtual_path(
                    &extension,
                    &directory,
                    &filename,
                    limits.max_path_length,
                )?;
                let crc32 = cursor.read_u32()?;
                let preload_length = usize::from(cursor.read_u16()?);
                let archive_index = cursor.read_u16()?;
                let offset = u64::from(cursor.read_u32()?);
                let data_length = u64::from(cursor.read_u32()?);
                let terminator = cursor.read_u16()?;
                if terminator != u16::MAX {
                    return Err(cursor.error("entry terminator is not 0xffff"));
                }
                let preload = cursor.read_bytes(preload_length)?.to_vec();
                let total_size = u64::try_from(preload_length)
                    .map_err(|_| SourceAssetError::ArithmeticOverflow("preload length"))?
                    .checked_add(data_length)
                    .ok_or(SourceAssetError::ArithmeticOverflow("entry size"))?;
                enforce_limit("VPK entry", total_size, limits.max_entry_size)?;

                let archive = if archive_index == VPK_INLINE_ARCHIVE_INDEX {
                    let end = offset
                        .checked_add(data_length)
                        .ok_or(SourceAssetError::ArithmeticOverflow("inline entry range"))?;
                    // Valve core packages use 0xffffffff for empty entries.
                    // No body is read when length is zero; the offset is unused.
                    if data_length > 0 && end > u64::from(file_data_section_size) {
                        return Err(SourceAssetError::EntryOutOfBounds { path });
                    }
                    VpkArchiveLocation::Inline
                } else {
                    if archive_index > limits.max_archive_index {
                        return Err(SourceAssetError::ArchiveIndexLimit {
                            index: archive_index,
                            limit: limits.max_archive_index,
                        });
                    }
                    VpkArchiveLocation::External(archive_index)
                };

                if entries.len() >= limits.max_entries {
                    return Err(SourceAssetError::LimitExceeded {
                        kind: "VPK entry count",
                        actual: u64::try_from(entries.len())
                            .unwrap_or(u64::MAX)
                            .saturating_add(1),
                        limit: u64::try_from(limits.max_entries).unwrap_or(u64::MAX),
                    });
                }
                let entry = VpkEntry {
                    path: path.clone(),
                    crc32,
                    archive,
                    offset,
                    data_length,
                    preload,
                };
                if entries.insert(path.clone(), entry).is_some() {
                    return Err(SourceAssetError::DuplicateEntry(path));
                }
            }
        }
    }
    if cursor.remaining() != 0 {
        return Err(cursor.error("bytes remain after the tree terminator"));
    }
    Ok(entries)
}

fn assemble_virtual_path(
    extension: &str,
    directory: &str,
    filename: &str,
    max_length: usize,
) -> Result<String> {
    let extension = placeholder_as_empty(extension);
    let directory = placeholder_as_empty(directory);
    let filename = placeholder_as_empty(filename);
    if filename.is_empty() && extension.is_empty() {
        return Err(SourceAssetError::UnsafeVirtualPath {
            path: String::new(),
            reason: "entry has neither a filename nor extension",
        });
    }
    let leaf = if extension.is_empty() {
        filename.to_owned()
    } else if filename.is_empty() {
        format!(".{extension}")
    } else {
        format!("{filename}.{extension}")
    };
    let path = if directory.is_empty() {
        leaf
    } else {
        format!("{directory}/{leaf}")
    };
    normalize_virtual_path(&path, max_length)
}

fn placeholder_as_empty(value: &str) -> &str {
    if value == " " { "" } else { value }
}

fn validate_leaf_fragment(value: &str, kind: &'static str) -> Result<()> {
    if value != " " && (value.contains('/') || value.contains('\\')) {
        return Err(SourceAssetError::UnsafeVirtualPath {
            path: value.to_owned(),
            reason: kind,
        });
    }
    Ok(())
}

pub(super) fn normalize_virtual_path(path: &str, max_length: usize) -> Result<String> {
    if path.is_empty() {
        return Err(SourceAssetError::UnsafeVirtualPath {
            path: path.to_owned(),
            reason: "path is empty",
        });
    }
    if path.len() > max_length {
        return Err(SourceAssetError::LimitExceeded {
            kind: "VPK path",
            actual: u64::try_from(path.len()).unwrap_or(u64::MAX),
            limit: u64::try_from(max_length).unwrap_or(u64::MAX),
        });
    }
    if !path.is_ascii() {
        return Err(SourceAssetError::UnsafeVirtualPath {
            path: path.to_owned(),
            reason: "path is not ASCII",
        });
    }
    if path.starts_with('/') || path.ends_with('/') || path.contains('\\') || path.contains(':') {
        return Err(SourceAssetError::UnsafeVirtualPath {
            path: path.to_owned(),
            reason: "path is absolute or contains a platform separator",
        });
    }
    for component in path.split('/') {
        if component.is_empty() || component == "." || component == ".." {
            return Err(SourceAssetError::UnsafeVirtualPath {
                path: path.to_owned(),
                reason: "path contains an empty or traversal component",
            });
        }
        if component.bytes().any(|byte| byte.is_ascii_control()) {
            return Err(SourceAssetError::UnsafeVirtualPath {
                path: path.to_owned(),
                reason: "path contains a control character",
            });
        }
    }
    Ok(path.to_ascii_lowercase())
}

pub(super) fn enforce_limit(kind: &'static str, actual: u64, limit: u64) -> Result<()> {
    if actual > limit {
        return Err(SourceAssetError::LimitExceeded {
            kind,
            actual,
            limit,
        });
    }
    Ok(())
}

pub(super) fn directory_archive_prefix(path: &Path) -> Result<String> {
    let filename = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| invalid_input(path, "VPK directory filename is not UTF-8"))?;
    filename
        .strip_suffix("_dir.vpk")
        .or_else(|| filename.strip_suffix(".vpk"))
        .filter(|prefix| !prefix.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| invalid_input(path, "VPK directory filename must end in .vpk"))
}

pub(super) fn invalid_input(path: &Path, message: &'static str) -> SourceAssetError {
    SourceAssetError::io(
        path,
        std::io::Error::new(std::io::ErrorKind::InvalidInput, message),
    )
}

pub(super) fn read_header_u32(header: &[u8; VPK_V2_HEADER_LENGTH], offset: usize) -> u32 {
    u32::from_le_bytes(
        header[offset..offset + 4]
            .try_into()
            .expect("fixed header range"),
    )
}

struct TreeCursor<'a> {
    bytes: &'a [u8],
    offset: usize,
}

impl<'a> TreeCursor<'a> {
    const fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, offset: 0 }
    }

    fn read_cstring(&mut self, max_length: usize) -> Result<&'a str> {
        let start = self.offset;
        let remaining = self
            .bytes
            .get(start..)
            .ok_or_else(|| self.error("string starts outside the tree"))?;
        let length = remaining
            .iter()
            .position(|byte| *byte == 0)
            .ok_or_else(|| self.error("unterminated string"))?;
        if length > max_length {
            return Err(SourceAssetError::LimitExceeded {
                kind: "VPK tree string",
                actual: u64::try_from(length).unwrap_or(u64::MAX),
                limit: u64::try_from(max_length).unwrap_or(u64::MAX),
            });
        }
        let end = start
            .checked_add(length)
            .ok_or(SourceAssetError::ArithmeticOverflow("tree string range"))?;
        let raw = &self.bytes[start..end];
        if !raw.is_ascii() {
            return Err(self.error("tree strings must be ASCII"));
        }
        self.offset = end
            .checked_add(1)
            .ok_or(SourceAssetError::ArithmeticOverflow("tree cursor"))?;
        Ok(std::str::from_utf8(raw).expect("ASCII is valid UTF-8"))
    }

    fn read_u16(&mut self) -> Result<u16> {
        let bytes: [u8; 2] = self.read_bytes(2)?.try_into().expect("fixed integer size");
        Ok(u16::from_le_bytes(bytes))
    }

    fn read_u32(&mut self) -> Result<u32> {
        let bytes: [u8; 4] = self.read_bytes(4)?.try_into().expect("fixed integer size");
        Ok(u32::from_le_bytes(bytes))
    }

    fn read_bytes(&mut self, length: usize) -> Result<&'a [u8]> {
        let end = self
            .offset
            .checked_add(length)
            .ok_or(SourceAssetError::ArithmeticOverflow("tree data range"))?;
        let bytes = self
            .bytes
            .get(self.offset..end)
            .ok_or_else(|| self.error("entry metadata or preload data is truncated"))?;
        self.offset = end;
        Ok(bytes)
    }

    const fn remaining(&self) -> usize {
        self.bytes.len() - self.offset
    }

    fn error(&self, message: impl Into<String>) -> SourceAssetError {
        SourceAssetError::InvalidDirectoryTree {
            offset: self.offset,
            message: message.into(),
        }
    }
}
