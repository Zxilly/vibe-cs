//! Versioned persistent binary disk cache for decoded CS2 native 3D assets
//! (`NativeMapScene`, `NativeActorPack`, `NativeUtilitySprites`).
//!
//! Stores raw little-endian `MessagePack` blobs under Vibe CS managed app-data,
//! fingerprinted by every source VPK archive's canonical path, byte length, and
//! modification timestamp. Cache misses write atomically in a background thread so
//! first-load latency never pays for serialization or disk I/O.

use std::{
    fs::{self, File},
    io::{BufReader, BufWriter, Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Instant, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize, de::DeserializeOwned};

const MAGIC: [u8; 8] = *b"VCSNTV01";
const CACHE_VERSION: u32 = 66;
const MAX_HEADER_BYTES: usize = 1024 * 1024;
const MAX_CACHED_MAP_FILES: usize = 3;

pub(super) type PendingCacheWrite = (PathBuf, Vec<FileFingerprint>);

#[allow(
    clippy::cast_precision_loss,
    reason = "display-only megabyte telemetry"
)]
fn bytes_to_mb(bytes: u64) -> f64 {
    bytes as f64 / (1024.0 * 1024.0)
}

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct FileFingerprint {
    pub path: String,
    pub len: u64,
    pub mtime_secs: u64,
    pub mtime_nanos: u32,
}

#[derive(Debug, Serialize, Deserialize)]
struct CacheHeader {
    fingerprints: Vec<FileFingerprint>,
}

pub(super) fn native_cache_dir(map_cache_root: &Path) -> PathBuf {
    map_cache_root.join("native-scene-cache")
}

pub(super) fn map_cache_path(map_cache_root: &Path, map_name: &str) -> PathBuf {
    let sanitized: String = map_name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    native_cache_dir(map_cache_root)
        .join("maps")
        .join(format!("{sanitized}.vsc"))
}

pub(super) fn actor_pack_cache_path(map_cache_root: &Path) -> PathBuf {
    native_cache_dir(map_cache_root).join("actors.vsc")
}

pub(super) fn utility_sprites_cache_path(map_cache_root: &Path) -> PathBuf {
    native_cache_dir(map_cache_root).join("sprites.vsc")
}

// Both the actor AO cone LUT and utility sprites depend on the optional core archive.
pub(super) fn fingerprint_game_and_core(
    store: &vibe_cs_source_assets::Cs2AssetStore,
) -> Option<Vec<FileFingerprint>> {
    let game = store.content_root().join("pak01_dir.vpk");
    let core = store.engine_package_path().ok()?;
    fingerprint_files(std::iter::once(game.as_path()).chain(core.as_deref()))
}

/// Computes `(path, len, mtime)` fingerprints for every source VPK archive backing an asset.
/// Returns `None` if any file's metadata cannot be read so the caller safely bypasses the cache.
pub(super) fn fingerprint_files<'a>(
    paths: impl IntoIterator<Item = &'a Path>,
) -> Option<Vec<FileFingerprint>> {
    let mut out = Vec::new();
    for path in paths {
        let meta = fs::metadata(path).ok()?;
        let modified = meta.modified().ok()?;
        let dur = modified.duration_since(UNIX_EPOCH).ok()?;
        out.push(FileFingerprint {
            path: path.to_string_lossy().into_owned(),
            len: meta.len(),
            mtime_secs: dur.as_secs(),
            mtime_nanos: dur.subsec_nanos(),
        });
    }
    Some(out)
}

