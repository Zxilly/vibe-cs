use std::{
    collections::HashMap,
    fs::File,
    io::Read as _,
    path::{Path, PathBuf},
    sync::{Arc, Mutex as StdMutex, OnceLock, Weak},
    time::SystemTime,
};

use sha2::{Digest as _, Sha256};
use uuid::Uuid;
use vibe_cs_domain::{DemoRecord, DomainError};

const MAXIMUM_RECORDING_DEMO_BYTES: u64 = 8 * 1024 * 1024 * 1024;

#[derive(Debug)]
pub(super) struct VerifiedRecordingDemo {
    demo_id: Uuid,
    path: PathBuf,
    expected_sha256: String,
    length: u64,
    modified: Option<SystemTime>,
    file: File,
}

type RecordingDemoGuardCache = HashMap<(Uuid, PathBuf, String), Weak<VerifiedRecordingDemo>>;

fn recording_demo_guard_cache() -> &'static StdMutex<RecordingDemoGuardCache> {
    static CACHE: OnceLock<StdMutex<RecordingDemoGuardCache>> = OnceLock::new();
    CACHE.get_or_init(|| StdMutex::new(HashMap::new()))
}

#[cfg(test)]
pub(super) fn recording_demo_hash_passes() -> &'static StdMutex<HashMap<PathBuf, usize>> {
    static HASH_PASSES: OnceLock<StdMutex<HashMap<PathBuf, usize>>> = OnceLock::new();
    HASH_PASSES.get_or_init(|| StdMutex::new(HashMap::new()))
}

