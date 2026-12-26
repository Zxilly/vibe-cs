mod backing;
#[cfg(test)]
mod tests;
mod tree;

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use crate::{Result, SourceAssetError};

use backing::{BackingFile, FileSlot, held, verify_body};
use tree::{
    directory_archive_prefix, enforce_limit, invalid_input, normalize_virtual_path,
    parse_directory_tree, read_header_u32,
};

pub const VPK_SIGNATURE: u32 = 0x55aa_1234;
pub const VPK_VERSION_2: u32 = 2;
pub const VPK_INLINE_ARCHIVE_INDEX: u16 = 0x7fff;
const VPK_V2_HEADER_SIZE: u64 = 28;
pub(super) const VPK_V2_HEADER_LENGTH: usize = 28;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VpkLimits {
    pub max_tree_size: u64,
    /// Maximum unsectioned trailer accepted after the documented VPK v2 sections.
    /// Source 2 packages can append a certificate payload outside those sizes.
    pub max_trailing_data: u64,
    pub max_entries: usize,
    pub max_path_length: usize,
    pub max_entry_size: u64,
    pub max_archive_index: u16,
}

impl Default for VpkLimits {
    fn default() -> Self {
        Self {
            max_tree_size: 128 * 1024 * 1024,
            max_trailing_data: 16 * 1024 * 1024,
            max_entries: 1_000_000,
            max_path_length: 1_024,
            max_entry_size: 256 * 1024 * 1024,
            max_archive_index: 4_096,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VpkHeader {
    pub tree_size: u32,
    pub file_data_section_size: u32,
    pub archive_md5_section_size: u32,
    pub other_md5_section_size: u32,
    pub signature_section_size: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VpkArchiveLocation {
    Inline,
    External(u16),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VpkEntry {
    pub(super) path: String,
    pub(super) crc32: u32,
    pub(super) archive: VpkArchiveLocation,
    pub(super) offset: u64,
    pub(super) data_length: u64,
    pub(super) preload: Vec<u8>,
}

impl VpkEntry {
    pub fn path(&self) -> &str {
        &self.path
    }

    pub const fn crc32(&self) -> u32 {
        self.crc32
    }

    pub const fn archive(&self) -> VpkArchiveLocation {
        self.archive
    }

    pub const fn offset(&self) -> u64 {
        self.offset
    }

    pub const fn data_length(&self) -> u64 {
        self.data_length
    }

    pub fn preload_length(&self) -> usize {
        self.preload.len()
    }

    pub fn total_size(&self) -> u64 {
        u64::try_from(self.preload.len())
            .unwrap_or(u64::MAX)
            .saturating_add(self.data_length)
    }
}

/// What the directory of a package says, which copies of its archive share.
#[derive(Debug)]
struct Tree {
    /// The file holding the tree and the inline data; for a nested package,
    /// the file of the package it is stored in.
    directory_path: PathBuf,
    directory_root: PathBuf,
    archive_prefix: String,
    header: VpkHeader,
    data_section_offset: u64,
    entries: BTreeMap<String, VpkEntry>,
    limits: VpkLimits,
}

/// A package, which holds every file it has read from until it is dropped:
/// one that lives long keeps files open that an update of the game must
/// replace.
#[derive(Debug)]
pub struct VpkArchive {
    tree: Arc<Tree>,
    directory: FileSlot,
    /// By archive index, up to the largest that an entry names.
    archives: Box<[FileSlot]>,
}

pub(crate) type ActorReader = fn(&str) -> Result<Vec<u8>>;

/// A worker resolves only the resources a selected model references. Native
/// animation discovery also needs to enumerate the installation's directory.
pub(crate) enum ActorPackage {
    Archive(VpkArchive),
    Reader(ActorReader),
}

impl ActorPackage {
    pub(crate) fn read(&self, path: &str) -> Result<Vec<u8>> {
        match self {
            Self::Archive(package) => package.read(path),
            Self::Reader(read) => {
                let limits = VpkLimits::default();
                let key = normalize_virtual_path(path, limits.max_path_length)?;
                let bytes = read(&key)?;
                enforce_limit("VPK entry", bytes.len() as u64, limits.max_entry_size)?;
                if bytes.starts_with(&[0x28, 0xb5, 0x2f, 0xfd]) {
                    use std::io::Read as _;
                    let mut decoder =
                        zstd::stream::Decoder::new(bytes.as_slice()).map_err(|error| {
                            SourceAssetError::InvalidResource {
                                offset: 0,
                                message: format!("zstd header for {key}: {error}"),
                            }
                        })?;
                    let mut out = Vec::new();
                    decoder
                        .by_ref()
                        .take(limits.max_entry_size + 1)
                        .read_to_end(&mut out)
                        .map_err(|error| SourceAssetError::InvalidResource {
                            offset: 0,
                            message: format!("zstd payload for {key}: {error}"),
                        })?;
                    enforce_limit("VPK entry", out.len() as u64, limits.max_entry_size)?;
                    return Ok(out);
                }
                Ok(bytes)
            }
        }
    }

    pub(crate) fn archive(&self) -> Result<&VpkArchive> {
        match self {
            Self::Archive(package) => Ok(package),
            Self::Reader(_) => Err(SourceAssetError::EntryNotFound("pak01_dir.vpk".to_owned())),
        }
    }
}

/// The copy shares the parsed directory but opens files of its own, which go
/// when it does.
impl Clone for VpkArchive {
    fn clone(&self) -> Self {
        Self::holding_nothing(Arc::clone(&self.tree), self.archives.len())
    }
}

impl VpkArchive {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        Self::open_with_limits(path, VpkLimits::default())
    }

    pub fn open_with_limits(path: impl AsRef<Path>, limits: VpkLimits) -> Result<Self> {
        let requested_path = path.as_ref().to_path_buf();
        let directory_path = fs::canonicalize(&requested_path)
            .map_err(|error| SourceAssetError::io(&requested_path, error))?;
        let directory = BackingFile::open(directory_path)?;
        Self::read_directory(&directory, 0, directory.length, limits)
    }

    fn holding_nothing(tree: Arc<Tree>, archives: usize) -> Self {
        Self {
            tree,
            directory: Mutex::new(None),
            archives: (0..archives).map(|_| Mutex::new(None)).collect(),
        }
    }

    /// A package stored whole as an entry of this one, as addons hold their 3D
    /// skybox: `None` without such an entry. All its own entries must be
    /// inside it.
    pub fn open_nested(&self, virtual_path: &str) -> Result<Option<Self>> {
        let Some(entry) = self.entry(virtual_path)? else {
            return Ok(None);
        };
        // Preloaded bytes would split the package in two.
        if !entry.preload.is_empty() {
            return Err(SourceAssetError::EntryOutOfBounds {
                path: entry.path.clone(),
            });
        }
        let (source, start) = self.location(entry)?;
        source.check_body(start, entry)?;
        // The tree inside has no checksum of its own: damage to it would read
        // as entries that were never there.
        verify_body(&source, start, entry)?;
        let nested = Self::read_directory(&source, start, entry.data_length, self.tree.limits)?;
        if nested
            .tree
            .entries
            .values()
            .any(|entry| entry.archive != VpkArchiveLocation::Inline)
        {
            return Err(SourceAssetError::InvalidDirectoryTree {
                offset: 0,
                message: "a nested package names archives of its own".to_owned(),
            });
        }
        Ok(Some(nested))
    }

    /// The package that occupies `file_length` bytes of `directory` from
    /// `start` on. It holds none of its files yet.
    fn read_directory(
        directory: &BackingFile,
        start: u64,
        file_length: u64,
        limits: VpkLimits,
    ) -> Result<Self> {
        let directory_path = &directory.path;
        let directory_root = directory_path
            .parent()
            .ok_or_else(|| invalid_input(directory_path, "VPK path has no parent directory"))?
            .to_path_buf();
        let archive_prefix = directory_archive_prefix(directory_path)?;
        let failed = |error| SourceAssetError::io(directory_path, error);

        if file_length < VPK_V2_HEADER_SIZE {
            return Err(SourceAssetError::InvalidVpkLength {
                path: directory_path.clone(),
                declared: VPK_V2_HEADER_SIZE,
                actual: file_length,
            });
        }

        let mut raw_header = [0_u8; VPK_V2_HEADER_LENGTH];
        directory
            .read_exact_at(&mut raw_header, start)
            .map_err(failed)?;
        let signature = read_header_u32(&raw_header, 0);
        if signature != VPK_SIGNATURE {
            return Err(SourceAssetError::InvalidVpkSignature {
                path: directory_path.clone(),
            });
        }
        let version = read_header_u32(&raw_header, 4);
        if version != VPK_VERSION_2 {
            return Err(SourceAssetError::UnsupportedVpkVersion {
                path: directory_path.clone(),
                version,
            });
        }
        let header = VpkHeader {
            tree_size: read_header_u32(&raw_header, 8),
            file_data_section_size: read_header_u32(&raw_header, 12),
            archive_md5_section_size: read_header_u32(&raw_header, 16),
            other_md5_section_size: read_header_u32(&raw_header, 20),
            signature_section_size: read_header_u32(&raw_header, 24),
        };
        enforce_limit(
            "VPK directory tree",
            u64::from(header.tree_size),
            limits.max_tree_size,
        )?;

        let declared_length = [
            header.tree_size,
            header.file_data_section_size,
            header.archive_md5_section_size,
            header.other_md5_section_size,
            header.signature_section_size,
        ]
        .into_iter()
        .try_fold(VPK_V2_HEADER_SIZE, |total, section| {
            total
                .checked_add(u64::from(section))
                .ok_or(SourceAssetError::ArithmeticOverflow("VPK section sizes"))
        })?;
        if declared_length > file_length {
            return Err(SourceAssetError::InvalidVpkLength {
                path: directory_path.clone(),
                declared: declared_length,
                actual: file_length,
            });
        }
        enforce_limit(
            "VPK trailing data",
            file_length - declared_length,
            limits.max_trailing_data,
        )?;

        let tree_length = usize::try_from(header.tree_size)
            .map_err(|_| SourceAssetError::ArithmeticOverflow("directory tree allocation"))?;
        let mut tree = vec![0_u8; tree_length];
        directory
            .read_exact_at(&mut tree, start + VPK_V2_HEADER_SIZE)
            .map_err(failed)?;
        let entries = parse_directory_tree(&tree, header.file_data_section_size, limits)?;
        let data_section_offset = VPK_V2_HEADER_SIZE
            .checked_add(u64::from(header.tree_size))
            .and_then(|offset| offset.checked_add(start))
            .ok_or(SourceAssetError::ArithmeticOverflow("inline data offset"))?;
        let archives = entries
            .values()
            .filter_map(|entry| match entry.archive {
                VpkArchiveLocation::External(index) => Some(usize::from(index) + 1),
                VpkArchiveLocation::Inline => None,
            })
            .max()
            .unwrap_or(0);

        let tree = Tree {
            directory_path: directory_path.clone(),
            directory_root,
            archive_prefix,
            header,
            data_section_offset,
            entries,
            limits,
        };
        Ok(Self::holding_nothing(Arc::new(tree), archives))
    }

    pub fn directory_path(&self) -> &Path {
        &self.tree.directory_path
    }

    pub fn header(&self) -> VpkHeader {
        self.tree.header
    }

    pub fn len(&self) -> usize {
        self.tree.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tree.entries.is_empty()
    }

    pub fn entries(&self) -> impl ExactSizeIterator<Item = &VpkEntry> {
        self.tree.entries.values()
    }

    pub fn entry(&self, virtual_path: &str) -> Result<Option<&VpkEntry>> {
        let key = normalize_virtual_path(virtual_path, self.tree.limits.max_path_length)?;
        Ok(self.tree.entries.get(&key))
    }

    pub fn read(&self, virtual_path: &str) -> Result<Vec<u8>> {
        let key = normalize_virtual_path(virtual_path, self.tree.limits.max_path_length)?;
        let entry = self
            .tree
            .entries
            .get(&key)
            .ok_or_else(|| SourceAssetError::EntryNotFound(key.clone()))?;
        self.read_validated_entry(entry)
    }

    /// Read a slice of an indexed entry, counting the preload bytes first.
    /// A complete read checks the CRC. A partial read checks file and entry
    /// bounds but cannot authenticate bytes outside the requested interval.
    pub(crate) fn read_range(
        &self,
        entry: &VpkEntry,
        range: std::ops::Range<usize>,
    ) -> Result<Vec<u8>> {
        enforce_limit(
            "VPK entry",
            entry.total_size(),
            self.tree.limits.max_entry_size,
        )?;
        if range.start > range.end || range.end as u64 > entry.total_size() {
            return Err(SourceAssetError::EntryOutOfBounds {
                path: entry.path.clone(),
            });
        }
        if range.start == 0 && range.end as u64 == entry.total_size() {
            return self.read_validated_entry(entry);
        }

        let preload_end = entry.preload.len();
        let mut data = Vec::with_capacity(range.len());
        if range.start < preload_end {
            data.extend_from_slice(&entry.preload[range.start..range.end.min(preload_end)]);
        }
        if data.len() < range.len() {
            let (source, source_offset) = self.location(entry)?;
            source.check_body(source_offset, entry)?;
            let skip = range.start.saturating_sub(preload_end) as u64;
            let start = source_offset
                .checked_add(skip)
                .ok_or(SourceAssetError::ArithmeticOverflow("entry range offset"))?;
            let copied = data.len();
            data.resize(range.len(), 0);
            source.read_entry(&mut data[copied..], start, entry)?;
        }
        Ok(data)
    }

    fn read_validated_entry(&self, entry: &VpkEntry) -> Result<Vec<u8>> {
        enforce_limit(
            "VPK entry",
            entry.total_size(),
            self.tree.limits.max_entry_size,
        )?;
        let capacity = usize::try_from(entry.total_size())
            .map_err(|_| SourceAssetError::ArithmeticOverflow("entry allocation"))?;
        let mut data = Vec::with_capacity(capacity);
        data.extend_from_slice(&entry.preload);

        if entry.data_length > 0 {
            let (source, source_offset) = self.location(entry)?;
            source.check_body(source_offset, entry)?;
            let body_length = usize::try_from(entry.data_length)
                .map_err(|_| SourceAssetError::ArithmeticOverflow("entry body allocation"))?;
            let body_start = data.len();
            data.resize(
                body_start
                    .checked_add(body_length)
                    .ok_or(SourceAssetError::ArithmeticOverflow("entry allocation"))?,
                0,
            );
            source.read_entry(&mut data[body_start..], source_offset, entry)?;
        }

        let actual = crc32fast::hash(&data);
        if actual != entry.crc32 {
            return Err(SourceAssetError::CrcMismatch {
                path: entry.path.clone(),
                expected: entry.crc32,
                actual,
            });
        }
        Ok(data)
    }

    /// The file that holds an entry's bytes, and where they start in it.
    fn location(&self, entry: &VpkEntry) -> Result<(Arc<BackingFile>, u64)> {
        let tree = &*self.tree;
        Ok(match entry.archive {
            VpkArchiveLocation::Inline => (
                held(&self.directory, || Ok(tree.directory_path.clone()))?,
                tree.data_section_offset
                    .checked_add(entry.offset)
                    .ok_or(SourceAssetError::ArithmeticOverflow("inline entry offset"))?,
            ),
            VpkArchiveLocation::External(index) => {
                let archive = held(&self.archives[usize::from(index)], || {
                    let candidate = tree
                        .directory_root
                        .join(format!("{}_{index:03}.vpk", tree.archive_prefix));
                    let canonical = fs::canonicalize(&candidate)
                        .map_err(|error| SourceAssetError::io(&candidate, error))?;
                    if canonical.parent() != Some(tree.directory_root.as_path()) {
                        return Err(SourceAssetError::ArchiveOutsideDirectory {
                            entry: entry.path.clone(),
                        });
                    }
                    Ok(canonical)
                })?;
                (archive, entry.offset)
            }
        })
    }
}
