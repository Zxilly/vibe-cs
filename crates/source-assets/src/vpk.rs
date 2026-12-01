use std::{
    collections::BTreeMap,
    fs::{self, File},
    io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
};

use crate::{Result, SourceAssetError};

pub const VPK_SIGNATURE: u32 = 0x55aa_1234;
pub const VPK_VERSION_2: u32 = 2;
pub const VPK_INLINE_ARCHIVE_INDEX: u16 = 0x7fff;
const VPK_V2_HEADER_SIZE: u64 = 28;
const VPK_V2_HEADER_LENGTH: usize = 28;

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
    path: String,
    crc32: u32,
    archive: VpkArchiveLocation,
    offset: u64,
    data_length: u64,
    preload: Vec<u8>,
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

/// A package file held open for positional reads, which several threads may
/// make at once. On a shared folder each open is a round trip that costs
/// far more than a read, so an archive opens each of its files once.
#[derive(Debug)]
struct BackingFile {
    path: PathBuf,
    file: File,
    /// As found on opening; a file that shrinks later fails its reads.
    length: u64,
}

impl BackingFile {
    fn open(path: PathBuf) -> Result<Self> {
        let file = File::open(&path).map_err(|error| SourceAssetError::io(&path, error))?;
        let length = file
            .metadata()
            .map_err(|error| SourceAssetError::io(&path, error))?
            .len();
        Ok(Self { path, file, length })
    }

