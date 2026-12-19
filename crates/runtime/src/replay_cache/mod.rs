//! Bounded replay documents and their encoded ARPL responses.

mod disk;
mod document;
mod identity;
mod indexed;
#[cfg(test)]
mod tests;
mod validation;
mod wire;

use std::{future::Future, path::Path, sync::Arc};

use bytes::Bytes;
use tokio::sync::Mutex;
use vibe_cs_application::{ReplayCacheMetadata, ReplayCacheState, ReplayPayload};
use vibe_cs_domain::{DemoRecord, DomainError, MatchAnalysis, ReplayArtifact};

use self::{
    disk::{Disk, LockedDisk},
    document::{CacheDocument, Lookup, read_cached},
    identity::CacheIdentity,
    validation::validate_generated_artifact,
};

// Dense source snapshots are larger than their dictionary/delta-compressed wire.
const MAXIMUM_CACHE_FILE_BYTES: u64 = 512 * 1024 * 1024;
const CACHE_BUFFER_BYTES: usize = 256 * 1024;
const CACHE_FILE_EXTENSION: &str = "mpk";
const WIRE_CACHE_FILE_EXTENSION: &str = "arpl";

#[derive(Debug)]
pub(crate) struct ReplayCache {
    disk: Arc<Mutex<Disk>>,
    /// Most recently served match. RAM hits do not wait for unrelated disk work.
    wire_cache: Mutex<Option<(String, Bytes)>>,
}

impl ReplayCache {
    pub(crate) fn new(root: impl AsRef<Path>) -> Self {
        let root = root.as_ref();
        Self {
            disk: Arc::new(Mutex::new(Disk::new(root))),
            wire_cache: Mutex::new(None),
        }
    }

    pub(crate) async fn resolve<F, Fut>(
        &self,
        demo: &DemoRecord,
        analysis: &MatchAnalysis,
        generate: F,
    ) -> Result<ReplayPayload, DomainError>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<ReplayArtifact, DomainError>>,
    {
        let Some(identity) = CacheIdentity::for_demo(demo, analysis)? else {
            return bypass(generate().await?);
        };
        self.lock_disk()
            .await
            .resolve_document(identity, None, generate)
            .await
    }

    pub(crate) async fn resolve_frames<F, Fut>(
        &self,
        demo: &DemoRecord,
        analysis: &MatchAnalysis,
        start: u64,
        end: u64,
        generate: F,
    ) -> Result<Vec<vibe_cs_domain::ReplayFrame>, DomainError>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<ReplayArtifact, DomainError>>,
    {
        if end < start {
            return Err(DomainError::InvalidInput(
                "invalid replay interval".to_owned(),
            ));
        }
        let identity = CacheIdentity::for_demo(demo, analysis)?.ok_or_else(|| {
            DomainError::DependencyUnavailable("missing replay fingerprint".to_owned())
        })?;
        Ok(self
            .lock_disk()
            .await
            .resolve_document(identity, Some((start, end)), generate)
            .await?
            .frames)
    }

    pub(crate) async fn try_read_cached_frames(
        &self,
        demo: &DemoRecord,
        analysis: &MatchAnalysis,
        start: u64,
        end: u64,
    ) -> Result<Option<Vec<vibe_cs_domain::ReplayFrame>>, DomainError> {
        if end < start {
            return Err(DomainError::InvalidInput(
                "invalid replay interval".to_owned(),
            ));
        }
        let Some(identity) = CacheIdentity::for_demo(demo, analysis)? else {
            return Ok(None);
        };
        let lookup = self
            .lock_disk()
            .await
            .run("read", move |dir| {
                read_cached(dir, identity, Some((start, end)))
            })
            .await?;
        match lookup {
            Lookup::Hit(payload) => Ok(Some(payload.frames)),
            Lookup::Miss { .. } => Ok(None),
        }
    }
}

impl LockedDisk {
    async fn resolve_document<F, Fut>(
        &self,
        identity: CacheIdentity,
        window: Option<(u64, u64)>,
        generate: F,
    ) -> Result<ReplayPayload, DomainError>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<ReplayArtifact, DomainError>>,
    {
        match self
            .run("read", move |dir| read_cached(dir, identity, window))
            .await?
        {
            Lookup::Hit(payload) => Ok(payload),
            Lookup::Miss {
                identity,
                name,
                repaired,
            } => {
                let artifact = generate().await?;
                validate_generated_artifact(&artifact)?;
                let document = CacheDocument::new(identity, artifact);
                self.run("write", move |dir| document.publish(dir, &name, repaired))
                    .await
            }
        }
    }
}

fn bypass(artifact: ReplayArtifact) -> Result<ReplayPayload, DomainError> {
    validate_generated_artifact(&artifact)?;
    Ok(ReplayPayload {
        he_detonations: artifact.he_detonations,
        bullet_traces: artifact.bullet_traces,
        hurt_events: artifact.hurt_events,
        death_events: artifact.death_events,
        grenade_throw_events: artifact.grenade_throw_events,
        frames: artifact.frames,
        fidelity: artifact.fidelity,
        cache: ReplayCacheMetadata {
            state: ReplayCacheState::Bypassed,
            key: None,
            bytes: 0,
            generated_at: None,
            repaired: false,
            reason: Some("demo content hash is unavailable".to_owned()),
        },
    })
}