fn recording_demo_guard_key(
    demo: &DemoRecord,
    path: &Path,
) -> Result<(Uuid, PathBuf, String), DomainError> {
    let expected = demo
        .content_sha256
        .as_deref()
        .filter(|value| value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .ok_or_else(|| {
            DomainError::DependencyUnavailable(
                "this Demo must be reimported before recording can bind its content hash"
                    .to_owned(),
            )
        })?;
    Ok((demo.id, path.to_path_buf(), expected.to_ascii_lowercase()))
}

pub(super) fn register_recording_demo_guard(guard: &Arc<VerifiedRecordingDemo>) {
    let key = (
        guard.demo_id,
        guard.path.clone(),
        guard.expected_sha256.clone(),
    );
    let mut cache = recording_demo_guard_cache()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    cache.retain(|_, candidate| candidate.strong_count() > 0);
    cache.insert(key, Arc::downgrade(guard));
}

pub(super) async fn acquire_recording_demo_guard(
    demo: &DemoRecord,
    path: &Path,
) -> Result<Arc<VerifiedRecordingDemo>, DomainError> {
    let key = recording_demo_guard_key(demo, path)?;
    if let Some(guard) = recording_demo_guard_cache()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(&key)
        .and_then(Weak::upgrade)
    {
        guard.verify_path_identity()?;
        return Ok(guard);
    }
    let demo_id = demo.id;
    let path = path.to_path_buf();
    let expected_sha256 = key.2;
    tokio::task::spawn_blocking(move || {
        VerifiedRecordingDemo::open(demo_id, path, expected_sha256).map(Arc::new)
    })
    .await
    .map_err(|error| DomainError::Internal(format!("recording Demo guard task failed: {error}")))?
}

impl VerifiedRecordingDemo {
    fn open(demo_id: Uuid, path: PathBuf, expected_sha256: String) -> Result<Self, DomainError> {
        reject_link_or_reparse(&path)?;
        let mut file = open_recording_demo_read_only(&path).map_err(|error| {
            DomainError::InvalidInput(format!("unable to open recording Demo: {error}"))
        })?;
        let metadata = file.metadata().map_err(|error| {
            DomainError::InvalidInput(format!("unable to inspect recording Demo: {error}"))
        })?;
        if !metadata.is_file() || metadata.len() > MAXIMUM_RECORDING_DEMO_BYTES {
            return Err(DomainError::InvalidInput(
                "recording Demo must be a bounded regular non-link file".to_owned(),
            ));
        }
        let modified = metadata.modified().ok();
        #[cfg(test)]
        {
            let mut passes = recording_demo_hash_passes()
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            *passes.entry(path.clone()).or_default() += 1;
        }
        let mut hash = Sha256::new();
        let mut buffer = vec![0_u8; 64 * 1024].into_boxed_slice();
        let mut total = 0_u64;
        loop {
            let count = file.read(&mut buffer).map_err(|error| {
                DomainError::InvalidInput(format!("unable to read recording Demo: {error}"))
            })?;
            if count == 0 {
                break;
            }
            total = total.checked_add(count as u64).ok_or_else(|| {
                DomainError::InvalidInput("recording Demo size overflowed".to_owned())
            })?;
            if total > metadata.len() || total > MAXIMUM_RECORDING_DEMO_BYTES {
                return Err(DomainError::Conflict(
                    "recording Demo changed while its content was verified".to_owned(),
                ));
            }
            hash.update(&buffer[..count]);
        }
        if total != metadata.len()
            || !hex::encode(hash.finalize()).eq_ignore_ascii_case(&expected_sha256)
        {
            return Err(DomainError::Conflict(
                "recording Demo content no longer matches its analyzed fingerprint".to_owned(),
            ));
        }
        let guard = Self {
            demo_id,
            path,
            expected_sha256,
            length: metadata.len(),
            modified,
            file,
        };
        guard.verify_path_identity()?;
        Ok(guard)
    }

    fn verify_path_identity(&self) -> Result<(), DomainError> {
        reject_link_or_reparse(&self.path)?;
        let open_handle = same_file::Handle::from_file(self.file.try_clone().map_err(|error| {
            DomainError::Conflict(format!("unable to clone verified Demo handle: {error}"))
        })?)
        .map_err(|error| {
            DomainError::Conflict(format!("unable to identify verified Demo handle: {error}"))
        })?;
        let named_handle = same_file::Handle::from_path(&self.path).map_err(|error| {
            DomainError::Conflict(format!(
                "recording Demo path is no longer available: {error}"
            ))
        })?;
        reject_link_or_reparse(&self.path)?;
        let metadata = self.file.metadata().map_err(|error| {
            DomainError::Conflict(format!("unable to re-inspect verified Demo: {error}"))
        })?;
        if open_handle != named_handle
            || metadata.len() != self.length
            || metadata.modified().ok() != self.modified
        {
            return Err(DomainError::Conflict(
                "recording Demo changed after its content was verified".to_owned(),
            ));
        }
        Ok(())
    }
}

fn reject_link_or_reparse(path: &Path) -> Result<(), DomainError> {
    let metadata = std::fs::symlink_metadata(path).map_err(|error| {
        DomainError::InvalidInput(format!("unable to inspect recording Demo: {error}"))
    })?;
    if !metadata.is_file()
        || metadata.file_type().is_symlink()
        || metadata.len() > MAXIMUM_RECORDING_DEMO_BYTES
    {
        return Err(DomainError::InvalidInput(
            "recording Demo must be a bounded regular non-link file".to_owned(),
        ));
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(DomainError::InvalidInput(
                "recording Demo must not be a Windows reparse point".to_owned(),
            ));
        }
    }
    Ok(())
}

fn open_recording_demo_read_only(path: &Path) -> std::io::Result<File> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        const FILE_SHARE_READ: u32 = 0x0000_0001;
        options.share_mode(FILE_SHARE_READ);
    }
    options.open(path)
}

pub(crate) async fn verify_recording_demo_content(
    demo: &DemoRecord,
    path: &Path,
) -> Result<(), DomainError> {
    let guard = acquire_recording_demo_guard(demo, path).await?;
    register_recording_demo_guard(&guard);
    guard.verify_path_identity()
}
