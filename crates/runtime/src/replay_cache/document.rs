use std::io::{BufReader, BufWriter, ErrorKind, Write as _};

use cap_std::fs::Dir;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use vibe_cs_application::{ReplayCacheMetadata, ReplayCacheState, ReplayPayload};

use vibe_cs_domain::{DomainError, ReplayArtifact, ReplayFidelityMetadata, ReplayFrame};

use super::{
    CACHE_BUFFER_BYTES, CACHE_FILE_EXTENSION,
    disk::{cache_io_error, prune},
    identity::CacheIdentity,
    indexed::{Chunk, read_indexed, write_indexed},
    validation::{combat_events_are_valid, fidelity_is_valid, frames_are_valid},
};
use crate::cache_directory::{
    capability_file_matches_name, open_verified_plain_file, remove_verified_file, write_atomic,
};

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CacheDocument {
    he_detonations: Vec<vibe_cs_domain::ReplayHeDetonation>,
    bullet_traces: Vec<vibe_cs_domain::ReplayBulletTrace>,
    hurt_events: Vec<vibe_cs_domain::ReplayHurtEvent>,
    death_events: Vec<vibe_cs_domain::ReplayDeathEvent>,
    grenade_throw_events: Vec<vibe_cs_domain::ReplayGrenadeThrowEvent>,
    key: String,
    content_sha256: String,
    analysis_sha256: String,
    generated_at: DateTime<Utc>,
    pub(super) frame_count: usize,
    pub(super) chunks: Vec<Chunk>,
    pub(super) fidelity: ReplayFidelityMetadata,
    #[serde(skip)]
    pub(super) frames: Vec<ReplayFrame>,
}

impl CacheDocument {
    pub(super) fn new(identity: CacheIdentity, artifact: ReplayArtifact) -> Self {
        Self {
            he_detonations: artifact.he_detonations,
            bullet_traces: artifact.bullet_traces,
            hurt_events: artifact.hurt_events,
            death_events: artifact.death_events,
            grenade_throw_events: artifact.grenade_throw_events,
            key: identity.key,
            content_sha256: identity.content_sha256,
            analysis_sha256: identity.analysis_sha256,
            generated_at: Utc::now(),
            frame_count: artifact.frames.len(),
            chunks: Vec::new(),
            fidelity: artifact.fidelity,
            frames: artifact.frames,
        }
    }

    fn into_payload(self, state: ReplayCacheState, bytes: u64, repaired: bool) -> ReplayPayload {
        ReplayPayload {
            he_detonations: self.he_detonations,
            bullet_traces: self.bullet_traces,
            hurt_events: self.hurt_events,
            death_events: self.death_events,
            grenade_throw_events: self.grenade_throw_events,
            frames: self.frames,
            fidelity: self.fidelity,
            cache: ReplayCacheMetadata {
                state,
                key: Some(self.key),
                bytes,
                generated_at: Some(self.generated_at),
                repaired,
                reason: None,
            },
        }
    }

    pub(super) fn publish(
        mut self,
        directory: &Dir,
        name: &str,
        repaired: bool,
    ) -> Result<ReplayPayload, DomainError> {
        let bytes = write_atomic(directory, name, &self.key.clone(), |file| {
            let mut writer = BufWriter::with_capacity(CACHE_BUFFER_BYTES, file);
            write_indexed(&mut writer, &mut self)
                .map_err(|error| cache_io_error("encode entry", &error))?;
            writer
                .flush()
                .map_err(|error| cache_io_error("write entry", &error))
        })?;
        prune(directory, name.as_ref())?;
        Ok(self.into_payload(ReplayCacheState::Generated, bytes, repaired))
    }
}

pub(super) enum Lookup {
    Hit(ReplayPayload),
    Miss {
        identity: CacheIdentity,
        name: String,
        repaired: bool,
    },
}

pub(super) fn read_cached(
    directory: &Dir,
    identity: CacheIdentity,
    window: Option<(u64, u64)>,
) -> Result<Lookup, DomainError> {
    let name = format!("{}.{CACHE_FILE_EXTENSION}", identity.key);
    let (file, metadata) = match open_verified_plain_file(directory, &name) {
        Ok(value) => value,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            return Ok(Lookup::Miss {
                identity,
                name,
                repaired: false,
            });
        }
        Err(error) => return Err(cache_io_error("open entry", &error)),
    };
    let document = read_indexed(
        BufReader::with_capacity(CACHE_BUFFER_BYTES, &file),
        metadata.len(),
        window,
    );
    if let Some(document) = document.filter(|document| {
        document.key == identity.key
            && document.content_sha256 == identity.content_sha256
            && document.analysis_sha256 == identity.analysis_sha256
            && frames_are_valid(&document.frames)
            && (window.is_some()
                || (document.frame_count == document.frames.len()
                    && fidelity_is_valid(&document.fidelity, &document.frames)
                    && combat_events_are_valid(
                        &document.frames,
                        &document.fidelity,
                        &document.hurt_events,
                        &document.death_events,
                        &document.grenade_throw_events,
                    )
                    && vibe_cs_domain::valid_bullet_traces(
                        &document.bullet_traces,
                        document.fidelity.start_tick,
                        document.fidelity.end_tick,
                        document.fidelity.tick_rate,
                    )
                    && vibe_cs_domain::valid_he_detonations(
                        &document.he_detonations,
                        document.fidelity.start_tick,
                        document.fidelity.end_tick,
                        document.fidelity.tick_rate,
                    )))
    }) {
        if !capability_file_matches_name(directory, &name, &file)
            .map_err(|error| cache_io_error("verify read entry", &error))?
        {
            return Err(DomainError::Conflict(
                "replay cache entry changed while it was read".to_owned(),
            ));
        }
        return Ok(Lookup::Hit(document.into_payload(
            ReplayCacheState::Hit,
            metadata.len(),
            false,
        )));
    }
    remove_verified_file(directory, &name, &file)
        .map_err(|error| cache_io_error("remove invalid entry", &error))?;
    Ok(Lookup::Miss {
        identity,
        name,
        repaired: true,
    })
}