/// Attempts to load a cached binary asset if the file exists, matches `MAGIC`/`CACHE_VERSION`,
/// and every source VPK fingerprint matches verbatim.
pub(super) fn load_cached<T: DeserializeOwned>(
    cache_path: &Path,
    expected: &[FileFingerprint],
    label: &str,
) -> Option<T> {
    let started = Instant::now();
    let file = File::open(cache_path).ok()?;
    let mut reader = BufReader::with_capacity(4 * 1024 * 1024, file);
    let mut prefix = [0u8; 16];
    reader.read_exact(&mut prefix).ok()?;
    if prefix[0..8] != MAGIC {
        return None;
    }
    let version = u32::from_le_bytes(prefix[8..12].try_into().ok()?);
    if version != CACHE_VERSION {
        return None;
    }
    let header_len = u32::from_le_bytes(prefix[12..16].try_into().ok()?) as usize;
    if header_len == 0 || header_len > MAX_HEADER_BYTES {
        return None;
    }
    let mut header_bytes = vec![0u8; header_len];
    reader.read_exact(&mut header_bytes).ok()?;
    let header: CacheHeader = rmp_serde::from_slice(&header_bytes).ok()?;
    if header.fingerprints != expected {
        return None;
    }
    let mut payload_bytes = Vec::new();
    reader.read_to_end(&mut payload_bytes).ok()?;
    let value: T = match rmp_serde::from_slice(&payload_bytes) {
        Ok(value) => value,
        Err(error) => {
            tracing::warn!(
                cache = label,
                path = %cache_path.display(),
                %error,
                "discarding unreadable native scene disk cache entry"
            );
            let _ = fs::remove_file(cache_path);
            return None;
        }
    };
    tracing::info!(
        cache = label,
        mb = format!("{:.1}", bytes_to_mb(payload_bytes.len() as u64)),
        load_ms = format!("{:.1}", started.elapsed().as_secs_f64() * 1000.0),
        "loaded native 3D asset from persistent disk cache"
    );
    Some(value)
}

fn prune_old_map_caches(cache_path: &Path) {
    let Some(dir) = cache_path.parent() else {
        return;
    };
    if dir.file_name().and_then(|n| n.to_str()) != Some("maps") {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<_> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension().and_then(|e| e.to_str()) == Some("vsc"))
        .filter_map(|path| {
            let modified = fs::metadata(&path).ok()?.modified().ok()?;
            Some((path, modified))
        })
        .collect();
    if files.len() <= MAX_CACHED_MAP_FILES {
        return;
    }
    files.sort_by_key(|file| std::cmp::Reverse(file.1));
    for (stale, _) in files.into_iter().skip(MAX_CACHED_MAP_FILES) {
        let _ = fs::remove_file(stale);
    }
}

pub(super) fn load_or_build_with_cache<T, E>(
    cache_path: PathBuf,
    fingerprints: Option<Vec<FileFingerprint>>,
    label: &str,
    build: impl FnOnce() -> Result<T, E>,
) -> Result<(T, Option<PendingCacheWrite>), E>
where
    T: DeserializeOwned,
{
    if let Some(ref fp) = fingerprints
        && let Some(cached) = load_cached::<T>(&cache_path, fp, label)
    {
        return Ok((cached, None));
    }
    let value = build()?;
    Ok((value, fingerprints.map(|fp| (cache_path, fp))))
}

/// Persists `value` atomically to `cache_path` on a background thread so the caller
/// receives the freshly decoded asset immediately with zero serialization stall.
pub(super) fn spawn_save_cached<T: Serialize + Send + Sync + 'static>(
    cache_path: PathBuf,
    fingerprints: Vec<FileFingerprint>,
    value: Arc<T>,
    label: &'static str,
) {
    let _ = std::thread::Builder::new()
        .name(format!("native-cache-{label}"))
        .spawn(move || {
            if let Err(error) = save_cached_sync(&cache_path, &fingerprints, value.as_ref(), label)
            {
                tracing::warn!(
                    cache = label,
                    path = %cache_path.display(),
                    %error,
                    "failed to persist native 3D asset disk cache"
                );
            }
        });
}