    /// Fill `buffer` from `offset` on; a file that ends first is
    /// [`io::ErrorKind::UnexpectedEof`].
    fn read_exact_at(&self, mut buffer: &mut [u8], mut offset: u64) -> io::Result<()> {
        while !buffer.is_empty() {
            match read_at(&self.file, buffer, offset) {
                Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
                Ok(read) => {
                    buffer = &mut buffer[read..];
                    offset += read as u64;
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    /// That the body of `entry`, from `start` on, lies inside the file. Done
    /// before anything is allocated for it.
    fn check_body(&self, start: u64, entry: &VpkEntry) -> Result<()> {
        let end = start
            .checked_add(entry.data_length)
            .ok_or(SourceAssetError::ArithmeticOverflow("entry data range"))?;
        if end > self.length {
            return Err(SourceAssetError::EntryOutOfBounds {
                path: entry.path.clone(),
            });
        }
        Ok(())
    }

    /// Bytes of `entry`'s checked body from `start` on. A file that has shrunk
    /// since it was opened puts them out of bounds.
    fn read_entry(&self, buffer: &mut [u8], start: u64, entry: &VpkEntry) -> Result<()> {
        self.read_exact_at(buffer, start).map_err(|error| {
            if error.kind() == io::ErrorKind::UnexpectedEof {
                SourceAssetError::EntryOutOfBounds {
                    path: entry.path.clone(),
                }
            } else {
                SourceAssetError::io(&self.path, error)
            }
        })
    }
}

#[cfg(unix)]
fn read_at(file: &File, buffer: &mut [u8], offset: u64) -> io::Result<usize> {
    std::os::unix::fs::FileExt::read_at(file, buffer, offset)
}

/// The handle's cursor moves too, which no read here relies on.
#[cfg(windows)]
fn read_at(file: &File, buffer: &mut [u8], offset: u64) -> io::Result<usize> {
    std::os::windows::fs::FileExt::seek_read(file, buffer, offset)
}

/// A file of a package, opened when an entry is first read from it and held
/// until the archive is dropped.
type FileSlot = Mutex<Option<Arc<BackingFile>>>;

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

/// The file of `slot`, opened at `path` if it is not yet. Only reads of the
/// same file wait for its opening.
fn held(slot: &FileSlot, path: impl FnOnce() -> Result<PathBuf>) -> Result<Arc<BackingFile>> {
    let mut slot = slot.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(file) = &*slot {
        return Ok(Arc::clone(file));
    }
    let file = Arc::new(BackingFile::open(path()?)?);
    *slot = Some(Arc::clone(&file));
    Ok(file)
}

/// Check the CRC of an entry without preload, whose bytes start at `start` of
/// `file`, without holding them all.
fn verify_body(file: &BackingFile, start: u64, entry: &VpkEntry) -> Result<()> {
    let mut hash = crc32fast::Hasher::new();
    let mut chunk = vec![0; 1 << 20];
    let mut done = 0;
    while done < entry.data_length {
        let left = entry.data_length - done;
        let length = usize::try_from(left).map_or(chunk.len(), |left| left.min(chunk.len()));
        file.read_entry(&mut chunk[..length], start + done, entry)?;
        hash.update(&chunk[..length]);
        done += length as u64;
    }
    let actual = hash.finalize();
    if actual != entry.crc32 {
        return Err(SourceAssetError::CrcMismatch {
            path: entry.path.clone(),
            expected: entry.crc32,
            actual,
        });
    }
    Ok(())
}

fn parse_directory_tree(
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

fn normalize_virtual_path(path: &str, max_length: usize) -> Result<String> {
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

fn enforce_limit(kind: &'static str, actual: u64, limit: u64) -> Result<()> {
    if actual > limit {
        return Err(SourceAssetError::LimitExceeded {
            kind,
            actual,
            limit,
        });
    }
    Ok(())
}

fn directory_archive_prefix(path: &Path) -> Result<String> {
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

fn invalid_input(path: &Path, message: &'static str) -> SourceAssetError {
    SourceAssetError::io(
        path,
        std::io::Error::new(std::io::ErrorKind::InvalidInput, message),
    )
}

fn read_header_u32(header: &[u8; VPK_V2_HEADER_LENGTH], offset: usize) -> u32 {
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

#[cfg(test)]
mod tests {
    use std::{fs, fs::OpenOptions};

    use tempfile::tempdir;

    use super::*;
    use crate::test_support::{TestEntry, TestLocation, build_vpk, write_vpk};

    #[test]
    fn reads_empty_inline_entries_with_unused_sentinel_offsets() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("pak01_dir.vpk");
        let tree = single_entry_tree("cfg", "panorama", "window_keybinds", u32::MAX, 0, u16::MAX);
        fs::write(&path, wrap_tree(&tree, &[])).unwrap();
        let archive = VpkArchive::open(&path).unwrap();
        assert_eq!(
            archive.read("panorama/window_keybinds.cfg").unwrap().len(),
            0
        );
        // The same offset must still be rejected when bytes would be read.
        let tree = single_entry_tree("cfg", "panorama", "window_keybinds", u32::MAX, 1, u16::MAX);
        fs::write(&path, wrap_tree(&tree, &[])).unwrap();
        assert!(matches!(
            VpkArchive::open(&path),
            Err(SourceAssetError::EntryOutOfBounds { .. })
        ));
    }

    #[test]
    fn reads_standalone_map_package_with_preload_and_crc() {
        let directory = tempdir().expect("create temp directory");
        let path = directory.path().join("de_safe.vpk");
        let resource = "maps/de_safe/world_physics.vphys_c";
        let built = build_vpk(&[TestEntry::new(
            resource,
            b"header",
            b"physics",
            TestLocation::Inline,
        )]);
        fs::write(&path, built.directory).expect("write standalone package");
        let archive = VpkArchive::open(&path).expect("open standalone map");
        assert_eq!(
            archive.read(resource).expect("read physics"),
            b"headerphysics"
        );
        assert_eq!(
            archive.entry(resource).unwrap().unwrap().archive(),
            VpkArchiveLocation::Inline
        );
    }

    #[test]
    fn reads_inline_and_external_entries_with_preload_and_crc() {
        let directory = tempdir().expect("create temp directory");
        let vpk_path = directory.path().join("pak01_dir.vpk");
        write_vpk(
            &vpk_path,
            &[
                TestEntry::new(
                    "resource/overviews/de_safe.txt",
                    b"pre",
                    b"load",
                    TestLocation::Inline,
                ),
                TestEntry::new(
                    "resource/overviews/de_safe_radar.dds",
                    b"DDS ",
                    b"pixels",
                    TestLocation::External(0),
                ),
            ],
        );

        let archive = VpkArchive::open(&vpk_path).expect("open VPK");
        assert_eq!(archive.len(), 2);
        assert_eq!(
            archive
                .entry("RESOURCE/OVERVIEWS/DE_SAFE.TXT")
                .expect("validate path")
                .expect("entry exists")
                .archive(),
            VpkArchiveLocation::Inline
        );
        assert_eq!(
            archive
                .read("resource/overviews/de_safe.txt")
                .expect("read inline entry"),
            b"preload"
        );
        assert_eq!(
            archive
                .read("resource/overviews/de_safe_radar.dds")
                .expect("read archive entry"),
            b"DDS pixels"
        );
        let external = archive
            .entry("resource/overviews/de_safe_radar.dds")
            .unwrap()
            .unwrap();
        assert_eq!(archive.read_range(external, 2..7).unwrap(), b"S pix");
        assert_eq!(archive.read_range(external, 4..10).unwrap(), b"pixels");
        assert!(matches!(
            archive.read_range(external, 6..11),
            Err(SourceAssetError::EntryOutOfBounds { .. })
        ));
    }

    #[test]
    fn opens_a_package_stored_inside_another() {
        let inner = |location| {
            build_vpk(&[TestEntry::new(
                "maps/sky/world.vwrld_c",
                b"",
                b"world bytes",
                location,
            )])
            .directory
        };
        let whole = inner(TestLocation::Inline);
        let split = inner(TestLocation::External(0));
        let directory = tempdir().expect("create temp directory");
        let path = directory.path().join("de_x_dir.vpk");
        write_vpk(
            &path,
            &[
                TestEntry::new("maps/sky.vpk", b"", &whole, TestLocation::External(0)),
                TestEntry::new("maps/near.vpk", b"", &whole, TestLocation::Inline),
                TestEntry::new("maps/split.vpk", b"", &split, TestLocation::Inline),
                TestEntry::new(
                    "maps/front.vpk",
                    &whole[..4],
                    &whole[4..],
                    TestLocation::Inline,
                ),
                TestEntry::new("maps/text.vpk", b"", &[b'x'; 64], TestLocation::Inline),
            ],
        );
        let outer = VpkArchive::open(&path).expect("open outer");
        for name in ["maps/sky.vpk", "maps/near.vpk"] {
            let nested = outer.open_nested(name).expect("nested").expect("present");
            assert_eq!(
                nested.read("maps/sky/world.vwrld_c").expect("entry"),
                b"world bytes",
                "{name}"
            );
        }
        assert!(
            outer
                .open_nested("maps/none.vpk")
                .expect("absent")
                .is_none()
        );
        assert!(matches!(
            outer.open_nested("maps/split.vpk"),
            Err(SourceAssetError::InvalidDirectoryTree { .. })
        ));
        assert!(matches!(
            outer.open_nested("maps/front.vpk"),
            Err(SourceAssetError::EntryOutOfBounds { .. })
        ));
        assert!(matches!(
            outer.open_nested("maps/text.vpk"),
            Err(SourceAssetError::InvalidVpkSignature { .. })
        ));
    }

    #[test]
    fn refuses_a_nested_package_whose_bytes_are_damaged() {
        // Larger than one read of the check.
        let body = vec![7; 3 << 20];
        let mut inner = build_vpk(&[TestEntry::new(
            "maps/sky/world.vwrld_c",
            b"",
            &body,
            TestLocation::Inline,
        )])
        .directory;
        let directory = tempdir().expect("create temp directory");
        let path = directory.path().join("de_x_dir.vpk");
        write_vpk(
            &path,
            &[TestEntry::new(
                "maps/sky.vpk",
                b"",
                &inner,
                TestLocation::External(0),
            )],
        );
        let outer = VpkArchive::open(&path).expect("open outer");
        assert!(outer.open_nested("maps/sky.vpk").expect("intact").is_some());

        // One byte of the inner tree rots: what it named would read as absent.
        let at = inner
            .windows(5)
            .position(|window| window == b"world")
            .expect("the entry's name");
        inner[at] = b'x';
        fs::write(directory.path().join("de_x_000.vpk"), &inner).expect("damage");
        assert!(matches!(
            outer.open_nested("maps/sky.vpk"),
            Err(SourceAssetError::CrcMismatch { .. })
        ));
    }

    #[test]
    fn rejects_crc_mismatch_and_truncated_external_archive() {
        let directory = tempdir().expect("create temp directory");
        let vpk_path = directory.path().join("pak01_dir.vpk");
        write_vpk(
            &vpk_path,
            &[TestEntry::new(
                "resource/overviews/de_safe.txt",
                b"",
                b"content",
                TestLocation::External(0),
            )],
        );
        let chunk = directory.path().join("pak01_000.vpk");
        fs::write(&chunk, b"xxxxxxx").expect("corrupt chunk");
        let archive = VpkArchive::open(&vpk_path).expect("open VPK");
        assert!(matches!(
            archive.read("resource/overviews/de_safe.txt"),
            Err(SourceAssetError::CrcMismatch { .. })
        ));

        OpenOptions::new()
            .write(true)
            .open(&chunk)
            .expect("open chunk")
            .set_len(2)
            .expect("truncate chunk");
        assert!(matches!(
            archive.read("resource/overviews/de_safe.txt"),
            Err(SourceAssetError::EntryOutOfBounds { .. })
        ));
    }

    #[test]
    fn reads_entries_from_many_threads_through_the_held_files() {
        let directory = tempdir().expect("create temp directory");
        let vpk_path = directory.path().join("pak01_dir.vpk");
        let contents = (0..48_usize)
            .map(|index| {
                let body = (0..1_000 + index * 37)
                    .map(|byte| u8::try_from((byte * 7 + index) % 251).expect("below 251"))
                    .collect::<Vec<_>>();
                let location = match index % 3 {
                    0 => TestLocation::Inline,
                    1 => TestLocation::External(0),
                    _ => TestLocation::External(1),
                };
                (format!("data/entry_{index}.bin"), body, location)
            })
            .collect::<Vec<_>>();
        let entries = contents
            .iter()
            .enumerate()
            .map(|(index, (path, body, location))| {
                // Every other entry starts in the tree.
                let split = if index % 2 == 0 { 0 } else { 16 };
                TestEntry::new(path, &body[..split], &body[split..], *location)
            })
            .collect::<Vec<_>>();
        write_vpk(&vpk_path, &entries);

        let archive = VpkArchive::open(&vpk_path).expect("open VPK");
        std::thread::scope(|scope| {
            for thread in 0..8 {
                let (archive, contents) = (&archive, &contents);
                scope.spawn(move || {
                    // Each thread starts elsewhere, so that first reads of an
                    // archive meet.
                    for (path, body, _) in contents.iter().cycle().skip(thread * 5).take(144) {
                        assert_eq!(&archive.read(path).expect("read entry"), body, "{path}");
                    }
                });
            }
        });
    }

    #[test]
    fn checks_every_read_of_an_archive_it_holds_open() {
        let directory = tempdir().expect("create temp directory");
        let vpk_path = directory.path().join("pak01_dir.vpk");
        write_vpk(
            &vpk_path,
            &[
                TestEntry::new(
                    "data/inline.txt",
                    b"",
                    b"inline bytes",
                    TestLocation::Inline,
                ),
                TestEntry::new(
                    "data/external.txt",
                    b"",
                    b"external bytes",
                    TestLocation::External(0),
                ),
            ],
        );
        let archive = VpkArchive::open(&vpk_path).expect("open VPK");
        assert_eq!(
            archive.read("data/inline.txt").expect("inline"),
            b"inline bytes"
        );
        assert_eq!(
            archive.read("data/external.txt").expect("external"),
            b"external bytes"
        );

        // Both files are open now; what happens to them on disk still shows.
        let chunk = directory.path().join("pak01_000.vpk");
        fs::write(&chunk, b"EXTERNAL BYTES").expect("damage chunk");
        assert!(matches!(
            archive.read("data/external.txt"),
            Err(SourceAssetError::CrcMismatch { .. })
        ));
        let shrink = |path: &Path, by: u64| {
            let file = OpenOptions::new().write(true).open(path).expect("open");
            let length = file.metadata().expect("metadata").len();
            file.set_len(length - by).expect("truncate");
        };
        shrink(&chunk, 1);
        assert!(matches!(
            archive.read("data/external.txt"),
            Err(SourceAssetError::EntryOutOfBounds { .. })
        ));
        shrink(&vpk_path, 1);
        assert!(matches!(
            archive.read("data/inline.txt"),
            Err(SourceAssetError::EntryOutOfBounds { .. })
        ));
    }

    #[test]
    fn rejects_traversal_invalid_terminator_and_inline_overflow() {
        let directory = tempdir().expect("create temp directory");
        let vpk_path = directory.path().join("pak01_dir.vpk");

        let traversal_tree = single_entry_tree("txt", "../outside", "map", 0, 0, 0xffff);
        fs::write(&vpk_path, wrap_tree(&traversal_tree, &[])).expect("write traversal VPK");
        assert!(matches!(
            VpkArchive::open(&vpk_path),
            Err(SourceAssetError::UnsafeVirtualPath { .. })
        ));

        let bad_terminator = single_entry_tree("txt", "resource", "map", 0, 0, 0);
        fs::write(&vpk_path, wrap_tree(&bad_terminator, &[])).expect("write bad VPK");
        assert!(matches!(
            VpkArchive::open(&vpk_path),
            Err(SourceAssetError::InvalidDirectoryTree { .. })
        ));

        let overflow = single_entry_tree("txt", "resource", "map", 0, 1, 0xffff);
        fs::write(&vpk_path, wrap_tree(&overflow, &[])).expect("write overflow VPK");
        assert!(matches!(
            VpkArchive::open(&vpk_path),
            Err(SourceAssetError::EntryOutOfBounds { .. })
        ));
    }

    #[test]
    fn enforces_tree_entry_path_and_archive_index_limits() {
        let directory = tempdir().expect("create temp directory");
        let vpk_path = directory.path().join("pak01_dir.vpk");
        let built = build_vpk(&[TestEntry::new(
            "resource/overviews/de_safe.txt",
            b"",
            b"content",
            TestLocation::External(7),
        )]);
        fs::write(&vpk_path, &built.directory).expect("write VPK");

        let limits = VpkLimits {
            max_tree_size: u64::MAX,
            max_trailing_data: 0,
            max_entries: 0,
            max_path_length: 1_024,
            max_entry_size: u64::MAX,
            max_archive_index: 7,
        };
        assert!(matches!(
            VpkArchive::open_with_limits(&vpk_path, limits),
            Err(SourceAssetError::LimitExceeded {
                kind: "VPK entry count",
                ..
            })
        ));

        let limits = VpkLimits {
            max_entries: 1,
            max_archive_index: 6,
            ..limits
        };
        assert!(matches!(
            VpkArchive::open_with_limits(&vpk_path, limits),
            Err(SourceAssetError::ArchiveIndexLimit { index: 7, limit: 6 })
        ));

        let limits = VpkLimits {
            max_path_length: 8,
            max_archive_index: 7,
            ..limits
        };
        assert!(matches!(
            VpkArchive::open_with_limits(&vpk_path, limits),
            Err(SourceAssetError::LimitExceeded { .. })
        ));

        let tree_size = u64::from(read_header_u32(
            built.directory[..VPK_V2_HEADER_LENGTH]
                .try_into()
                .expect("header"),
            8,
        ));
        let limits = VpkLimits {
            max_tree_size: tree_size - 1,
            max_path_length: 1_024,
            ..limits
        };
        assert!(matches!(
            VpkArchive::open_with_limits(&vpk_path, limits),
            Err(SourceAssetError::LimitExceeded {
                kind: "VPK directory tree",
                ..
            })
        ));
    }

    #[test]
    fn bounds_trailing_data_and_requires_full_tree_consumption() {
        let directory = tempdir().expect("create temp directory");
        let vpk_path = directory.path().join("pak01_dir.vpk");
        let built = build_vpk(&[]);
        let mut trailing_file = built.directory.clone();
        trailing_file.push(0xaa);
        fs::write(&vpk_path, trailing_file).expect("write trailing file");
        VpkArchive::open_with_limits(
            &vpk_path,
            VpkLimits {
                max_trailing_data: 1,
                ..VpkLimits::default()
            },
        )
        .expect("accept bounded Source 2 trailer");
        assert!(matches!(
            VpkArchive::open_with_limits(
                &vpk_path,
                VpkLimits {
                    max_trailing_data: 0,
                    ..VpkLimits::default()
                }
            ),
            Err(SourceAssetError::LimitExceeded {
                kind: "VPK trailing data",
                ..
            })
        ));

        let extra_tree = vec![0, 0xaa];
        fs::write(&vpk_path, wrap_tree(&extra_tree, &[])).expect("write extra tree bytes");
        assert!(matches!(
            VpkArchive::open(&vpk_path),
            Err(SourceAssetError::InvalidDirectoryTree { .. })
        ));
    }

    fn single_entry_tree(
        extension: &str,
        directory: &str,
        filename: &str,
        offset: u32,
        length: u32,
        terminator: u16,
    ) -> Vec<u8> {
        let mut tree = Vec::new();
        push_cstring(&mut tree, extension);
        push_cstring(&mut tree, directory);
        push_cstring(&mut tree, filename);
        tree.extend_from_slice(&crc32fast::hash(&[]).to_le_bytes());
        tree.extend_from_slice(&0_u16.to_le_bytes());
        tree.extend_from_slice(&VPK_INLINE_ARCHIVE_INDEX.to_le_bytes());
        tree.extend_from_slice(&offset.to_le_bytes());
        tree.extend_from_slice(&length.to_le_bytes());
        tree.extend_from_slice(&terminator.to_le_bytes());
        tree.extend_from_slice(&[0, 0, 0]);
        tree
    }

    fn wrap_tree(tree: &[u8], inline: &[u8]) -> Vec<u8> {
        let mut vpk = Vec::new();
        vpk.extend_from_slice(&VPK_SIGNATURE.to_le_bytes());
        vpk.extend_from_slice(&VPK_VERSION_2.to_le_bytes());
        vpk.extend_from_slice(
            &u32::try_from(tree.len())
                .expect("tree length fits")
                .to_le_bytes(),
        );
        vpk.extend_from_slice(
            &u32::try_from(inline.len())
                .expect("inline length fits")
                .to_le_bytes(),
        );
        vpk.extend_from_slice(&[0; 12]);
        vpk.extend_from_slice(tree);
        vpk.extend_from_slice(inline);
        vpk
    }

    fn push_cstring(bytes: &mut Vec<u8>, value: &str) {
        bytes.extend_from_slice(value.as_bytes());
        bytes.push(0);
    }
}
