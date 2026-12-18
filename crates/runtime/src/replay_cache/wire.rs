use std::{
    ffi::OsStr,
    future::Future,
    io::{ErrorKind, Read as _, Write as _},
};

use bytes::Bytes;
use cap_std::fs::Dir;
use vibe_cs_application::{REPLAY_WIRE_HEADER, ReplayPayload, encode_replay_binary};
use vibe_cs_domain::{DemoRecord, DomainError, MatchAnalysis, ReplayArtifact};

use super::{
    ReplayCache, WIRE_CACHE_FILE_EXTENSION,
    disk::{cache_io_error, prune},
    identity::CacheIdentity,
};
use crate::cache_directory::{
    capability_file_matches_name, open_verified_plain_file, remove_verified_file, write_atomic,
};

const MAXIMUM_WIRE_CACHE_BYTES: u64 = 128 * 1024 * 1024;

impl ReplayCache {
    async fn memory_hit(&self, key: &str) -> Option<Bytes> {
        self.wire_cache
            .lock()
            .await
            .as_ref()
            .filter(|(cached_key, _)| cached_key == key)
            .map(|(_, bytes)| bytes.clone())
    }

    /// Read ARPL directly, without deserializing the much larger dense document.
    pub(crate) async fn resolve_binary<F, Fut>(
        &self,
        demo: &DemoRecord,
        analysis: &MatchAnalysis,
        generate: F,
    ) -> Result<Bytes, DomainError>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<ReplayArtifact, DomainError>>,
    {
        let Some(identity) = CacheIdentity::for_demo(demo, analysis)? else {
            let payload = super::bypass(generate().await?)?;
            let (_, bytes) = encode(payload).await?;
            return Ok(bytes);
        };
        if let Some(bytes) = self.memory_hit(&identity.key).await {
            return Ok(bytes);
        }

        // A previous waiter may have filled the slot. Serialize misses through
        // publication so they cannot duplicate encoding or repopulate after clear.
        let disk = self.lock_disk().await;
        if let Some(bytes) = self.memory_hit(&identity.key).await {
            return Ok(bytes);
        }
        let name = format!("{}.{WIRE_CACHE_FILE_EXTENSION}", identity.key);
        let (name, cached) = disk
            .run("wire read", move |dir| {
                let bytes = read_cached_wire(dir, &name)?;
                Ok((name, bytes))
            })
            .await?;
        let (key, bytes) = if let Some(bytes) = cached {
            (identity.key, bytes)
        } else {
            let payload = disk.resolve_document(identity, None, generate).await?;
            let (key, bytes) = encode(payload).await?;
            let key = key.expect("cached replay has a key");
            disk.run("wire write", move |dir| {
                write_atomic(dir, &name, &key, |file| {
                    file.write_all(&bytes)
                        .map_err(|error| cache_io_error("write wire entry", &error))
                })?;
                prune(dir, OsStr::new(&name))?;
                Ok((key, bytes))
            })
            .await?
        };
        *self.wire_cache.lock().await = Some((key, bytes.clone()));
        Ok(bytes)
    }
}

async fn encode(payload: ReplayPayload) -> Result<(Option<String>, Bytes), DomainError> {
    tokio::task::spawn_blocking(move || {
        // Cache metadata is encoded too. Move the key out only after encoding,
        // and release the dense frames before publishing the wire file.
        let bytes = encode_replay_binary(&payload)?;
        Ok((payload.cache.key, Bytes::from(bytes)))
    })
    .await
    .map_err(|error| DomainError::Internal(format!("replay encoder task failed: {error}")))?
}

fn read_cached_wire(directory: &Dir, name: &str) -> Result<Option<Bytes>, DomainError> {
    let (file, metadata) = match open_verified_plain_file(directory, name) {
        Ok(value) => value,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(cache_io_error("open wire entry", &error)),
    };
    let len = metadata.len();
    if !(16..=MAXIMUM_WIRE_CACHE_BYTES).contains(&len) {
        let _ = remove_verified_file(directory, name, &file);
        return Ok(None);
    }
    // Detect growth after metadata inspection without an unbounded read.
    let mut bytes = Vec::with_capacity(usize::try_from(len + 1).unwrap_or(0));
    if (&file).take(len + 1).read_to_end(&mut bytes).is_err()
        || bytes.len() as u64 != len
        || !bytes.starts_with(REPLAY_WIRE_HEADER)
    {
        let _ = remove_verified_file(directory, name, &file);
        return Ok(None);
    }
    if !capability_file_matches_name(directory, name, &file)
        .map_err(|error| cache_io_error("verify wire entry", &error))?
    {
        return Err(DomainError::Conflict(
            "replay wire entry changed while it was read".to_owned(),
        ));
    }
    Ok(Some(Bytes::from(bytes)))
}