pub(super) fn save_cached_sync<T: Serialize>(
    cache_path: &Path,
    fingerprints: &[FileFingerprint],
    value: &T,
    label: &str,
) -> std::io::Result<()> {
    let started = Instant::now();
    if let Some(parent) = cache_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let header_bytes = rmp_serde::to_vec(&CacheHeader {
        fingerprints: fingerprints.to_vec(),
    })
    .map_err(std::io::Error::other)?;
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = cache_path.with_extension(format!("vsc.{}.{seq}.tmp", std::process::id()));
    let write_res = (|| -> std::io::Result<u64> {
        let file = File::create(&tmp_path)?;
        let mut writer = BufWriter::with_capacity(4 * 1024 * 1024, file);
        writer.write_all(&MAGIC)?;
        writer.write_all(&CACHE_VERSION.to_le_bytes())?;
        let header_len = u32::try_from(header_bytes.len())
            .map_err(|_| std::io::Error::other("native cache header too large"))?;
        writer.write_all(&header_len.to_le_bytes())?;
        writer.write_all(&header_bytes)?;
        rmp_serde::encode::write(&mut writer, value).map_err(std::io::Error::other)?;
        writer.flush()?;
        let len = writer
            .into_inner()
            .map_err(std::io::IntoInnerError::into_error)?
            .metadata()?
            .len();
        Ok(len)
    })();
    match write_res {
        Ok(bytes) => {
            if let Err(err) = fs::rename(&tmp_path, cache_path) {
                let _ = fs::remove_file(&tmp_path);
                return Err(err);
            }
            prune_old_map_caches(cache_path);
            tracing::info!(
                cache = label,
                mb = format!("{:.1}", bytes_to_mb(bytes)),
                write_ms = format!("{:.1}", started.elapsed().as_secs_f64() * 1000.0),
                "persisted native 3D asset disk cache"
            );
            Ok(())
        }
        Err(err) => {
            let _ = fs::remove_file(&tmp_path);
            Err(err)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
    struct DummyAsset {
        name: String,
        blob: Vec<u8>,
    }

    #[test]
    fn round_trips_and_invalidates_on_source_change() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("pak01_dir.vpk");
        fs::write(&src, b"vpk-v1").unwrap();
        let cache = map_cache_path(dir.path(), "de_inferno");
        let fp1 = fingerprint_files([src.as_path()]).unwrap();
        let asset = DummyAsset {
            name: "de_inferno".to_owned(),
            blob: vec![1, 2, 3, 4, 5],
        };
        save_cached_sync(&cache, &fp1, &asset, "test-map").unwrap();

        let loaded: DummyAsset = load_cached(&cache, &fp1, "test-map").unwrap();
        assert_eq!(loaded, asset);

        // Changing source VPK length invalidates the cache immediately.
        fs::write(&src, b"vpk-v2-longer").unwrap();
        let fp2 = fingerprint_files([src.as_path()]).unwrap();
        assert_ne!(fp1, fp2);
        assert!(load_cached::<DummyAsset>(&cache, &fp2, "test-map").is_none());
    }

    #[test]
    fn shared_actor_probes_preserve_messagepack_and_round_trip() {
        use vibe_cs_source_assets::{NativeActorLightingGrid, NativeActorProbes};

        let probes = NativeActorProbes {
            volumes: Vec::new(),
            grid: Some(NativeActorLightingGrid {
                origin: [1.0, 2.0, 3.0],
                step: 32.0,
                dimensions: [1; 3],
                data: vec![[8, 16, 32, 255]],
            }),
        };
        let expected = rmp_serde::to_vec(&Some(&probes)).unwrap();
        let shared = Some(Arc::new(probes));
        assert_eq!(rmp_serde::to_vec(&shared).unwrap(), expected);

        let dir = tempfile::tempdir().unwrap();
        let cache = map_cache_path(dir.path(), "de_test");
        save_cached_sync(&cache, &[], &shared, "probes").unwrap();
        let loaded: Option<Arc<NativeActorProbes>> = load_cached(&cache, &[], "probes").unwrap();
        assert_eq!(loaded, shared);
    }

    #[test]
    fn rejects_previous_scene_schema_with_identical_sources() {
        let dir = tempfile::tempdir().unwrap();
        let cache = map_cache_path(dir.path(), "de_inferno");
        save_cached_sync(&cache, &[], &vec![1_u8], "test-map").unwrap();
        assert_eq!(
            load_cached::<Vec<u8>>(&cache, &[], "test-map"),
            Some(vec![1])
        );
        let mut bytes = fs::read(&cache).unwrap();
        bytes[8..12].copy_from_slice(&21_u32.to_le_bytes());
        fs::write(&cache, bytes).unwrap();
        assert!(load_cached::<Vec<u8>>(&cache, &[], "test-map").is_none());
    }

    #[test]
    fn rejects_corrupted_magic_and_payload() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("pak01_dir.vpk");
        fs::write(&src, b"vpk-v1").unwrap();
        let fp = fingerprint_files([src.as_path()]).unwrap();
        let cache = actor_pack_cache_path(dir.path());
        fs::create_dir_all(cache.parent().unwrap()).unwrap();
        fs::write(&cache, b"BADMAGIC00000000payload").unwrap();
        assert!(load_cached::<DummyAsset>(&cache, &fp, "bad").is_none());
    }

    #[test]
    #[ignore = "requires VIBE_CS2_INSTALL pointing at a real CS2 installation"]
    fn installed_fire_textures_preserve_mips_and_motion_tables() {
        use vibe_cs_source_assets::{Cs2AssetStore, NativeUtilitySprites};

        let root = std::env::var_os("VIBE_CS2_INSTALL").unwrap();
        let sprites = Cs2AssetStore::open(root)
            .unwrap()
            .load_native_utility_sprites()
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let cache = utility_sprites_cache_path(dir.path());
        save_cached_sync(&cache, &[], &sprites, "sprites").unwrap();
        let loaded: NativeUtilitySprites = load_cached(&cache, &[], "sprites").unwrap();
        assert_eq!(loaded.fire_noise, sprites.fire_noise);
        assert_eq!(loaded.fire_motion, sprites.fire_motion);
        assert_eq!(loaded.incendiary_gas_motion, sprites.incendiary_gas_motion);
        assert_eq!(
            loaded.ct_ignition_burst_motion,
            sprites.ct_ignition_burst_motion
        );
        assert_eq!(
            loaded.incendiary_outline_motion,
            sprites.incendiary_outline_motion
        );
        assert_eq!(
            loaded.incendiary_sparks_motion,
            sprites.incendiary_sparks_motion
        );
        assert_eq!(loaded.molotov_center_motion, sprites.molotov_center_motion);
    }

    #[test]
    #[ignore = "benchmarks real CS2 de_inferno cold VPK vs warm disk cache"]
    fn bench_real_inferno_cold_vpk_vs_warm_disk_cache() {
        let candidates = [
            r"E:\SteamLibrary\steamapps\common\Counter-Strike Global Offensive",
            r"C:\Program Files (x86)\Steam\steamapps\common\Counter-Strike Global Offensive",
        ];
        let Some(root) = candidates.into_iter().find(|p| Path::new(p).exists()) else {
            return;
        };
        let store = vibe_cs_source_assets::Cs2AssetStore::open(root).unwrap();
        let sources = store.map_scene_sources("de_inferno").unwrap();
        let fp = fingerprint_files(sources.files()).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let cache = map_cache_path(dir.path(), "de_inferno");

        let t_cold = Instant::now();
        let scene =
            vibe_cs_source_assets::load_native_map_scene_with_store(&store, &sources).unwrap();
        let cold_ms = t_cold.elapsed().as_secs_f64() * 1000.0;

        let t_write = Instant::now();
        save_cached_sync(&cache, &fp, &scene, "de_inferno").unwrap();
        let write_ms = t_write.elapsed().as_secs_f64() * 1000.0;
        let cache_mb = bytes_to_mb(fs::metadata(&cache).unwrap().len());

        let t_warm = Instant::now();
        let loaded: vibe_cs_source_assets::NativeMapScene =
            load_cached(&cache, &fp, "de_inferno").unwrap();
        let warm_ms = t_warm.elapsed().as_secs_f64() * 1000.0;

        assert_eq!(loaded.batches.len(), scene.batches.len());
        assert_eq!(loaded.textures.len(), scene.textures.len());
        assert_eq!(loaded.lighting.actor_probes, scene.lighting.actor_probes);
        eprintln!(
            "[INFERNO CACHE BENCH] cold_vpk={cold_ms:.1}ms  cache_write={write_ms:.1}ms ({cache_mb:.1} MiB)  warm_disk_load={warm_ms:.1}ms  speedup={:.1}x",
            cold_ms / warm_ms.max(0.1)
        );
    }
}
