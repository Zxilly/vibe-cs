//! Extracts all reusable CS2 first-person and third-person cosmetic base assets
//! into content-addressed `sources/<sha256>.glbuf` objects plus a
//! `sources/<catalog_sha256>.json` index for `Watch3D` real-time browser composition.
//!
//! Usage:
//! ```text
//! cargo run --release -p vibe-cs-source-assets --example watch3d_extract_sources -- \
//!   "<cs2 game/csgo dir>" "<output cdn root>" \
//!   [--weapon-edge 1024] [--agent-edge 512] [--sticker-edge 512] \
//!   [--webp-quality 88] [--zstd-level 12] [--dry-run]
//! ```

use std::collections::{BTreeMap, HashMap};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::Instant;

use rayon::prelude::*;
use sha2::{Digest, Sha256};
use vibe_cs_source_assets::{
    Cs2AssetStore, WORLD_POSE_PATH, Watch3dSourceTarget, Watch3dTextureUsage, repack_vtex,
    repack_vtex_with_webp,
};

fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn zstd_if_smaller(raw: Vec<u8>, level: i32) -> Result<Vec<u8>, String> {
    let compressed =
        zstd::bulk::compress(&raw, level).map_err(|error| format!("zstd compress: {error}"))?;
    Ok(if compressed.len() < raw.len() {
        compressed
    } else {
        raw
    })
}

fn encode_webp_pixels(
    width: u32,
    height: u32,
    rgba: &[u8],
    has_alpha: bool,
    quality: f32,
) -> Vec<u8> {
    let mem = if has_alpha {
        webp::Encoder::from_rgba(rgba, width, height).encode(quality)
    } else {
        let mut rgb = Vec::with_capacity((width as usize) * (height as usize) * 3);
        for &[r, g, b, _] in rgba.as_chunks::<4>().0 {
            rgb.extend_from_slice(&[r, g, b]);
        }
        webp::Encoder::from_rgb(&rgb, width, height).encode(quality)
    };
    mem.to_vec()
}

