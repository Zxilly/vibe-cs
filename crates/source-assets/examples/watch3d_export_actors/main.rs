//! Export real CS2 CT/T agent models and all CS2 weapons/equipment to static glTF 2.0 `.glb`.
//!
//! Usage: `cargo run --release -p vibe-cs-source-assets --example watch3d_export_actors -- <cs2-game-dir> [output-dir]`

use std::{collections::BTreeMap, error::Error, fs, path::Path};

use rayon::prelude::*;
use serde_json::{Value, json};
use vibe_cs_source_assets::{Cs2AssetStore, NativePoseClass, NativeWeaponEntry};

mod geometry;
mod glb;
mod pose;
#[cfg(test)]
mod tests;

type Result<T> = std::result::Result<T, Box<dyn Error>>;
type EncodedModel = (Value, Vec<u8>);

const DEFAULT_CT_AGENT_ID: u16 = 5037; // ctm_sas
const DEFAULT_T_AGENT_ID: u16 = 5036; // tm_phoenix

fn index(value: &Value) -> Result<usize> {
    Ok(usize::try_from(
        value.as_u64().ok_or("invalid index or length")?,
    )?)
}

fn array(value: &Value) -> Result<&[Value]> {
    Ok(value.as_array().ok_or("missing array")?)
}

/// Converts a CS2 schema item name (e.g. `weapon_ak47`, `item_defuser`) to a
/// manifest key accepted by `Operator.ts` (`/^[a-z0-9_]+$/`).
fn canonical_weapon_id(name: &str) -> Option<String> {
    let stripped = name
        .strip_prefix("weapon_")
        .or_else(|| name.strip_prefix("item_"))
        .unwrap_or(name)
        .to_ascii_lowercase();
    let valid = !stripped.is_empty()
        && !matches!(stripped.as_str(), "ct" | "t")
        && stripped
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
    valid.then_some(stripped)
}

/// Deduplicates `kit.weapons` by canonical weapon ID, keeping the lowest item def index.
fn collect_weapon_targets(entries: &[NativeWeaponEntry]) -> Vec<(String, u16, NativePoseClass)> {
    let mut by_id: BTreeMap<String, (u16, NativePoseClass)> = BTreeMap::new();
    for entry in entries {
        let Some(id) = canonical_weapon_id(&entry.name) else {
            continue;
        };
        by_id
            .entry(id)
            .and_modify(|existing| {
                if entry.item < existing.0 {
                    *existing = (entry.item, entry.pose_class);
                }
            })
            .or_insert((entry.item, entry.pose_class));
    }
    by_id
        .into_iter()
        .map(|(id, (item, class))| (id, item, class))
        .collect()
}

fn export_from_cs2(game_dir: &Path, output: &Path) -> Result<()> {
    let store = Cs2AssetStore::open(game_dir)?;
    let kit = store.load_native_animation_kit()?;

    // 1. Load CT & T third-person agent models in parallel.
    let (ct_res, t_res) = rayon::join(
        || store.load_native_agent(DEFAULT_CT_AGENT_ID, None, None, false),
        || store.load_native_agent(DEFAULT_T_AGENT_ID, None, None, false),
    );
    let ct_model = ct_res?;
    let t_model = t_res?;

    let ct_baked = pose::bake_agent(&ct_model, &kit);
    let t_baked = pose::bake_agent(&t_model, &kit);
    let (ct_entry, ct_glb) = glb::encode_model(&ct_model, &ct_baked, "/actors/ct.glb")?;
    let (t_entry, t_glb) = glb::encode_model(&t_model, &t_baked, "/actors/t.glb")?;

    // 2. Load and encode ALL CS2 weapons & equipment in parallel.
    let targets = collect_weapon_targets(&kit.weapons);
    let weapon_results: Vec<(String, std::result::Result<EncodedModel, String>)> = targets
        .par_iter()
        .map(|(id, item_def, pose_class)| {
            let res = store
                .load_native_weapon(*item_def, None, [None; 5], false, None, None, false)
                .map_err(|err| err.to_string())
                .and_then(|model| {
                    let baked = pose::bake_weapon(&model, &kit, *pose_class);
                    let manifest_path = format!("/actors/weapons/{id}.glb");
                    glb::encode_model(&model, &baked, &manifest_path)
                        .map_err(|err| err.to_string())
                });
            (id.clone(), res)
        })
        .collect();

    let mut manifest = BTreeMap::new();
    let mut files: Vec<(String, Vec<u8>)> = Vec::with_capacity(2 + weapon_results.len());
    let mut total_bytes = 0usize;

    total_bytes += ct_glb.len() + t_glb.len();
    manifest.insert("ct".to_owned(), ct_entry);
    manifest.insert("t".to_owned(), t_entry);
    files.push(("ct.glb".to_owned(), ct_glb));
    files.push(("t.glb".to_owned(), t_glb));

    let mut failed = Vec::new();
    for (id, result) in weapon_results {
        match result {
            Ok((entry, bytes)) => {
                total_bytes += bytes.len();
                manifest.insert(id.clone(), entry);
                files.push((format!("weapons/{id}.glb"), bytes));
            }
            Err(err) => failed.push((id, err)),
        }
    }

    if !failed.is_empty() {
        eprintln!("Skipped {} weapons:", failed.len());
        for (id, err) in &failed {
            eprintln!("  - {id}: {err}");
        }
    }

    fs::create_dir_all(output.join("weapons"))?;
    for (rel_path, bytes) in &files {
        fs::write(output.join(rel_path), bytes)?;
    }
    fs::write(
        output.join("manifest.json"),
        serde_json::to_string_pretty(&manifest)? + "\n",
    )?;

    println!(
        "Exported {} models ({} weapons, {} bytes) to {}",
        manifest.len(),
        manifest.len().saturating_sub(2),
        total_bytes,
        output.display()
    );
    Ok(())
}

fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let game_dir = args
        .next()
        .ok_or("usage: watch3d_export_actors <cs2-game-dir> [output-dir]")?;
    let output = args.next().map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/watch3d/public/actors"),
        Into::into,
    );
    export_from_cs2(Path::new(&game_dir), &output)
}
