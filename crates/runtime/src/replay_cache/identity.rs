use sha2::{Digest, Sha256};
use vibe_cs_domain::{DemoRecord, DomainError, MatchAnalysis};

use super::MAXIMUM_CACHE_FILE_BYTES;

pub(super) struct CacheIdentity {
    pub(super) key: String,
    pub(super) content_sha256: String,
    pub(super) analysis_sha256: String,
}

impl CacheIdentity {
    pub(super) fn for_demo(
        demo: &DemoRecord,
        analysis: &MatchAnalysis,
    ) -> Result<Option<Self>, DomainError> {
        let Some(content_sha256) = normalized_sha256(demo.content_sha256.as_deref()) else {
            return Ok(None);
        };
        let analysis_sha256 = analysis_digest(analysis)?;
        let key = Sha256::new()
            .chain_update(b"replay-cache-v21\0")
            .chain_update(&content_sha256)
            .chain_update(b"\0")
            .chain_update(&analysis_sha256)
            .finalize();
        Ok(Some(Self {
            key: hex::encode(key),
            content_sha256,
            analysis_sha256,
        }))
    }
}

#[derive(Debug)]
struct BoundedHashWriter {
    hasher: Sha256,
    written: u64,
}

impl std::io::Write for BoundedHashWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let byte_count = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        if self.written.saturating_add(byte_count) > MAXIMUM_CACHE_FILE_BYTES {
            return Err(std::io::Error::other(
                "analysis exceeds the replay cache hashing limit",
            ));
        }
        self.hasher.update(bytes);
        self.written = self.written.saturating_add(byte_count);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn normalized_sha256(value: Option<&str>) -> Option<String> {
    let value = value?.trim();
    (value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then(|| value.to_ascii_lowercase())
}

fn analysis_digest(analysis: &MatchAnalysis) -> Result<String, DomainError> {
    let mut writer = BoundedHashWriter {
        hasher: Sha256::new(),
        written: 0,
    };
    serde_json::to_writer(&mut writer, analysis).map_err(|error| {
        if error.is_io() {
            DomainError::InvalidInput("analysis exceeds the replay cache hashing limit".to_owned())
        } else {
            DomainError::Internal(format!("unable to hash analysis: {error}"))
        }
    })?;
    Ok(hex::encode(writer.hasher.finalize()))
}
