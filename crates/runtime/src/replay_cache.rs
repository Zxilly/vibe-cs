use std::{
    collections::HashSet,
    ffi::{OsStr, OsString},
    future::Future,
    io::{BufReader, BufWriter, ErrorKind, Read as _, Write as _},
    path::{Path, PathBuf},
    sync::Arc,
    time::SystemTime,
};

use cap_std::fs::Dir;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::Mutex;
use vibe_cs_application::{
    REPLAY_WIRE_HEADER, ReplayCacheCleanup, ReplayCacheMetadata, ReplayCacheState,
    ReplayCacheStatus, ReplayPayload, encode_replay_binary,
};
use vibe_cs_demo::worker_protocol::{read_message, write_message};
use vibe_cs_domain::{
    DemoRecord, DomainError, MatchAnalysis, ReplayArtifact, ReplayFidelityMetadata, ReplayFrame,
};

use crate::cache_directory::{
    capability_file_matches_name, capability_metadata_is_reparse, ensure_cache_directory_mapping,
    initialize_cache_directory, open_verified_plain_file, remove_verified_file, write_atomic,
};

// Dense source snapshots are larger than their dictionary/delta-compressed wire.
const MAXIMUM_CACHE_FILE_BYTES: u64 = 512 * 1024 * 1024;
const MAXIMUM_CACHE_BYTES: u64 = 512 * 1024 * 1024;
const MAXIMUM_CACHE_ENTRIES: usize = 128;
const MAXIMUM_SCAN_ENTRIES: usize = 2_048;
const MAXIMUM_REPLAY_FRAMES: usize = vibe_cs_domain::REPLAY_MAX_FRAMES;
const MAXIMUM_PLAYERS_PER_FRAME: usize = 64;
const MAXIMUM_EFFECTS_PER_FRAME: usize = 512;
const MAXIMUM_PLAYER_RECORDS: usize = vibe_cs_domain::REPLAY_MAX_PLAYER_RECORDS;
const MAXIMUM_EFFECT_RECORDS: usize = vibe_cs_domain::REPLAY_MAX_EFFECT_RECORDS;
const MAXIMUM_TEXT_BYTES: usize = 512;
const CACHE_BUFFER_BYTES: usize = 256 * 1024;
const CACHE_FILE_EXTENSION: &str = "mpk";
const WIRE_CACHE_FILE_EXTENSION: &str = "arpl";
const MAXIMUM_WIRE_CACHE_BYTES: u64 = 128 * 1024 * 1024;

type WireCacheEntry = (String, Arc<Vec<u8>>);

#[derive(Debug, Clone)]
pub(crate) struct ReplayCache {
    root: PathBuf,
    directory: Result<Arc<Dir>, Arc<String>>,
    gate: Arc<Mutex<()>>,
    /// One-slot in-memory cache of the most recently served ARPL wire bytes so
    /// switching tabs or reopening a match never re-reads or re-encodes 350+ MiB `.mpk`.
    wire_cache: Arc<Mutex<Option<WireCacheEntry>>>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CacheDocument {
    he_detonations: Vec<vibe_cs_domain::ReplayHeDetonation>,
    bullet_traces: Vec<vibe_cs_domain::ReplayBulletTrace>,
    hurt_events: Vec<vibe_cs_domain::ReplayHurtEvent>,
    death_events: Vec<vibe_cs_domain::ReplayDeathEvent>,
    grenade_throw_events: Vec<vibe_cs_domain::ReplayGrenadeThrowEvent>,
    key: String,
    content_sha256: String,
    analysis_sha256: String,
    generated_at: DateTime<Utc>,
    frame_count: usize,
    fidelity: ReplayFidelityMetadata,
    #[serde(with = "vibe_cs_domain::compact_replay_frames")]
    frames: Vec<ReplayFrame>,
}

#[derive(Debug)]
struct CachedDocument {
    document: CacheDocument,
    bytes: u64,
}

#[derive(Debug)]
struct CacheEntry {
    name: OsString,
    bytes: u64,
    modified: SystemTime,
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

impl ReplayCache {
    pub(crate) fn new(root: PathBuf) -> Self {
        let initialized = initialize_cache_directory(&root);
        let (root, directory) = match initialized {
            Ok((root, directory)) => (root, Ok(Arc::new(directory))),
            Err(error) => (root, Err(Arc::new(error.to_string()))),
        };
        Self {
            root,
            directory,
            gate: Arc::new(Mutex::new(())),
            wire_cache: Arc::new(Mutex::new(None)),
        }
    }

    fn directory_arc(&self) -> Result<Arc<Dir>, DomainError> {
        let directory = self.directory.as_ref().map_err(|message| {
            DomainError::Internal(format!("replay cache initialization failed: {message}"))
        })?;
        ensure_cache_directory_mapping(directory, &self.root)?;
        Ok(Arc::clone(directory))
    }

