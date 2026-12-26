//! Extracts all reusable CS2 cosmetic base assets into content-addressed
//! `sources/<sha256>.glbuf` objects plus a `sources/<catalog_sha256>.json` index
//! for `Watch3D` real-time browser composition.
//!
//! Usage:
//! ```text
//! cargo run --release -p vibe-cs-source-assets --example watch3d_extract_sources -- \
//!   "<cs2 game/csgo dir>" "<output cdn root>" [--weapon-edge 1024] [--sticker-edge 512] [--zstd-level 9] [--dry-run]
//! ```

use std::collections::{BTreeMap, HashMap};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::Instant;

use rayon::prelude::*;
use sha2::{Digest, Sha256};
use vibe_cs_source_assets::{Cs2AssetStore, repack_vtex};

fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn write_object(dir: &Path, id: &str, ext: &str, bytes: &[u8]) -> Result<(), Box<dyn std::error::Error>> {
    let path = dir.join(format!("{id}{ext}"));
    if let Ok(meta) = fs::metadata(&path)
        && meta.is_file()
        && usize::try_from(meta.len()).ok() == Some(bytes.len())
    {
        return Ok(());
    }
    let tmp = dir.join(format!("{id}{ext}.tmp.{}", std::process::id()));
    fs::write(&tmp, bytes)?;
    match fs::rename(&tmp, &path) {
        Ok(()) => Ok(()),
        Err(error) => {
            let _ = fs::remove_file(&tmp);
            if path.is_file() {
                Ok(())
            } else {
                Err(error.into())
            }
        }
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.len() < 2 {
        eprintln!(
            "Usage: watch3d_extract_sources <cs2_dir> <output_root> [--weapon-edge 1024] [--sticker-edge 512] [--zstd-level 9] [--dry-run]"
        );
        std::process::exit(2);
    }
    let cs2_dir = PathBuf::from(&args[0]);
    let output_root = PathBuf::from(&args[1]);
    let mut weapon_edge: u32 = 1024;
    let mut sticker_edge: u32 = 512;
    let mut zstd_level: i32 = 9;
    let mut dry_run = false;

    let mut i = 2;
    while i < args.len() {
        match args[i].as_str() {
            "--weapon-edge" => {
                i += 1;
                weapon_edge = args[i].parse()?;
            }
            "--sticker-edge" => {
                i += 1;
                sticker_edge = args[i].parse()?;
            }
            "--zstd-level" => {
                i += 1;
                zstd_level = args[i].parse()?;
            }
            "--dry-run" => dry_run = true,
            other => return Err(format!("unknown argument: {other}").into()),
        }
        i += 1;
    }

    let start = Instant::now();
    let store = Cs2AssetStore::open(&cs2_dir)?;
    let package = store
        .package()
        .ok_or("pak01_dir.vpk not found in CS2 directory")?;

    eprintln!(
        "Walking CS2 cosmetic dependency graph (weapon_edge={weapon_edge}, sticker_edge={sticker_edge}, zstd_level={zstd_level})..."
    );
    let plan = store.collect_watch3d_sources(weapon_edge, sticker_edge)?;
    eprintln!(
        "Discovered in {:.1}s: weapons={} agents={} gloves={} paint_kits={} stickers={} charms={} total_paths={} missing={}",
        start.elapsed().as_secs_f64(),
        plan.stats.weapons,
        plan.stats.agents,
        plan.stats.gloves,
        plan.stats.paint_kits,
        plan.stats.stickers,
        plan.stats.charms,
        plan.files.len() + 1,
        plan.stats.missing_entries.len(),
    );
    if !plan.stats.missing_entries.is_empty() {
        eprintln!("Sample missing entries (first 15):");
        for entry in plan.stats.missing_entries.iter().take(15) {
            eprintln!("  MISSING: {entry}");
        }
    }

    let sources_dir = output_root.join("sources");
    if !dry_run {
        fs::create_dir_all(&sources_dir)?;
    }

    let items_list: Vec<(String, Option<u32>)> = plan.files.into_iter().collect();
    let total_files = items_list.len();
    let processed = AtomicUsize::new(0);
    let raw_bytes_total = AtomicU64::new(0);
    let packed_bytes_total = AtomicU64::new(0);
    let repacked_textures = AtomicUsize::new(0);

    let results: Result<Vec<(String, String, usize)>, String> = items_list
        .into_par_iter()
        .map_init(
            || package.clone(),
            |archive, (path, max_edge)| {
                let raw = archive
                    .read(&path)
                    .map_err(|e| format!("read {path}: {e}"))?;
                raw_bytes_total.fetch_add(raw.len() as u64, Ordering::Relaxed);
                let data = if let Some(edge) = max_edge {
                    repacked_textures.fetch_add(1, Ordering::Relaxed);
                    repack_vtex(&raw, edge, zstd_level)
                        .map_err(|e| format!("repack {path}: {e}"))?
                } else {
                    raw
                };
                packed_bytes_total.fetch_add(data.len() as u64, Ordering::Relaxed);
                let id = sha256_hex(&data);
                if !dry_run {
                    write_object(&sources_dir, &id, ".glbuf", &data)
                        .map_err(|e| format!("write {path}: {e}"))?;
                }
                let done = processed.fetch_add(1, Ordering::Relaxed) + 1;
                if done.is_multiple_of(2000) || done == total_files {
                    eprintln!("  processed {done}/{total_files} files ({:.1}s)", start.elapsed().as_secs_f64());
                }
                Ok((path, id, data.len()))
            },
        )
        .collect();

    let mut catalog_entries: BTreeMap<String, (String, usize)> = BTreeMap::new();
    let mut unique_objects: HashMap<String, usize> = HashMap::new();

    // Insert slimmed scripts/items/items_game.txt
    let items_id = sha256_hex(&plan.slim_items_game);
    let items_size = plan.slim_items_game.len();
    if !dry_run {
        write_object(&sources_dir, &items_id, ".glbuf", &plan.slim_items_game)?;
    }
    catalog_entries.insert(
        "scripts/items/items_game.txt".to_owned(),
        (items_id.clone(), items_size),
    );
    unique_objects.insert(items_id, items_size);

    for (path, id, size) in results.map_err(std::io::Error::other)? {
        unique_objects.insert(id.clone(), size);
        catalog_entries.insert(path, (id, size));
    }

    #[allow(clippy::cast_precision_loss, reason = "human-readable MiB summary")]
    let to_mb = |bytes: u64| bytes as f64 / (1024.0 * 1024.0);
    let raw_mb = to_mb(raw_bytes_total.load(Ordering::Relaxed));
    let packed_mb = to_mb(packed_bytes_total.load(Ordering::Relaxed));
    let dedup_bytes: u64 = unique_objects.values().map(|&s| s as u64).sum();
    let dedup_mb = to_mb(dedup_bytes);

    // Serialize JSON catalog in sorted key order (matching pack-sources.mjs)
    let mut json_buf = String::with_capacity(catalog_entries.len() * 128);
    json_buf.push('{');
    for (idx, (key, (id, size))) in catalog_entries.iter().enumerate() {
        if idx > 0 {
            json_buf.push(',');
        }
        let key_json = serde_json::to_string(key)?;
        json_buf.push_str(&key_json);
        json_buf.push_str(":{\"id\":\"");
        json_buf.push_str(id);
        json_buf.push_str("\",\"size\":");
        json_buf.push_str(&size.to_string());
        json_buf.push('}');
    }
    json_buf.push('}');
    let catalog_bytes = json_buf.into_bytes();
    let catalog_id = sha256_hex(&catalog_bytes);
    if !dry_run {
        write_object(&sources_dir, &catalog_id, ".json", &catalog_bytes)?;
    }

    eprintln!("\n=== Watch3D Sources Summary ===");
    eprintln!("Total virtual paths : {}", catalog_entries.len());
    eprintln!("Unique .glbuf objs  : {}", unique_objects.len());
    eprintln!("Repacked .vtex_c    : {}", repacked_textures.load(Ordering::Relaxed));
    eprintln!("Slim items_game.txt : {:.1} KB", to_mb(items_size as u64) * 1024.0);
    eprintln!("Catalog JSON size   : {:.2} MB", to_mb(catalog_bytes.len() as u64));
    eprintln!("Raw VPK bytes       : {raw_mb:.1} MB");
    eprintln!("After repack        : {packed_mb:.1} MB");
    eprintln!("After SHA-256 dedup : {:.1} MB ({:.2} GB)", dedup_mb, dedup_mb / 1024.0);
    eprintln!("Elapsed             : {:.1}s", start.elapsed().as_secs_f64());
    println!("VITE_SOURCE_CATALOG={catalog_id}");
    if !dry_run {
        eprintln!(
            "Wrote catalog to {}",
            sources_dir.join(format!("{catalog_id}.json")).display()
        );
    }
    Ok(())
}
