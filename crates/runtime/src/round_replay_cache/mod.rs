#[cfg(test)]
mod tests;
mod validation;

use std::{future::Future, path::PathBuf, sync::Arc};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::Mutex;
use vibe_cs_domain::{DomainError, RoundReplayArtifact, RoundReplayRequest};

use validation::validate_artifact;

const MAXIMUM_ENTRY_BYTES: u64 = 128 * 1024 * 1024;
const MAXIMUM_CACHE_BYTES: u64 = 512 * 1024 * 1024;
const MAXIMUM_CACHE_ENTRIES: usize = 128;

#[derive(Debug, Clone)]
pub(crate) struct RoundReplayCache {
    root: PathBuf,
    gate: Arc<Mutex<()>>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CacheDocument {
    key: String,
    generated_at: DateTime<Utc>,
    artifact: RoundReplayArtifact,
}

impl RoundReplayCache {
    pub(crate) fn new(root: PathBuf) -> Self {
        Self {
            root,
            gate: Arc::new(Mutex::new(())),
        }
    }

    pub(crate) async fn resolve<F, Fut>(
        &self,
        request: &RoundReplayRequest,
        generate: F,
    ) -> Result<RoundReplayArtifact, DomainError>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<RoundReplayArtifact, DomainError>>,
    {
        let _guard = self.gate.lock().await;
        tokio::fs::create_dir_all(&self.root)
            .await
            .map_err(|error| {
                DomainError::Internal(format!("unable to create round replay cache: {error}"))
            })?;
        let key = cache_key(request)?;
        let path = self.root.join(format!("{key}.round.mpk"));
        let mut repaired = false;
        if path.is_file() {
            if let Ok(artifact) = read_document(&path, &key, request).await {
                return Ok(artifact);
            }
            tokio::fs::remove_file(&path).await.map_err(|error| {
                DomainError::CleanupFailed(format!(
                    "corrupt round replay cache entry could not be removed: {error}"
                ))
            })?;
            repaired = true;
        }
        let artifact = generate().await?;
        validate_artifact(&artifact, request)?;
        let document = CacheDocument {
            key: key.clone(),
            generated_at: Utc::now(),
            artifact,
        };
        let mut bytes = Vec::new();
        vibe_cs_demo::worker_protocol::write_message(&mut bytes, MAXIMUM_ENTRY_BYTES, &document)
            .map_err(|error| {
                DomainError::Internal(format!("unable to encode round replay cache: {error}"))
            })?;
        let temporary = self
            .root
            .join(format!(".{key}.{}.partial", uuid::Uuid::new_v4()));
        let mut file = tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
            .await
            .map_err(|error| {
                DomainError::Internal(format!(
                    "unable to create round replay cache entry: {error}"
                ))
            })?;
        let write_result = async {
            file.write_all(&bytes).await?;
            file.flush().await?;
            file.sync_all().await
        }
        .await;
        drop(file);
        if let Err(error) = write_result {
            let _ = tokio::fs::remove_file(&temporary).await;
            return Err(DomainError::Internal(format!(
                "unable to persist round replay cache: {error}"
            )));
        }
        if let Err(error) = tokio::fs::rename(&temporary, &path).await {
            let _ = tokio::fs::remove_file(&temporary).await;
            return Err(DomainError::Internal(format!(
                "unable to publish round replay cache: {error}"
            )));
        }
        prune(&self.root, &path).await?;
        let artifact = document.artifact;
        if repaired {
            tracing::warn!(%key, "repaired a corrupt selected-round replay cache entry");
        }
        Ok(artifact)
    }
}

fn cache_key(request: &RoundReplayRequest) -> Result<String, DomainError> {
    let bytes = serde_json::to_vec(request).map_err(|error| {
        DomainError::Internal(format!("unable to encode round replay key: {error}"))
    })?;
    let mut digest = Sha256::new();
    digest.update(b"round-replay-contract\0");
    digest.update(vibe_cs_demo::ROUND_REPLAY_SAMPLING_CONTRACT_VERSION.to_le_bytes());
    digest.update(bytes);
    Ok(hex::encode(digest.finalize()))
}

async fn read_document(
    path: &PathBuf,
    key: &str,
    request: &RoundReplayRequest,
) -> Result<RoundReplayArtifact, DomainError> {
    let metadata = tokio::fs::metadata(path)
        .await
        .map_err(|error| DomainError::Internal(error.to_string()))?;
    if !metadata.is_file() || metadata.len() == 0 || metadata.len() > MAXIMUM_ENTRY_BYTES {
        return Err(DomainError::InvalidInput(
            "invalid round replay cache entry".to_owned(),
        ));
    }
    let mut bytes = Vec::with_capacity(usize::try_from(metadata.len()).unwrap_or(0));
    tokio::fs::File::open(path)
        .await
        .map_err(|error| DomainError::Internal(error.to_string()))?
        .take(MAXIMUM_ENTRY_BYTES + 1)
        .read_to_end(&mut bytes)
        .await
        .map_err(|error| DomainError::Internal(error.to_string()))?;
    let document: CacheDocument =
        vibe_cs_demo::worker_protocol::read_message(bytes.as_slice(), MAXIMUM_ENTRY_BYTES)
            .map_err(|error| {
                DomainError::InvalidInput(format!("invalid round replay cache data: {error}"))
            })?;
    if document.key != key {
        return Err(DomainError::InvalidInput(
            "round replay cache key mismatch".to_owned(),
        ));
    }
    validate_artifact(&document.artifact, request)?;
    Ok(document.artifact)
}

async fn prune(root: &PathBuf, protected: &PathBuf) -> Result<(), DomainError> {
    let mut directory = tokio::fs::read_dir(root)
        .await
        .map_err(|error| DomainError::Internal(error.to_string()))?;
    let mut entries = Vec::new();
    while let Some(entry) = directory
        .next_entry()
        .await
        .map_err(|error| DomainError::Internal(error.to_string()))?
    {
        let path = entry.path();
        if path.extension().and_then(|value| value.to_str()) != Some("mpk") {
            continue;
        }
        let metadata = entry
            .metadata()
            .await
            .map_err(|error| DomainError::Internal(error.to_string()))?;
        if metadata.is_file() {
            entries.push((path, metadata.len(), metadata.modified().ok()));
        }
    }
    entries.sort_by_key(|(_, _, modified)| *modified);
    let mut bytes = entries
        .iter()
        .fold(0_u64, |total, (_, size, _)| total.saturating_add(*size));
    let mut count = entries.len();
    for (path, size, _) in entries {
        if count <= MAXIMUM_CACHE_ENTRIES && bytes <= MAXIMUM_CACHE_BYTES {
            break;
        }
        if path == *protected {
            continue;
        }
        tokio::fs::remove_file(&path).await.map_err(|error| {
            DomainError::CleanupFailed(format!("unable to prune round replay cache: {error}"))
        })?;
        count = count.saturating_sub(1);
        bytes = bytes.saturating_sub(size);
    }
    Ok(())
}