    fn directory(&self) -> Result<&Dir, DomainError> {
        let directory = self.directory.as_deref().map_err(|message| {
            DomainError::Internal(format!("replay cache initialization failed: {message}"))
        })?;
        ensure_cache_directory_mapping(directory, &self.root)?;
        Ok(directory)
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
        let Some(content_sha256) = normalized_sha256(demo.content_sha256.as_deref()) else {
            let artifact = generate().await?;
            validate_generated_artifact(&artifact)?;
            return Ok(ReplayPayload {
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
            });
        };
        let analysis_sha256 = analysis_digest(analysis)?;
        let key = cache_key(&content_sha256, &analysis_sha256);
        let name = format!("{key}.{CACHE_FILE_EXTENSION}");

        let _guard = self.gate.lock().await;
        let directory = self.directory_arc()?;
        let (cached, repaired) = tokio::task::spawn_blocking({
            let directory = Arc::clone(&directory);
            let root = self.root.clone();
            let name = name.clone();
            let key = key.clone();
            let content_sha256 = content_sha256.clone();
            let analysis_sha256 = analysis_sha256.clone();
            move || {
                let result =
                    Self::read_cached(&directory, &name, &key, &content_sha256, &analysis_sha256)?;
                ensure_cache_directory_mapping(&directory, &root)?;
                Ok::<_, DomainError>(result)
            }
        })
        .await
        .map_err(|error| {
            DomainError::Internal(format!("replay cache read task failed: {error}"))
        })??;
        if let Some(cached) = cached {
            return Ok(ReplayPayload {
                he_detonations: cached.document.he_detonations,
                bullet_traces: cached.document.bullet_traces,
                hurt_events: cached.document.hurt_events,
                death_events: cached.document.death_events,
                grenade_throw_events: cached.document.grenade_throw_events,
                frames: cached.document.frames,
                fidelity: cached.document.fidelity,
                cache: ReplayCacheMetadata {
                    state: ReplayCacheState::Hit,
                    key: Some(key),
                    bytes: cached.bytes,
                    generated_at: Some(cached.document.generated_at),
                    repaired,
                    reason: None,
                },
            });
        }

        let artifact = generate().await?;
        validate_generated_artifact(&artifact)?;
        let generated_at = Utc::now();
        let document = CacheDocument {
            he_detonations: artifact.he_detonations,
            bullet_traces: artifact.bullet_traces,
            hurt_events: artifact.hurt_events,
            death_events: artifact.death_events,
            grenade_throw_events: artifact.grenade_throw_events,
            key: key.clone(),
            content_sha256,
            analysis_sha256,
            generated_at,
            frame_count: artifact.frames.len(),
            fidelity: artifact.fidelity,
            frames: artifact.frames,
        };
        let (document, byte_count) = tokio::task::spawn_blocking({
            let directory = Arc::clone(&directory);
            let root = self.root.clone();
            let name = name.clone();
            let key = key.clone();
            move || {
                let byte_count = write_atomic(&directory, &name, &key, |file| {
                    let mut writer = BufWriter::with_capacity(CACHE_BUFFER_BYTES, file);
                    write_message(&mut writer, MAXIMUM_CACHE_FILE_BYTES, &document)
                        .map_err(|error| cache_io_error("encode entry", &error))?;
                    writer
                        .flush()
                        .map_err(|error| cache_io_error("write entry", &error))
                })?;
                Self::prune(&directory, OsStr::new(&name))?;
                ensure_cache_directory_mapping(&directory, &root)?;
                Ok::<_, DomainError>((document, byte_count))
            }
        })
        .await
        .map_err(|error| {
            DomainError::Internal(format!("replay cache write task failed: {error}"))
        })??;
        Ok(ReplayPayload {
            he_detonations: document.he_detonations,
            bullet_traces: document.bullet_traces,
            hurt_events: document.hurt_events,
            death_events: document.death_events,
            grenade_throw_events: document.grenade_throw_events,
            frames: document.frames,
            fidelity: document.fidelity,
            cache: ReplayCacheMetadata {
                state: ReplayCacheState::Generated,
                key: Some(key),
                bytes: byte_count,
                generated_at: Some(generated_at),
                repaired,
                reason: None,
            },
        })
    }

    /// Returns the encoded ARPL v14 binary wire, hitting RAM or disk `{key}.arpl`
    /// directly without deserializing the 300+ MiB `.mpk` file.
    pub(crate) async fn resolve_binary<F, Fut>(
        &self,
        demo: &DemoRecord,
        analysis: &MatchAnalysis,
        generate: F,
    ) -> Result<Vec<u8>, DomainError>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<ReplayArtifact, DomainError>>,
    {
        let Some(content_sha256) = normalized_sha256(demo.content_sha256.as_deref()) else {
            let payload = self.resolve(demo, analysis, generate).await?;
            return tokio::task::spawn_blocking(move || encode_replay_binary(&payload))
                .await
                .map_err(|error| {
                    DomainError::Internal(format!("replay encoder task failed: {error}"))
                })?;
        };
        let analysis_sha256 = analysis_digest(analysis)?;
        let key = cache_key(&content_sha256, &analysis_sha256);

        if let Some((cached_key, cached_bytes)) = self.wire_cache.lock().await.as_ref()
            && cached_key == &key
        {
            return Ok((**cached_bytes).clone());
        }

        let wire_name = format!("{key}.{WIRE_CACHE_FILE_EXTENSION}");
        {
            let _guard = self.gate.lock().await;
            if let Some((cached_key, cached_bytes)) = self.wire_cache.lock().await.as_ref()
                && cached_key == &key
            {
                return Ok((**cached_bytes).clone());
            }
            let directory = self.directory_arc()?;
            let disk_wire = tokio::task::spawn_blocking({
                let directory = Arc::clone(&directory);
                let root = self.root.clone();
                let wire_name = wire_name.clone();
                move || {
                    let bytes = Self::read_cached_wire(&directory, &wire_name)?;
                    ensure_cache_directory_mapping(&directory, &root)?;
                    Ok::<_, DomainError>(bytes)
                }
            })
            .await
            .map_err(|error| {
                DomainError::Internal(format!("replay wire cache read task failed: {error}"))
            })??;
            if let Some(bytes) = disk_wire {
                let shared = Arc::new(bytes);
                *self.wire_cache.lock().await = Some((key, Arc::clone(&shared)));
                return Ok((*shared).clone());
            }
        }

        let payload = self.resolve(demo, analysis, generate).await?;
        let bytes = tokio::task::spawn_blocking(move || encode_replay_binary(&payload))
            .await
            .map_err(|error| {
                DomainError::Internal(format!("replay encoder task failed: {error}"))
            })??;

        let shared = Arc::new(bytes);
        {
            let _guard = self.gate.lock().await;
            let directory = self.directory_arc()?;
            let write_bytes = Arc::clone(&shared);
            let write_key = key.clone();
            let write_name = wire_name;
            let root = self.root.clone();
            tokio::task::spawn_blocking(move || {
                write_atomic(&directory, &write_name, &write_key, |file| {
                    let mut writer = BufWriter::with_capacity(CACHE_BUFFER_BYTES, file);
                    writer
                        .write_all(&write_bytes)
                        .map_err(|error| cache_io_error("write wire entry", &error))?;
                    writer
                        .flush()
                        .map_err(|error| cache_io_error("flush wire entry", &error))
                })?;
                Self::prune(&directory, OsStr::new(&write_name))?;
                ensure_cache_directory_mapping(&directory, &root)?;
                Ok::<_, DomainError>(())
            })
            .await
            .map_err(|error| {
                DomainError::Internal(format!("replay wire cache write task failed: {error}"))
            })??;
            *self.wire_cache.lock().await = Some((key, Arc::clone(&shared)));
        }
        Ok((*shared).clone())
    }

