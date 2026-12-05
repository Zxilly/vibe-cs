use std::{
    collections::{BTreeMap, btree_map},
    fs::{self, File},
    io::{Read, Seek, SeekFrom},
    ops::Range,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard, PoisonError},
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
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

#[derive(Debug)]
pub struct VpkArchive {
    directory_path: PathBuf,
    directory_root: PathBuf,
    archive_prefix: String,
    header: VpkHeader,
    data_section_offset: u64,
    entries: BTreeMap<String, VpkEntry>,
    limits: VpkLimits,
    files: Mutex<OpenFiles>,
}

/// The files entries are read from. While the archive is held they stay open,
/// each opened once: on network storage an open costs more than reading a
/// texture. Otherwise every read opens its file and closes it again, so an
/// archive that lives as long as the app does not keep the game's files open
/// against its updater.
#[derive(Debug, Default)]
struct OpenFiles {
    holds: usize,
    sources: BTreeMap<VpkArchiveLocation, Source>,
}

/// Keeps the files an archive reads from open until it is dropped.
#[must_use]
pub(crate) struct HeldFiles<'a>(&'a VpkArchive);

impl Drop for HeldFiles<'_> {
    fn drop(&mut self) {
        let mut files = self.0.files();
        files.holds -= 1;
        if files.holds == 0 {
            files.sources.clear();
        }
    }
}

/// A file that holds entries' bytes, and its length when it was opened.
#[derive(Debug)]
struct Source {
    path: PathBuf,
    length: u64,
    file: File,
}

