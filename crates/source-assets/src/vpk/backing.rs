use std::{
    fs::File,
    io,
    path::PathBuf,
    sync::{Arc, Mutex, PoisonError},
};

use crate::{Result, SourceAssetError};

use super::VpkEntry;

/// A package file held open for positional reads, which several threads may
/// make at once. On a shared folder each open is a round trip that costs
/// far more than a read, so an archive opens each of its files once.
#[derive(Debug)]
pub(super) struct BackingFile {
    pub(super) path: PathBuf,
    file: File,
    /// As found on opening; a file that shrinks later fails its reads.
    pub(super) length: u64,
}

impl BackingFile {
    pub(super) fn open(path: PathBuf) -> Result<Self> {
        let file = File::open(&path).map_err(|error| SourceAssetError::io(&path, error))?;
        let length = file
            .metadata()
            .map_err(|error| SourceAssetError::io(&path, error))?
            .len();
        Ok(Self { path, file, length })
    }

    /// Fill `buffer` from `offset` on; a file that ends first is
    /// [`io::ErrorKind::UnexpectedEof`].
    pub(super) fn read_exact_at(&self, mut buffer: &mut [u8], mut offset: u64) -> io::Result<()> {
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
    pub(super) fn check_body(&self, start: u64, entry: &VpkEntry) -> Result<()> {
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
    pub(super) fn read_entry(&self, buffer: &mut [u8], start: u64, entry: &VpkEntry) -> Result<()> {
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

// Browser workers supply virtual resources instead of a seekable file.
#[cfg(not(any(unix, windows)))]
fn read_at(_file: &File, _buffer: &mut [u8], _offset: u64) -> io::Result<usize> {
    Err(io::ErrorKind::Unsupported.into())
}

/// A file of a package, opened when an entry is first read from it and held
/// until the archive is dropped.
pub(super) type FileSlot = Mutex<Option<Arc<BackingFile>>>;

/// The file of `slot`, opened at `path` if it is not yet. Only reads of the
/// same file wait for its opening.
pub(super) fn held(
    slot: &FileSlot,
    path: impl FnOnce() -> Result<PathBuf>,
) -> Result<Arc<BackingFile>> {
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
pub(super) fn verify_body(file: &BackingFile, start: u64, entry: &VpkEntry) -> Result<()> {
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