    pub(crate) async fn status(&self) -> Result<ReplayCacheStatus, DomainError> {
        let _guard = self.gate.lock().await;
        let directory = self.directory()?;
        let (entries, scan_complete) = Self::scan_entries(directory)?;
        ensure_cache_directory_mapping(directory, &self.root)?;
        Ok(ReplayCacheStatus {
            entries: u64::try_from(entries.len()).unwrap_or(u64::MAX),
            bytes: entries
                .iter()
                .fold(0_u64, |total, entry| total.saturating_add(entry.bytes)),
            maximum_entries: u64::try_from(MAXIMUM_CACHE_ENTRIES).unwrap_or(u64::MAX),
            maximum_bytes: MAXIMUM_CACHE_BYTES,
            scan_complete,
            checked_at: Utc::now(),
        })
    }

    pub(crate) async fn clear(&self) -> Result<ReplayCacheCleanup, DomainError> {
        let _guard = self.gate.lock().await;
        *self.wire_cache.lock().await = None;
        let directory = self.directory()?;
        let mut removed_entries = 0_u64;
        let mut freed_bytes = 0_u64;
        let mut failed_entries = 0_u64;
        let mut scanned = 0_usize;
        let mut entries = directory
            .entries()
            .map_err(|error| cache_io_error("list", &error))?;
        let scan_complete = loop {
            let Some(entry) = entries.next() else {
                break true;
            };
            if scanned >= MAXIMUM_SCAN_ENTRIES {
                break false;
            }
            let entry = entry.map_err(|error| cache_io_error("read directory entry", &error))?;
            scanned += 1;
            let file_name = entry.file_name().to_string_lossy().into_owned();
            if !is_managed_cache_name(&file_name) && !is_managed_temporary_name(&file_name) {
                continue;
            }
            let Ok((file, metadata)) = open_verified_plain_file(directory, entry.file_name())
            else {
                failed_entries = failed_entries.saturating_add(1);
                continue;
            };
            let bytes = metadata.len();
            match remove_verified_file(directory, entry.file_name(), &file) {
                Ok(()) => {
                    removed_entries = removed_entries.saturating_add(1);
                    freed_bytes = freed_bytes.saturating_add(bytes);
                }
                Err(_) => failed_entries = failed_entries.saturating_add(1),
            }
        };
        ensure_cache_directory_mapping(directory, &self.root)?;
        Ok(ReplayCacheCleanup {
            removed_entries,
            freed_bytes,
            failed_entries,
            scan_complete,
            completed_at: Utc::now(),
        })
    }

    fn read_cached_wire(directory: &Dir, name: &str) -> Result<Option<Vec<u8>>, DomainError> {
        let (mut file, metadata) = match open_verified_plain_file(directory, name) {
            Ok(value) => value,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(cache_io_error("open wire entry", &error)),
        };
        let len = metadata.len();
        if !(16..=MAXIMUM_WIRE_CACHE_BYTES).contains(&len) {
            let _ = remove_verified_file(directory, name, &file);
            return Ok(None);
        }
        let mut bytes = Vec::with_capacity(usize::try_from(len).unwrap_or(0));
        if file.read_to_end(&mut bytes).is_err()
            || bytes.len() < 16
            || &bytes[..8] != REPLAY_WIRE_HEADER
        {
            let _ = remove_verified_file(directory, name, &file);
            return Ok(None);
        }
        Ok(Some(bytes))
    }

    fn read_cached(
        directory: &Dir,
        name: &str,
        key: &str,
        content_sha256: &str,
        analysis_sha256: &str,
    ) -> Result<(Option<CachedDocument>, bool), DomainError> {
        let (file, metadata) = match open_verified_plain_file(directory, name) {
            Ok(value) => value,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok((None, false)),
            Err(error) => return Err(cache_io_error("open entry", &error)),
        };
        let document = (metadata.len() <= MAXIMUM_CACHE_FILE_BYTES)
            .then(|| {
                read_message::<CacheDocument>(
                    BufReader::with_capacity(CACHE_BUFFER_BYTES, &file),
                    MAXIMUM_CACHE_FILE_BYTES,
                )
                .ok()
            })
            .flatten();
        if let Some(document) = document.filter(|document| {
            document.key == key
                && document.content_sha256 == content_sha256
                && document.analysis_sha256 == analysis_sha256
                && document.frame_count == document.frames.len()
                && frames_are_valid(&document.frames)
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
                )
        }) {
            if !capability_file_matches_name(directory, name, &file)
                .map_err(|error| cache_io_error("verify read entry", &error))?
            {
                return Err(DomainError::Conflict(
                    "replay cache entry changed while it was read".to_owned(),
                ));
            }
            return Ok((
                Some(CachedDocument {
                    document,
                    bytes: metadata.len(),
                }),
                false,
            ));
        }
        remove_verified_file(directory, name, &file)
            .map_err(|error| cache_io_error("remove invalid entry", &error))?;
        Ok((None, true))
    }

    fn prune(directory: &Dir, protected: &OsStr) -> Result<(), DomainError> {
        let (mut entries, _) = Self::scan_entries(directory)?;
        entries.sort_by_key(|entry| entry.modified);
        let mut total_bytes = entries
            .iter()
            .fold(0_u64, |total, entry| total.saturating_add(entry.bytes));
        while entries.len() > MAXIMUM_CACHE_ENTRIES || total_bytes > MAXIMUM_CACHE_BYTES {
            let Some(oldest_index) = entries.iter().position(|entry| entry.name != protected)
            else {
                break;
            };
            let oldest = entries.remove(oldest_index);
            let (file, _) = open_verified_plain_file(directory, &oldest.name)
                .map_err(|error| cache_io_error("open prune candidate", &error))?;
            remove_verified_file(directory, &oldest.name, &file)
                .map_err(|error| cache_io_error("remove prune candidate", &error))?;
            total_bytes = total_bytes.saturating_sub(oldest.bytes);
        }
        Ok(())
    }