fn write_object(
    dir: &Path,
    id: &str,
    ext: &str,
    bytes: &[u8],
) -> Result<(), Box<dyn std::error::Error>> {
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
            "Usage: watch3d_extract_sources <cs2_dir> <output_root> [--weapon-edge 1024] [--agent-edge 512] [--sticker-edge 512] [--webp-quality 88] [--zstd-level 12] [--dry-run]"
        );
        std::process::exit(2);
    }
    let cs2_dir = PathBuf::from(&args[0]);
    let output_root = PathBuf::from(&args[1]);
    let mut weapon_edge: u32 = 1024;
    let mut agent_edge: u32 = 512;
    let mut sticker_edge: u32 = 512;
    let mut webp_quality: f32 = 88.0;
    let mut zstd_level: i32 = 12;
    let mut dry_run = false;

    let mut i = 2;
    while i < args.len() {
        match args[i].as_str() {
            "--weapon-edge" => {
                i += 1;
                weapon_edge = args[i].parse()?;
            }
            "--agent-edge" => {
                i += 1;
                agent_edge = args[i].parse()?;
            }
            "--sticker-edge" => {
                i += 1;
                sticker_edge = args[i].parse()?;
            }
            "--webp-quality" => {
                i += 1;
                webp_quality = args[i].parse()?;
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
        "Walking CS2 cosmetic graph (weapon={weapon_edge}, agent={agent_edge}, sticker={sticker_edge}, webp_q={webp_quality}, zstd={zstd_level})..."
    );
    let plan = store.collect_watch3d_sources(weapon_edge, agent_edge, sticker_edge)?;
    eprintln!(
        "Discovered in {:.1}s: weapons={} agents={} gloves={} paint_kits={} stickers={} charms={} total_paths={} missing={}",
        start.elapsed().as_secs_f64(),
        plan.stats.weapons,
        plan.stats.agents,
        plan.stats.gloves,
        plan.stats.paint_kits,
        plan.stats.stickers,
        plan.stats.charms,
        plan.files.len() + 2,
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

    let items_list: Vec<(String, Watch3dSourceTarget)> = plan.files.into_iter().collect();
    let total_files = items_list.len();
    let processed = AtomicUsize::new(0);
    let raw_bytes_total = AtomicU64::new(0);
    let packed_bytes_total = AtomicU64::new(0);
    let color_tex_count = AtomicUsize::new(0);
    let color_tex_bytes = AtomicU64::new(0);
    let data_tex_count = AtomicUsize::new(0);
    let data_tex_bytes = AtomicU64::new(0);
    let bin_bytes = AtomicU64::new(0);

    let results: Result<Vec<(String, String, usize)>, String> = items_list
        .into_par_iter()
        .map_init(
            || package.clone(),
            |archive, (path, target)| {
                let raw = archive
                    .read(&path)
                    .map_err(|e| format!("read {path}: {e}"))?;
                raw_bytes_total.fetch_add(raw.len() as u64, Ordering::Relaxed);
                let data = match target {
                    Watch3dSourceTarget::Texture { max_edge, usage } => match usage {
                        Watch3dTextureUsage::Color => {
                            let out = repack_vtex_with_webp(
                                &raw,
                                max_edge,
                                zstd_level,
                                |w, h, px, alpha| {
                                    Ok(encode_webp_pixels(w, h, px, alpha, webp_quality))
                                },
                            )
                            .map_err(|e| format!("webp repack {path}: {e}"))?;
                            color_tex_count.fetch_add(1, Ordering::Relaxed);
                            color_tex_bytes.fetch_add(out.len() as u64, Ordering::Relaxed);
                            out
                        }
                        Watch3dTextureUsage::Data => {
                            let out = repack_vtex(&raw, max_edge, zstd_level)
                                .map_err(|e| format!("zstd repack {path}: {e}"))?;
                            data_tex_count.fetch_add(1, Ordering::Relaxed);
                            data_tex_bytes.fetch_add(out.len() as u64, Ordering::Relaxed);
                            out
                        }
                    },
                    Watch3dSourceTarget::Binary => {
                        let out = zstd_if_smaller(raw, zstd_level)?;
                        bin_bytes.fetch_add(out.len() as u64, Ordering::Relaxed);
                        out
                    }
                };
                packed_bytes_total.fetch_add(data.len() as u64, Ordering::Relaxed);
                let id = sha256_hex(&data);
                if !dry_run {
                    write_object(&sources_dir, &id, ".glbuf", &data)
                        .map_err(|e| format!("write {path}: {e}"))?;
                }
                let done = processed.fetch_add(1, Ordering::Relaxed) + 1;
                if done.is_multiple_of(2000) || done == total_files {
                    eprintln!(
                        "  processed {done}/{total_files} files ({:.1}s)",
                        start.elapsed().as_secs_f64()
                    );
                }
                Ok((path, id, data.len()))
            },
        )
        .collect();

    let mut catalog_entries: BTreeMap<String, (String, usize)> = BTreeMap::new();
    let mut unique_objects: HashMap<String, usize> = HashMap::new();

    // Insert Zstd-compressed slim items_game.txt and world_pose.json
    let items_packed =
        zstd_if_smaller(plan.slim_items_game, zstd_level).map_err(std::io::Error::other)?;
    let items_id = sha256_hex(&items_packed);
    let items_size = items_packed.len();
    if !dry_run {
        write_object(&sources_dir, &items_id, ".glbuf", &items_packed)?;
    }
    catalog_entries.insert(
        "scripts/items/items_game.txt".to_owned(),
        (items_id.clone(), items_size),
    );
    unique_objects.insert(items_id, items_size);

    let pose_packed =
        zstd_if_smaller(plan.world_pose_json, zstd_level).map_err(std::io::Error::other)?;
    let pose_id = sha256_hex(&pose_packed);
    let pose_size = pose_packed.len();
    if !dry_run {
        write_object(&sources_dir, &pose_id, ".glbuf", &pose_packed)?;
    }
    catalog_entries.insert(WORLD_POSE_PATH.to_owned(), (pose_id.clone(), pose_size));
    unique_objects.insert(pose_id, pose_size);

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

    eprintln!("\n=== Watch3D Sources Summary (Plan B + 3P Agents/Weapons) ===");
    eprintln!("Total virtual paths : {}", catalog_entries.len());
    eprintln!("Unique .glbuf objs  : {}", unique_objects.len());
    eprintln!(
        "Color .vtex (WebP)  : {} files, {:.1} MB",
        color_tex_count.load(Ordering::Relaxed),
        to_mb(color_tex_bytes.load(Ordering::Relaxed))
    );
    eprintln!(
        "Data .vtex (Zstd)   : {} files, {:.1} MB",
        data_tex_count.load(Ordering::Relaxed),
        to_mb(data_tex_bytes.load(Ordering::Relaxed))
    );
    eprintln!(
        "Models/Mats (Zstd)  : {:.1} MB",
        to_mb(bin_bytes.load(Ordering::Relaxed))
    );
    eprintln!(
        "Slim items_game.txt : {:.1} KB (zstd)",
        to_mb(items_size as u64) * 1024.0
    );
    eprintln!(
        "world_pose.json     : {:.1} KB (zstd)",
        to_mb(pose_size as u64) * 1024.0
    );
    eprintln!(
        "Catalog JSON size   : {:.2} MB",
        to_mb(catalog_bytes.len() as u64)
    );
    eprintln!("Raw VPK bytes       : {raw_mb:.1} MB");
    eprintln!("After repack        : {packed_mb:.1} MB");
    eprintln!(
        "After SHA-256 dedup : {dedup_mb:.1} MB ({:.2} GiB / {:.2} GB decimal)",
        dedup_mb / 1024.0,
        dedup_mb * (1024.0 * 1024.0 / 1e9)
    );
    eprintln!(
        "Elapsed             : {:.1}s",
        start.elapsed().as_secs_f64()
    );
    println!("VITE_SOURCE_CATALOG={catalog_id}");
    if !dry_run {
        eprintln!(
            "Wrote catalog to {}",
            sources_dir.join(format!("{catalog_id}.json")).display()
        );
    }
    Ok(())
}
