//! Export the native renderer's coarse six-face irradiance average and sun
//! visibility. Leave full-resolution HDR probe volumes in the local VPK.
//! `cargo run --release -p vibe-cs-source-assets --example watch3d_probes -- GAME_DIR MAP_DIR OUT_DIR [MAP...]`
use flate2::{Compression, write::GzEncoder};
use serde_json::{Value, json};
use std::{env, fs, io::Write, path::PathBuf};
use vibe_cs_source_assets::{Cs2AssetStore, load_native_map_scene_with_store};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = env::args().skip(1);
    let store = Cs2AssetStore::open(args.next().ok_or("missing CS2 directory")?)?;
    let maps = PathBuf::from(args.next().ok_or("missing map directory")?);
    let out = PathBuf::from(args.next().ok_or("missing output directory")?);
    let only: Vec<_> = args.collect();
    let manifest: Value = serde_json::from_slice(&fs::read(maps.join("manifest.json"))?)?;
    for entry in manifest["maps"].as_array().ok_or("missing map list")? {
        let id = entry["id"].as_str().ok_or("missing map id")?;
        if !only.is_empty() && !only.iter().any(|key| key == id) {
            continue;
        }
        let revision = entry["sceneRevision"]
            .as_str()
            .ok_or("missing scene revision")?;
        let mut source = store.map_scene_sources(id)?;
        source.sky = None;
        let scene = load_native_map_scene_with_store(&store, &source)?;
        let grid = scene
            .lighting
            .actor_probes
            .as_ref()
            .and_then(|p| p.grid.as_ref())
            .ok_or_else(|| format!("{id}: no actor lighting grid"))?;
        let header = json!({"revision":revision,"origin":grid.origin,"step":grid.step,"dimensions":grid.dimensions});
        let mut compressed = GzEncoder::new(Vec::new(), Compression::best());
        writeln!(compressed, "{header}")?;
        compressed.write_all(bytemuck::cast_slice(&grid.data))?;
        let bytes = compressed.finish()?;
        fs::create_dir_all(out.join(id))?;
        fs::write(
            out.join(id).join(format!("probes-{revision}.glbuf")),
            &bytes,
        )?;
        println!("{id}: {header}, {} bytes", bytes.len());
    }
    Ok(())
}