    fn scan_entries(directory: &Dir) -> Result<(Vec<CacheEntry>, bool), DomainError> {
        let mut directory_entries = directory
            .entries()
            .map_err(|error| cache_io_error("list", &error))?;
        let mut entries = Vec::new();
        let mut scanned = 0_usize;
        while scanned < MAXIMUM_SCAN_ENTRIES {
            let Some(entry) = directory_entries.next() else {
                return Ok((entries, true));
            };
            let entry = entry.map_err(|error| cache_io_error("read directory entry", &error))?;
            scanned += 1;
            let file_name = entry.file_name().to_string_lossy().into_owned();
            if !is_managed_cache_name(&file_name) {
                continue;
            }
            let metadata = match directory.symlink_metadata(entry.file_name()) {
                Ok(metadata)
                    if metadata.is_file()
                        && !metadata.is_symlink()
                        && !capability_metadata_is_reparse(&metadata) =>
                {
                    metadata
                }
                Ok(_) => continue,
                Err(error) if error.kind() == ErrorKind::NotFound => continue,
                Err(error) => return Err(cache_io_error("inspect entry", &error)),
            };
            entries.push(CacheEntry {
                name: entry.file_name(),
                bytes: metadata.len(),
                modified: metadata
                    .modified()
                    .map_or(SystemTime::UNIX_EPOCH, cap_std::time::SystemTime::into_std),
            });
        }
        Ok((entries, directory_entries.next().is_none()))
    }
}

fn validate_generated_artifact(artifact: &ReplayArtifact) -> Result<(), DomainError> {
    if vibe_cs_domain::valid_he_detonations(
        &artifact.he_detonations,
        artifact.fidelity.start_tick,
        artifact.fidelity.end_tick,
        artifact.fidelity.tick_rate,
    ) && vibe_cs_domain::valid_bullet_traces(
        &artifact.bullet_traces,
        artifact.fidelity.start_tick,
        artifact.fidelity.end_tick,
        artifact.fidelity.tick_rate,
    ) && frames_are_valid(&artifact.frames)
        && fidelity_is_valid(&artifact.fidelity, &artifact.frames)
        && combat_events_are_valid(
            &artifact.frames,
            &artifact.fidelity,
            &artifact.hurt_events,
            &artifact.death_events,
            &artifact.grenade_throw_events,
        )
    {
        Ok(())
    } else {
        Err(DomainError::InvalidInput(
            "generated replay exceeds cache limits or contains invalid fidelity/coordinates"
                .to_owned(),
        ))
    }
}

fn combat_events_are_valid(
    frames: &[ReplayFrame],
    fidelity: &ReplayFidelityMetadata,
    hurt: &[vibe_cs_domain::ReplayHurtEvent],
    death: &[vibe_cs_domain::ReplayDeathEvent],
    throws: &[vibe_cs_domain::ReplayGrenadeThrowEvent],
) -> bool {
    if hurt.is_empty() && death.is_empty() && throws.is_empty() {
        return true;
    }
    let roster = frames
        .iter()
        .flat_map(|frame| &frame.players)
        .map(|player| player.id.as_str())
        .collect::<HashSet<_>>();
    vibe_cs_domain::valid_replay_combat_events(
        hurt,
        death,
        throws,
        [fidelity.start_tick, fidelity.end_tick],
        |id| roster.contains(id),
    )
}

fn fidelity_is_valid(fidelity: &ReplayFidelityMetadata, frames: &[ReplayFrame]) -> bool {
    if !vibe_cs_domain::valid_replay_dynamic_props(
        fidelity.dynamic_props.as_deref().unwrap_or_default(),
        fidelity.start_tick,
        fidelity.end_tick,
    ) {
        return false;
    }
    let Some(first) = frames.first() else {
        return false;
    };
    let Some(last) = frames.last() else {
        return false;
    };
    fidelity.tick_rate.is_finite()
        && (8.0..=1024.0).contains(&fidelity.tick_rate)
        && fidelity.frame_count == u64::try_from(frames.len()).unwrap_or(u64::MAX)
        && fidelity.positioned_event_count
            <= u64::try_from(MAXIMUM_EFFECT_RECORDS).unwrap_or(u64::MAX)
        && fidelity.start_tick == first.tick
        && fidelity.end_tick == last.tick
}

fn frames_are_valid(frames: &[ReplayFrame]) -> bool {
    if frames.is_empty() || frames.len() > MAXIMUM_REPLAY_FRAMES {
        return false;
    }
    let mut previous_tick = None;
    let mut player_records = 0_usize;
    let mut effect_records = 0_usize;
    for frame in frames {
        if previous_tick.is_some_and(|tick| frame.tick <= tick)
            || frame.players.len() > MAXIMUM_PLAYERS_PER_FRAME
            || frame.projectiles.len() > MAXIMUM_EFFECTS_PER_FRAME
        {
            return false;
        }
        let Some(next_player_records) = player_records.checked_add(frame.players.len()) else {
            return false;
        };
        if next_player_records > MAXIMUM_PLAYER_RECORDS {
            return false;
        }
        player_records = next_player_records;
        let Some(next_effect_records) = effect_records.checked_add(frame.projectiles.len()) else {
            return false;
        };
        if next_effect_records > MAXIMUM_EFFECT_RECORDS {
            return false;
        }
        effect_records = next_effect_records;
        previous_tick = Some(frame.tick);
        if frame.players.iter().any(|player| {
            !valid_coordinates(player.position)
                || !matches!(player.team.as_str(), "A" | "B")
                || player.id.len() > MAXIMUM_TEXT_BYTES
                || player.name.len() > MAXIMUM_TEXT_BYTES
                || player.team.len() > MAXIMUM_TEXT_BYTES
                || player.weapon.len() > MAXIMUM_TEXT_BYTES
                || !player.yaw.is_finite()
                || !player.pitch.is_finite()
                || !(0.0..=1.0).contains(&player.duck)
                || player
                    .motion
                    .is_some_and(|motion| !motion.valid_at_tick(frame.tick))
                || player
                    .weapon_paint
                    .is_some_and(|paint| paint.kit == 0 || !(0.0..=1.0).contains(&paint.wear))
        }) || frame.projectiles.iter().any(|effect| {
            !valid_coordinates(effect.position)
                || effect.kind.len() > MAXIMUM_TEXT_BYTES
                || effect.id.len() > MAXIMUM_TEXT_BYTES
                || effect
                    .owner_id
                    .as_ref()
                    .is_some_and(|id| id.len() > MAXIMUM_TEXT_BYTES)
                || effect.start_tick > effect.end_tick
                || effect
                    .radius
                    .is_some_and(|radius| !radius.is_finite() || !(0.0..=4096.0).contains(&radius))
                || effect.flames.len() > vibe_cs_domain::REPLAY_MAX_FLAMES
                || (effect.smoke_color.is_some()
                    && (effect.kind != "smoke"
                        || effect.phase != vibe_cs_domain::ReplayProjectilePhase::Effect))
                || !effect.flames.iter().copied().all(valid_coordinates)
        }) || frame.bomb.as_ref().is_some_and(|bomb| {
            !valid_coordinates(bomb.position)
                || bomb.state.len() > MAXIMUM_TEXT_BYTES
                || bomb
                    .carrier_id
                    .as_ref()
                    .is_some_and(|carrier| carrier.len() > MAXIMUM_TEXT_BYTES)
        }) {
            return false;
        }
    }
    true
}

fn valid_coordinates(position: [f64; 3]) -> bool {
    position.iter().all(|coordinate| coordinate.is_finite())
}

fn normalized_sha256(value: Option<&str>) -> Option<String> {
    let value = value?.trim();
    (value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then(|| value.to_ascii_lowercase())
}

fn cache_key(content_sha256: &str, analysis_sha256: &str) -> String {
    hex_digest(format!("replay-cache-v21\0{content_sha256}\0{analysis_sha256}").as_bytes())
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
    Ok(digest_to_hex(writer.hasher.finalize()))
}

fn hex_digest(bytes: &[u8]) -> String {
    digest_to_hex(Sha256::digest(bytes))
}

fn digest_to_hex(digest: impl AsRef<[u8]>) -> String {
    use std::fmt::Write as _;

    let digest = digest.as_ref();
    let mut output = String::with_capacity(digest.len().saturating_mul(2));
    for byte in digest {
        let _ = write!(output, "{byte:02x}");
    }
    output
}

fn is_managed_cache_name(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(key, extension)| {
        // Obsolete generated entries still count toward pruning and clearing.
        (extension.eq_ignore_ascii_case(CACHE_FILE_EXTENSION)
            || extension.eq_ignore_ascii_case(WIRE_CACHE_FILE_EXTENSION)
            || extension.eq_ignore_ascii_case("json"))
            && key.len() == 64
            && key.bytes().all(|byte| byte.is_ascii_hexdigit())
    })
}

fn is_managed_temporary_name(name: &str) -> bool {
    name.starts_with('.')
        && Path::new(name)
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("tmp"))
        && name.len() <= 128
}