impl VpkArchive {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        Self::open_with_limits(path, VpkLimits::default())
    }

    pub fn open_with_limits(path: impl AsRef<Path>, limits: VpkLimits) -> Result<Self> {
        let requested_path = path.as_ref().to_path_buf();
        let directory_path = fs::canonicalize(&requested_path)
            .map_err(|error| SourceAssetError::io(&requested_path, error))?;
        let file_length = fs::metadata(&directory_path)
            .map_err(|error| SourceAssetError::io(&directory_path, error))?
            .len();
        Self::read_directory(directory_path, 0, file_length, limits)
    }

    /// A package stored whole as an entry of this one, as addons hold their 3D
    /// skybox: `None` without such an entry. All its own entries must be
    /// inside it.
    pub fn open_nested(&self, virtual_path: &str) -> Result<Option<Self>> {
        let Some(entry) = self.entry(virtual_path)? else {
            return Ok(None);
        };
        let _held = self.hold_files();
        let start = self.body_offset(entry)?;
        let (source, length) =
            self.with_source(entry, |source| Ok((source.path.clone(), source.length)))?;
        // Preloaded bytes would split the package in two.
        if !entry.preload.is_empty()
            || start
                .checked_add(entry.data_length)
                .is_none_or(|end| end > length)
        {
            return Err(SourceAssetError::EntryOutOfBounds {
                path: entry.path.clone(),
            });
        }
        // The tree inside has no checksum of its own: damage to it would read
        // as entries that were never there.
        self.verify_body(entry)?;
        let nested = Self::read_directory(source, start, entry.data_length, self.limits)?;
        if nested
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

    /// The package that occupies `file_length` bytes of `directory_path` from
    /// `start` on.
    fn read_directory(
        directory_path: PathBuf,
        start: u64,
        file_length: u64,
        limits: VpkLimits,
    ) -> Result<Self> {
        let directory_root = directory_path
            .parent()
            .ok_or_else(|| invalid_input(&directory_path, "VPK path has no parent directory"))?
            .to_path_buf();
        let archive_prefix = directory_archive_prefix(&directory_path)?;

        let mut file = File::open(&directory_path)
            .map_err(|error| SourceAssetError::io(&directory_path, error))?;
        file.seek(SeekFrom::Start(start))
            .map_err(|error| SourceAssetError::io(&directory_path, error))?;
        if file_length < VPK_V2_HEADER_SIZE {
            return Err(SourceAssetError::InvalidVpkLength {
                path: directory_path,
                declared: VPK_V2_HEADER_SIZE,
                actual: file_length,
            });
        }

        let mut raw_header = [0_u8; VPK_V2_HEADER_LENGTH];
        file.read_exact(&mut raw_header)
            .map_err(|error| SourceAssetError::io(&directory_path, error))?;
        let signature = read_header_u32(&raw_header, 0);
        if signature != VPK_SIGNATURE {
            return Err(SourceAssetError::InvalidVpkSignature {
                path: directory_path,
            });
        }
        let version = read_header_u32(&raw_header, 4);
        if version != VPK_VERSION_2 {
            return Err(SourceAssetError::UnsupportedVpkVersion {
                path: directory_path,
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
                path: directory_path,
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
        file.read_exact(&mut tree)
            .map_err(|error| SourceAssetError::io(&directory_path, error))?;
        let entries = parse_directory_tree(&tree, header.file_data_section_size, limits)?;
        let data_section_offset = VPK_V2_HEADER_SIZE
            .checked_add(u64::from(header.tree_size))
            .and_then(|offset| offset.checked_add(start))
            .ok_or(SourceAssetError::ArithmeticOverflow("inline data offset"))?;

        Ok(Self {
            directory_path,
            directory_root,
            archive_prefix,
            header,
            data_section_offset,
            entries,
            limits,
            files: Mutex::default(),
        })
    }

    pub fn directory_path(&self) -> &Path {
        &self.directory_path
    }

    pub const fn header(&self) -> VpkHeader {
        self.header
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn entries(&self) -> impl ExactSizeIterator<Item = &VpkEntry> {
        self.entries.values()
    }

    pub fn entry(&self, virtual_path: &str) -> Result<Option<&VpkEntry>> {
        let key = normalize_virtual_path(virtual_path, self.limits.max_path_length)?;
        Ok(self.entries.get(&key))
    }

    pub fn read(&self, virtual_path: &str) -> Result<Vec<u8>> {
        let entry = self.require(virtual_path)?;
        let data = self.read_range(entry, 0..entry_size(entry)?)?;
        check_crc(entry, crc32fast::hash(&data))?;
        Ok(data)
    }

    /// Bytes `range` of an entry, for a large entry of which only a part is
    /// used, such as the smaller levels of a texture. The CRC covers the whole
    /// entry, so a part goes unchecked; its bounds are still checked.
    pub(crate) fn read_part(&self, virtual_path: &str, range: Range<usize>) -> Result<Vec<u8>> {
        self.read_range(self.require(virtual_path)?, range)
    }

    fn require(&self, virtual_path: &str) -> Result<&VpkEntry> {
        let key = normalize_virtual_path(virtual_path, self.limits.max_path_length)?;
        self.entries
            .get(&key)
            .ok_or(SourceAssetError::EntryNotFound(key))
    }

    /// Bytes `range` of an entry: its preload, then its body.
    fn read_range(&self, entry: &VpkEntry, range: Range<usize>) -> Result<Vec<u8>> {
        let preload = entry.preload.len();
        let mut data = Vec::with_capacity(range.len());
        data.extend_from_slice(&entry.preload[range.start.min(preload)..range.end.min(preload)]);
        let body = range.start.saturating_sub(preload)..range.end.saturating_sub(preload);
        if !body.is_empty() {
            let filled = data.len();
            data.resize(filled + body.len(), 0);
            self.read_body(entry, body.start as u64, &mut data[filled..])?;
        }
        Ok(data)
    }

    /// Fill `into` from an entry's body, `from` bytes in.
    fn read_body(&self, entry: &VpkEntry, from: u64, into: &mut [u8]) -> Result<()> {
        let start = self
            .body_offset(entry)?
            .checked_add(from)
            .ok_or(SourceAssetError::ArithmeticOverflow("entry data range"))?;
        self.with_source(entry, |source| {
            let read = into.len() as u64;
            let end = start
                .checked_add(read)
                .ok_or(SourceAssetError::ArithmeticOverflow("entry data range"))?;
            if from.saturating_add(read) > entry.data_length || end > source.length {
                return Err(SourceAssetError::EntryOutOfBounds {
                    path: entry.path.clone(),
                });
            }
            let failed = |error| SourceAssetError::io(&source.path, error);
            source.file.seek(SeekFrom::Start(start)).map_err(failed)?;
            // A file cut short after it was opened.
            source
                .file
                .read_exact(into)
                .map_err(|error| match error.kind() {
                    std::io::ErrorKind::UnexpectedEof => SourceAssetError::EntryOutOfBounds {
                        path: entry.path.clone(),
                    },
                    _ => failed(error),
                })
        })
    }

    /// Check the CRC of an entry without preload, without holding its bytes.
    fn verify_body(&self, entry: &VpkEntry) -> Result<()> {
        let mut hash = crc32fast::Hasher::new();
        let mut chunk = vec![0; 1 << 20];
        let mut done = 0;
        while done < entry.data_length {
            let left = entry.data_length - done;
            let length = usize::try_from(left).map_or(chunk.len(), |left| left.min(chunk.len()));
            self.read_body(entry, done, &mut chunk[..length])?;
            hash.update(&chunk[..length]);
            done += length as u64;
        }
        check_crc(entry, hash.finalize())
    }

    /// Where an entry's body starts in its file.
    fn body_offset(&self, entry: &VpkEntry) -> Result<u64> {
        match entry.archive {
            VpkArchiveLocation::Inline => self
                .data_section_offset
                .checked_add(entry.offset)
                .ok_or(SourceAssetError::ArithmeticOverflow("inline entry offset")),
            VpkArchiveLocation::External(_) => Ok(entry.offset),
        }
    }

    /// Keep the files this archive reads from open for a unit of work, such as
    /// a build, that reads many entries.
    pub(crate) fn hold_files(&self) -> HeldFiles<'_> {
        self.files().holds += 1;
        HeldFiles(self)
    }

    #[cfg(test)]
    pub(crate) fn open_files(&self) -> usize {
        self.files().sources.len()
    }

    fn files(&self) -> MutexGuard<'_, OpenFiles> {
        self.files.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Run `use_source` on the file that holds an entry's body, opened for it
    /// or, while the archive is held, kept open from an earlier read.
    fn with_source<T>(
        &self,
        entry: &VpkEntry,
        use_source: impl FnOnce(&mut Source) -> Result<T>,
    ) -> Result<T> {
        let mut files = self.files();
        if files.holds == 0 {
            drop(files);
            return use_source(&mut self.open_source(entry)?);
        }
        // Every read seeks first, so a panic cannot leave a file in a state
        // that matters.
        let source = match files.sources.entry(entry.archive) {
            btree_map::Entry::Occupied(source) => source.into_mut(),
            btree_map::Entry::Vacant(slot) => slot.insert(self.open_source(entry)?),
        };
        use_source(source)
    }

    fn open_source(&self, entry: &VpkEntry) -> Result<Source> {
        let path = match entry.archive {
            VpkArchiveLocation::Inline => self.directory_path.clone(),
            VpkArchiveLocation::External(index) => {
                self.external_archive_path(index, &entry.path)?
            }
        };
        let file = File::open(&path).map_err(|error| SourceAssetError::io(&path, error))?;
        let length = file
            .metadata()
            .map_err(|error| SourceAssetError::io(&path, error))?
            .len();
        Ok(Source { path, length, file })
    }

    fn external_archive_path(&self, index: u16, entry: &str) -> Result<PathBuf> {
        let candidate = self
            .directory_root
            .join(format!("{}_{index:03}.vpk", self.archive_prefix));
        let canonical = fs::canonicalize(&candidate)
            .map_err(|error| SourceAssetError::io(&candidate, error))?;
        if canonical.parent() != Some(self.directory_root.as_path()) {
            return Err(SourceAssetError::ArchiveOutsideDirectory {
                entry: entry.to_owned(),
            });
        }
        Ok(canonical)
    }
}

fn entry_size(entry: &VpkEntry) -> Result<usize> {
    usize::try_from(entry.total_size())
        .map_err(|_| SourceAssetError::ArithmeticOverflow("entry allocation"))
}

fn check_crc(entry: &VpkEntry, actual: u32) -> Result<()> {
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
        assert_eq!(outer.open_files(), 0);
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
        let held = archive.hold_files();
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
        // Cut short after it was opened, and when it is opened again.
        assert!(matches!(
            archive.read("resource/overviews/de_safe.txt"),
            Err(SourceAssetError::EntryOutOfBounds { .. })
        ));
        drop(held);
        assert!(matches!(
            archive.read("resource/overviews/de_safe.txt"),
            Err(SourceAssetError::EntryOutOfBounds { .. })
        ));
    }

    #[test]
    fn keeps_its_files_open_only_while_held() {
        let directory = tempdir().expect("create temp directory");
        let vpk_path = directory.path().join("pak01_dir.vpk");
        write_vpk(
            &vpk_path,
            &[
                TestEntry::new("a.txt", b"", b"a", TestLocation::Inline),
                TestEntry::new("b.txt", b"", b"b", TestLocation::External(0)),
            ],
        );
        let archive = VpkArchive::open(&vpk_path).expect("open VPK");
        let read_both = || {
            assert_eq!(archive.read("a.txt").expect("inline"), b"a");
            assert_eq!(archive.read("b.txt").expect("external"), b"b");
        };
        read_both();
        assert_eq!(archive.open_files(), 0);

        let first = archive.hold_files();
        read_both();
        assert_eq!(archive.open_files(), 2);
        let second = archive.hold_files();
        drop(first);
        read_both();
        assert_eq!(archive.open_files(), 2);
        drop(second);
        assert_eq!(archive.open_files(), 0);
    }

    #[test]
    fn reads_parts_of_entries_across_preload_and_body() {
        let directory = tempdir().expect("create temp directory");
        let vpk_path = directory.path().join("pak01_dir.vpk");
        let name = "materials/a/b.vtex_c";
        write_vpk(
            &vpk_path,
            &[TestEntry::new(
                name,
                b"head",
                b"0123456789",
                TestLocation::External(1),
            )],
        );
        let archive = VpkArchive::open(&vpk_path).expect("open VPK");
        for (range, expected) in [
            (0..2, &b"he"[..]),
            (2..7, b"ad012"),
            (5..9, b"1234"),
            (0..14, b"head0123456789"),
            (3..3, b""),
        ] {
            assert_eq!(
                archive.read_part(name, range.clone()).expect("part"),
                expected,
                "{range:?}"
            );
        }
        assert!(matches!(
            archive.read_part(name, 10..15),
            Err(SourceAssetError::EntryOutOfBounds { .. })
        ));
        assert!(matches!(
            archive.read_part("materials/a/c.vtex_c", 0..1),
            Err(SourceAssetError::EntryNotFound(_))
        ));

        // A part is not checked against the entry's CRC; the whole is.
        let chunk = directory.path().join("pak01_001.vpk");
        let mut damaged = fs::read(&chunk).expect("chunk");
        *damaged.last_mut().expect("body") ^= 1;
        fs::write(&chunk, damaged).expect("damage");
        let archive = VpkArchive::open(&vpk_path).expect("open VPK");
        assert_eq!(archive.read_part(name, 0..6).expect("part"), b"head01");
        assert!(matches!(
            archive.read(name),
            Err(SourceAssetError::CrcMismatch { .. })
        ));
    }

    #[test]
    fn shares_an_archive_between_threads() {
        fn shared<T: Send + Sync>() {}
        shared::<VpkArchive>();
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