fn cache_io_error(action: &str, error: &std::io::Error) -> DomainError {
    DomainError::Internal(format!("replay cache I/O failed to {action}: {error}"))
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        sync::atomic::{AtomicUsize, Ordering},
    };

    use tempfile::TempDir;
    use uuid::Uuid;
    use vibe_cs_application::ReplayCacheState;
    use vibe_cs_domain::{DemoStatus, ReplayFidelityMode, ReplayPlayer, ReplayProjectile};

    use super::*;

    #[test]
    fn cache_document_accepts_only_the_current_exact_shape() {
        let document = CacheDocument {
            he_detonations: Vec::new(),
            bullet_traces: Vec::new(),
            hurt_events: Vec::new(),
            death_events: Vec::new(),
            grenade_throw_events: Vec::new(),
            key: "a".repeat(64),
            content_sha256: "b".repeat(64),
            analysis_sha256: "c".repeat(64),
            generated_at: Utc::now(),
            frame_count: 1,
            fidelity: artifact().fidelity,
            frames: frames(),
        };
        let mut bytes = Vec::new();
        write_message(&mut bytes, MAXIMUM_CACHE_FILE_BYTES, &document).unwrap();
        assert!(read_message::<CacheDocument>(bytes.as_slice(), MAXIMUM_CACHE_FILE_BYTES).is_ok());

        let mut invalid = serde_json::to_value(&document).unwrap();
        invalid["unexpected"] = serde_json::json!(true);
        bytes.clear();
        write_message(&mut bytes, MAXIMUM_CACHE_FILE_BYTES, &invalid).unwrap();
        assert!(read_message::<CacheDocument>(bytes.as_slice(), MAXIMUM_CACHE_FILE_BYTES).is_err());
    }

    fn demo() -> DemoRecord {
        let now = Utc::now();
        DemoRecord {
            id: Uuid::new_v4(),
            path: "fixture.dem".to_owned(),
            file_name: "fixture.dem".to_owned(),
            display_name: "fixture".to_owned(),
            source: "test".to_owned(),
            status: DemoStatus::Ready,
            map_name: Some("de_test".to_owned()),
            match_date: None,
            duration_seconds: Some(1.0),
            total_rounds: Some(0),
            team_a_name: None,
            team_b_name: None,
            team_a_score: None,
            team_b_score: None,
            player_names: Vec::new(),
            remark: String::new(),
            content_sha256: Some("a".repeat(64)),
            file_size: 1,
            created_at: now,
            updated_at: now,
        }
    }

    fn analysis(demo_id: Uuid) -> MatchAnalysis {
        MatchAnalysis {
            demo_id,
            map_name: "de_test".to_owned(),
            tick_rate: 64.0,
            duration_seconds: 1.0,
            verified_total_ticks: None,
            teams: Vec::new(),
            players: Vec::new(),
            rounds: Vec::new(),
            highlights: Vec::new(),
        }
    }

    fn frames() -> Vec<ReplayFrame> {
        vec![ReplayFrame {
            tick: 1,
            players: vec![ReplayPlayer {
                pitch: 0.0,
                id: "1".to_owned(),
                name: "Player".to_owned(),
                team: "A".to_owned(),
                position: [1.0, 2.0, 3.0],
                yaw: 90.0,
                health: 100,
                armor: 0,
                alive: true,
                weapon: "ak47".to_owned(),
                input: None,
                side: Some(vibe_cs_domain::ReplaySide::T),
                character: None,
                duck: 0.0,
                weapon_item: None,
                weapon_paint: None,
                motion: None,
                inventory: None,
            }],
            projectiles: Vec::new(),
            weapon_fires: Vec::new(),
            bomb: None,
        }]
    }

    fn artifact() -> ReplayArtifact {
        ReplayArtifact {
            he_detonations: Vec::new(),
            bullet_traces: Vec::new(),
            hurt_events: Vec::new(),
            death_events: Vec::new(),
            grenade_throw_events: Vec::new(),
            frames: frames(),
            fidelity: ReplayFidelityMetadata {
                dynamic_props: None,
                mode: ReplayFidelityMode::EntitySnapshots,
                tick_rate: 64.0,
                frame_count: 1,
                positioned_event_count: 1,
                start_tick: 1,
                end_tick: 1,
            },
        }
    }

    #[test]
    fn generated_artifact_rejects_duplicate_ticks() {
        let mut artifact = artifact();
        artifact.frames.push(artifact.frames[0].clone());
        artifact.fidelity.frame_count = 2;

        let error = validate_generated_artifact(&artifact)
            .expect_err("duplicate replay ticks must be rejected before caching");

        assert!(error.to_string().contains("invalid fidelity"));
    }

    #[test]
    fn generated_artifact_rejects_more_than_two_hundred_thousand_player_records() {
        let player = frames()[0].players[0].clone();
        let mut remaining = MAXIMUM_PLAYER_RECORDS + 1;
        let mut replay_frames = Vec::new();
        while remaining > 0 {
            let count = remaining.min(MAXIMUM_PLAYERS_PER_FRAME);
            replay_frames.push(ReplayFrame {
                tick: u64::try_from(replay_frames.len() + 1).unwrap(),
                players: vec![player.clone(); count],
                projectiles: Vec::new(),
                weapon_fires: Vec::new(),
                bomb: None,
            });
            remaining -= count;
        }
        let artifact = ReplayArtifact {
            he_detonations: Vec::new(),
            bullet_traces: Vec::new(),
            hurt_events: Vec::new(),
            death_events: Vec::new(),
            grenade_throw_events: Vec::new(),
            fidelity: ReplayFidelityMetadata {
                dynamic_props: None,
                mode: ReplayFidelityMode::EntitySnapshots,
                tick_rate: 64.0,
                frame_count: u64::try_from(replay_frames.len()).unwrap(),
                positioned_event_count: 0,
                start_tick: 1,
                end_tick: u64::try_from(replay_frames.len()).unwrap(),
            },
            frames: replay_frames,
        };

        let error = validate_generated_artifact(&artifact)
            .expect_err("aggregate player records above the wire budget must be rejected");

        assert!(error.to_string().contains("cache limits"));
    }

    fn smoke_effect() -> ReplayProjectile {
        ReplayProjectile {
            id: "fixture-projectile".to_owned(),
            owner_id: None,
            phase: vibe_cs_domain::ReplayProjectilePhase::Effect,
            start_tick: 0,
            end_tick: 1_000_000,
            kind: "smoke".to_owned(),
            position: [1.0, 2.0, 3.0],
            active: true,
            radius: Some(144.0),
            masks_vision: true,
            flames: Vec::new(),
            smoke_field: None,
            smoke_color: Some([180, 129, 50]),
        }
    }

    #[test]
    fn generated_artifact_rejects_more_than_one_hundred_thousand_effect_records() {
        let effect = smoke_effect();
        let mut remaining = MAXIMUM_EFFECT_RECORDS + 1;
        let mut replay_frames = Vec::new();
        while remaining > 0 {
            let count = remaining.min(MAXIMUM_EFFECTS_PER_FRAME);
            replay_frames.push(ReplayFrame {
                tick: u64::try_from(replay_frames.len() + 1).unwrap(),
                players: Vec::new(),
                projectiles: vec![effect.clone(); count],
                weapon_fires: Vec::new(),
                bomb: None,
            });
            remaining -= count;
        }
        let artifact = ReplayArtifact {
            he_detonations: Vec::new(),
            bullet_traces: Vec::new(),
            hurt_events: Vec::new(),
            death_events: Vec::new(),
            grenade_throw_events: Vec::new(),
            fidelity: ReplayFidelityMetadata {
                dynamic_props: None,
                mode: ReplayFidelityMode::EntitySnapshots,
                tick_rate: 64.0,
                frame_count: u64::try_from(replay_frames.len()).unwrap(),
                positioned_event_count: 0,
                start_tick: 1,
                end_tick: u64::try_from(replay_frames.len()).unwrap(),
            },
            frames: replay_frames,
        };

        let error = validate_generated_artifact(&artifact)
            .expect_err("aggregate effect records above the wire budget must be rejected");

        assert!(error.to_string().contains("cache limits"));
    }

    #[tokio::test]
    async fn generated_entry_is_reused_without_regeneration() {
        let temporary = TempDir::new().expect("temp dir");
        let cache = ReplayCache::new(temporary.path().join("replay-cache"));
        let demo = demo();
        let analysis = analysis(demo.id);
        let count = AtomicUsize::new(0);
        let mut colored = artifact();
        colored.frames[0].projectiles.push(smoke_effect());
        let dynamic_props = vec![vibe_cs_domain::ReplayDynamicProp {
            id: 101,
            kind: vibe_cs_domain::ReplayDynamicPropKind::Breakable,
            spawn_origin: [10.0, 20.0, 30.0],
            spawn_angles: [0.0; 3],
            name: None,
            states: vec![vibe_cs_domain::ReplayDynamicPropState {
                tick: 1,
                intact: false,
                angles: [0.0; 3],
                interpolate: false,
            }],
        }];
        colored.fidelity.dynamic_props = Some(dynamic_props.clone());
        let first = cache
            .resolve(&demo, &analysis, || async {
                count.fetch_add(1, Ordering::SeqCst);
                Ok(colored)
            })
            .await
            .expect("generate");
        let second = cache
            .resolve(&demo, &analysis, || async {
                count.fetch_add(1, Ordering::SeqCst);
                Ok(artifact())
            })
            .await
            .expect("hit");

        assert_eq!(first.cache.state, ReplayCacheState::Generated);
        assert_eq!(second.cache.state, ReplayCacheState::Hit);
        assert_eq!(first.fidelity.dynamic_props, Some(dynamic_props));
        assert_eq!(second.fidelity.dynamic_props, first.fidelity.dynamic_props);
        assert_eq!(
            second.frames[0].projectiles[0].smoke_color,
            Some([180, 129, 50])
        );
        assert_eq!(count.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn corrupt_entry_is_removed_and_regenerated() {
        let temporary = TempDir::new().expect("temp dir");
        let cache = ReplayCache::new(temporary.path().join("replay-cache"));
        let demo = demo();
        let analysis = analysis(demo.id);
        let first = cache
            .resolve(&demo, &analysis, || async { Ok(artifact()) })
            .await
            .expect("generate");
        let key = first.cache.key.expect("cache key");
        tokio::fs::write(
            cache.root.join(format!("{key}.{CACHE_FILE_EXTENSION}")),
            b"invalid cache",
        )
        .await
        .expect("corrupt fixture");

        let repaired = cache
            .resolve(&demo, &analysis, || async { Ok(artifact()) })
            .await
            .expect("repair");
        assert_eq!(repaired.cache.state, ReplayCacheState::Generated);
        assert!(repaired.cache.repaired);
    }

    #[tokio::test]
    async fn noncanonical_team_entry_is_removed_and_regenerated() {
        let temporary = TempDir::new().expect("temp dir");
        let cache = ReplayCache::new(temporary.path().join("replay-cache"));
        let demo = demo();
        let analysis = analysis(demo.id);
        let first = cache
            .resolve(&demo, &analysis, || async { Ok(artifact()) })
            .await
            .expect("generate");
        let key = first.cache.key.expect("cache key");
        let path = cache.root.join(format!("{key}.{CACHE_FILE_EXTENSION}"));
        let bytes = fs::read(&path).expect("cache document");
        let mut document: CacheDocument =
            read_message(bytes.as_slice(), MAXIMUM_CACHE_FILE_BYTES).unwrap();
        document.frames[0].players[0].team = "T".to_owned();
        let mut invalid = Vec::new();
        write_message(&mut invalid, MAXIMUM_CACHE_FILE_BYTES, &document).unwrap();
        fs::write(&path, invalid).expect("tamper cache team");

        let repaired = cache
            .resolve(&demo, &analysis, || async { Ok(artifact()) })
            .await
            .expect("repair noncanonical team");

        assert_eq!(repaired.cache.state, ReplayCacheState::Generated);
        assert!(repaired.cache.repaired);
        assert_eq!(repaired.frames[0].players[0].team, "A");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn concurrent_requests_share_one_generation() {
        let temporary = TempDir::new().expect("temp dir");
        let cache = Arc::new(ReplayCache::new(temporary.path().join("replay-cache")));
        let demo = demo();
        let analysis = analysis(demo.id);
        let count = Arc::new(AtomicUsize::new(0));
        let (generating, started) = tokio::sync::oneshot::channel();
        let (release, finish) = tokio::sync::oneshot::channel();
        let deadline = std::time::Duration::from_secs(20);

        let first_cache = Arc::clone(&cache);
        let first_demo = demo.clone();
        let first_analysis = analysis.clone();
        let first_count = Arc::clone(&count);
        let first = tokio::spawn(async move {
            first_cache
                .resolve(&first_demo, &first_analysis, || async {
                    first_count.fetch_add(1, Ordering::SeqCst);
                    generating.send(()).expect("test waiting for generation");
                    finish.await.expect("test releases generation");
                    Ok(artifact())
                })
                .await
        });
        tokio::time::timeout(deadline, started)
            .await
            .expect("first generator starts")
            .expect("first generator signals");
        assert!(
            cache.gate.try_lock().is_err(),
            "first request holds the gate"
        );

        let second = cache.resolve(&demo, &analysis, || async {
            count.fetch_add(1, Ordering::SeqCst);
            Ok(artifact())
        });
        tokio::pin!(second);
        // With a valid content hash, the gate is the first await in resolve.
        // Poll while the first generator still holds the gate to prove the
        // contender really overlaps it instead of relying on elapsed time.
        let waiting = std::future::poll_fn(|cx| {
            std::task::Poll::Ready(second.as_mut().poll(cx).is_pending())
        })
        .await;
        assert!(waiting, "second request waits for the gate");
        release.send(()).expect("first generator waiting");
        let first = tokio::time::timeout(deadline, first)
            .await
            .expect("first request finishes")
            .expect("first task")
            .expect("first replay");
        let second = tokio::time::timeout(deadline, second)
            .await
            .expect("second request finishes")
            .expect("second replay");

        assert_eq!(count.load(Ordering::SeqCst), 1);
        assert_eq!(first.cache.state, ReplayCacheState::Generated);
        assert_eq!(second.cache.state, ReplayCacheState::Hit);
    }

    #[tokio::test]
    async fn status_and_cleanup_report_real_files() {
        let temporary = TempDir::new().expect("temp dir");
        let cache = ReplayCache::new(temporary.path().join("replay-cache"));
        let demo = demo();
        cache
            .resolve(&demo, &analysis(demo.id), || async { Ok(artifact()) })
            .await
            .expect("generate");

        let status = cache.status().await.expect("status");
        assert_eq!(status.entries, 1);
        assert!(status.bytes > 0);
        let cleanup = cache.clear().await.expect("clear");
        assert_eq!(cleanup.removed_entries, 1);
        assert!(cleanup.freed_bytes > 0);
        assert_eq!(cache.status().await.expect("empty status").entries, 0);
    }

    #[tokio::test]
    async fn resolve_binary_caches_arpl_wire_on_disk_and_in_memory() {
        let temporary = TempDir::new().expect("temp dir");
        let root = temporary.path().join("replay-cache");
        let cache = ReplayCache::new(root.clone());
        let demo = demo();
        let analysis = analysis(demo.id);
        let generate_calls = AtomicUsize::new(0);

        let first = cache
            .resolve_binary(&demo, &analysis, || async {
                generate_calls.fetch_add(1, Ordering::SeqCst);
                Ok(artifact())
            })
            .await
            .expect("generate wire");
        assert!(first.starts_with(REPLAY_WIRE_HEADER));
        assert_eq!(generate_calls.load(Ordering::SeqCst), 1);

        // Remove `.mpk` and instantiate a fresh ReplayCache (empty RAM slot) to prove
        // disk `{key}.arpl` serves directly without reading `.mpk` or calling `generate`.
        for entry in fs::read_dir(&root).expect("read cache dir") {
            let path = entry.expect("dir entry").path();
            if path.extension().and_then(OsStr::to_str) == Some(CACHE_FILE_EXTENSION) {
                fs::remove_file(path).expect("remove mpk");
            }
        }
        let cold_cache = ReplayCache::new(root.clone());
        let from_disk = cold_cache
            .resolve_binary(&demo, &analysis, || async {
                generate_calls.fetch_add(1, Ordering::SeqCst);
                Ok(artifact())
            })
            .await
            .expect("disk wire hit");
        assert_eq!(from_disk, first);
        assert_eq!(generate_calls.load(Ordering::SeqCst), 1);

        // Second call hits the in-memory wire cache even without touching disk.
        let from_memory = cold_cache
            .resolve_binary(&demo, &analysis, || async {
                generate_calls.fetch_add(1, Ordering::SeqCst);
                Ok(artifact())
            })
            .await
            .expect("memory wire hit");
        assert_eq!(from_memory, first);
        assert_eq!(generate_calls.load(Ordering::SeqCst), 1);

        // `clear()` removes `.arpl` on disk and resets the in-memory wire cache.
        let cleanup = cold_cache.clear().await.expect("clear wire cache");
        assert_eq!(cleanup.removed_entries, 1);
        assert_eq!(cold_cache.status().await.expect("empty").entries, 0);

        let regenerated = cold_cache
            .resolve_binary(&demo, &analysis, || async {
                generate_calls.fetch_add(1, Ordering::SeqCst);
                Ok(artifact())
            })
            .await
            .expect("regenerate after clear");
        assert!(regenerated.starts_with(REPLAY_WIRE_HEADER));
        assert_eq!(generate_calls.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn clear_rejects_invalid_managed_entries_without_recursive_deletion() {
        let temporary = TempDir::new().expect("temp dir");
        let cache = ReplayCache::new(temporary.path().join("replay-cache"));
        let invalid_name = format!("{}.{CACHE_FILE_EXTENSION}", "b".repeat(64));
        let invalid = cache.root.join(&invalid_name);
        fs::create_dir(&invalid).expect("invalid directory fixture");
        fs::write(invalid.join("sentinel.txt"), b"outside managed files")
            .expect("sentinel fixture");

        let cleanup = cache.clear().await.expect("bounded clear");

        assert_eq!(cleanup.removed_entries, 0);
        assert_eq!(cleanup.failed_entries, 1);
        assert_eq!(
            fs::read(invalid.join("sentinel.txt")).expect("sentinel remains"),
            b"outside managed files"
        );
    }

    #[tokio::test]
    async fn an_ambient_ancestor_swap_is_rejected_before_cache_access() {
        let temporary = TempDir::new().expect("temp dir");
        let data = temporary.path().join("data");
        let root = data.join("replay-cache");
        let cache = ReplayCache::new(root.clone());
        let displaced = temporary.path().join("bound-data");
        if fs::rename(&data, &displaced).is_err() {
            // Some Windows filesystem policies deny renaming an open directory.
            // That denial itself prevents the tested ancestor/root swap.
            return;
        }
        fs::create_dir_all(&root).expect("replacement root");
        let sentinel = root.join("sentinel.txt");
        fs::write(&sentinel, b"replacement").expect("replacement sentinel");

        let error = cache.status().await.expect_err("identity swap must fail");

        assert!(error.to_string().contains("identity changed"));
        assert_eq!(
            fs::read(sentinel).expect("sentinel remains"),
            b"replacement"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn clear_does_not_follow_a_managed_symlink_to_an_external_sentinel() {
        use std::os::unix::fs::symlink;

        let temporary = TempDir::new().expect("temp dir");
        let cache = ReplayCache::new(temporary.path().join("replay-cache"));
        let sentinel = temporary.path().join("external-sentinel.txt");
        fs::write(&sentinel, b"external").expect("sentinel fixture");
        let link = cache
            .root
            .join(format!("{}.{CACHE_FILE_EXTENSION}", "c".repeat(64)));
        symlink(&sentinel, &link).expect("symlink fixture");

        let cleanup = cache.clear().await.expect("bounded clear");

        assert_eq!(cleanup.removed_entries, 0);
        assert_eq!(cleanup.failed_entries, 1);
        assert_eq!(fs::read(sentinel).expect("sentinel remains"), b"external");
        assert!(fs::symlink_metadata(link).is_ok());
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn clear_does_not_follow_a_managed_junction_to_an_external_sentinel() {
        let temporary = TempDir::new().expect("temp dir");
        let cache = ReplayCache::new(temporary.path().join("replay-cache"));
        let external = temporary.path().join("external");
        fs::create_dir(&external).expect("external directory");
        let sentinel = external.join("sentinel.txt");
        fs::write(&sentinel, b"external").expect("sentinel fixture");
        let junction = cache
            .root
            .join(format!("{}.{CACHE_FILE_EXTENSION}", "c".repeat(64)));
        let status = std::process::Command::new("cmd")
            .args([
                "/d",
                "/c",
                "mklink",
                "/J",
                &junction.to_string_lossy(),
                &external.to_string_lossy(),
            ])
            .status()
            .expect("invoke mklink");
        if !status.success() {
            // Locked-down runners can forbid creating reparse points. Runtime
            // protection still rejects FILE_ATTRIBUTE_REPARSE_POINT entries.
            return;
        }

        let cleanup = cache.clear().await.expect("bounded clear");

        assert_eq!(cleanup.removed_entries, 0);
        assert_eq!(cleanup.failed_entries, 1);
        assert_eq!(fs::read(sentinel).expect("sentinel remains"), b"external");
        assert!(fs::symlink_metadata(junction).is_ok());
    }
}
