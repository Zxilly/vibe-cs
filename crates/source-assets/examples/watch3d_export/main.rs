//! `cargo run --release -p vibe-cs-source-assets --example watch3d_export -- GAME_DIR [OUTPUT_DIR]`
//! Static world and initially visible props. Requires `FFmpeg` with libwebp.

// Share the native unsigned HDR decoder without widening the library API.
#[path = "../../src/bc6h/mod.rs"]
mod bc6h;
mod bounds;
mod demand;
mod geometry;
mod gltf;
mod lighting;
mod material;
#[cfg(test)]
mod tests;
mod textures;

use std::{
    env,
    error::Error,
    fs,
    path::{Path, PathBuf},
};

use flate2::{Compression, write::GzEncoder};
use serde_json::json;
use vibe_cs_source_assets::{
    Cs2AssetStore, LightingFallback, NativeMapScene, VpkArchive, load_native_map_scene_with_store,
};

use bounds::Bounds;
type Result<T> = std::result::Result<T, Box<dyn Error + Send + Sync>>;

const MAPS: [(&str, &str, f32); 7] = [
    ("de_ancient", "Ancient", 252.),
    ("de_anubis", "Anubis", 168.),
    ("de_cache", "Cache", 1824.),
    ("de_dust2", "Dust II", 240.),
    ("de_inferno", "Inferno", 304.),
    ("de_mirage", "Mirage", 16.),
    ("de_nuke", "Nuke", -208.),
];

fn main() -> Result<()> {
    let mut args = env::args_os().skip(1);
    let store = Cs2AssetStore::open(args.next().ok_or("expected CS2 game directory")?)?;
    let output = args.next().map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/watch3d/public/maps"),
        PathBuf::from,
    );
    if args.next().is_some() {
        return Err("usage: watch3d_export GAME_DIR [OUTPUT_DIR]".into());
    }
    let mut maps = Vec::new();
    for (id, name, cut) in MAPS {
        let package = VpkArchive::open(store.map_package_path(id)?)?;
        let playable = bounds::playable(&package.read(&format!("maps/{id}.nav"))?)?;
        let radar = store.extract_radar_overview(id)?.radar_transform()?;
        let (size, bounds, lighting, revision) = export(&store, id, &output.join(id))?;
        let min = playable.min[2];
        let max = playable.max[2];
        let floors = if id == "de_nuke" {
            // The verticalsections boundary in de_nuke's shipped overview.
            json!([
                {"name": "Lower", "minZ": min, "maxZ": -495},
                {"name": "Upper", "minZ": -495, "maxZ": max}
            ])
        } else {
            json!([{"name": "Main", "minZ": min, "maxZ": max}])
        };
        maps.push(json!({
            "id": id, "name": name, "glbUrl": format!("/maps/{id}/scene.gltf"),
            "fileSizeBytes": size,
            "sceneRevision": revision,
            "lighting": lighting,
            "boundsMin": bounds.min, "boundsMax": bounds.max, "center": bounds.center(),
            "playableBoundsMin": playable.min, "playableBoundsMax": playable.max,
            "defaultRoofCutZ": cut, "floors": floors,
            "radarPos": {"posX": radar.pos_x, "posY": radar.pos_y, "scale": radar.scale}
        }));
    }
    let manifest = json!({
        "coordSystem": "source2-zup",
        "coordinates": "Raw Source 2 world (x, y, z), Z up, 1 unit per demo unit. For Three.js Y up apply (x, z, -y) once to both map and entities.",
        "maps": maps
    });
    fs::write(
        output.join("manifest.json"),
        serde_json::to_string_pretty(&manifest)? + "\n",
    )?;
    Ok(())
}

fn split_sun(rgb: [f32; 3]) -> ([f32; 3], f32) {
    // NativeLighting already folds brightness and brightnessscale into linear RGB.
    let peak = rgb.into_iter().fold(0., f32::max);
    if peak == 0. {
        (rgb, peak)
    } else {
        (rgb.map(|v| v / peak), peak)
    }
}

fn lighting(scene: &NativeMapScene) -> Result<serde_json::Value> {
    const ENGINE_EXPOSURE_FACTOR: f32 = 2.8;
    let light = &scene.lighting;
    for key in [
        LightingFallback::Sun,
        LightingFallback::Tonemap,
        LightingFallback::Bloom,
    ] {
        if let Some(reason) = scene.report.world.lighting.fallbacks.get(&key) {
            return Err(format!("{key:?}: {reason}").into());
        }
    }
    if light.actor_probes.is_none() {
        return Err("no baked ambient probes".into());
    }
    let (color, intensity) = split_sun(light.sun_color);
    // post_gpu/exposure.rs: fixed exposure including VPOST bias, applied once.
    Ok(json!({
        "sunDirection": light.sun_direction, "sunColor": color, "sunIntensity": intensity,
        "sunShadow": light.sun_shadow, "skyColor": light.sky_color, "groundColor": light.ground_color,
        "fog": {"gradient": light.fog.gradient, "cubemap": light.fog.cubemap,
            "skyTurns": light.fog.fog_backdrop.as_ref().and_then(|b| b.shader).map_or(0., |s| s[0])},
        "exposure": light.tonemap.scale / ENGINE_EXPOSURE_FACTOR,
        "exposureParams": light.exposure_params, "tonemap": light.tonemap, "bloom": light.bloom,
    }))
}

// Store a gzip file, not an HTTP-encoded JSON response. The renderer
// decompresses it explicitly, including on static hosts without compression.
fn write_quality(output: &Path, quality: &serde_json::Value) -> Result<()> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::best());
    serde_json::to_writer(&mut encoder, quality)?;
    fs::write(output.join("quality.json.gz"), encoder.finish()?)?;
    Ok(())
}

fn export(
    store: &Cs2AssetStore,
    id: &str,
    output: &Path,
) -> Result<(usize, Bounds, serde_json::Value, String)> {
    println!("{id}: loading");
    let mut sources = store.map_scene_sources(id)?;
    sources.sky = None;
    let mut scene = load_native_map_scene_with_store(store, &sources)?;
    geometry::prepare(&mut scene);
    let mut lighting = lighting(&scene).map_err(|e| format!("{id}: {e}"))?;
    let props = scene
        .dynamic_props
        .iter()
        .filter(|p| p.initially_visible)
        .flat_map(|p| &p.batches);
    let batches: Vec<_> = scene
        .batches
        .iter()
        .chain(props)
        .filter(|b| !b.indices.is_empty())
        .collect();
    let count = batches.iter().map(|b| b.indices.len() / 3).sum::<usize>();
    println!("{id}: {count} triangles, {} batches", batches.len());
    let mut writer = gltf::Writer::default();
    let mut images = textures::Images::default();
    for batch in &batches {
        writer.materials.push(material::describe(
            batch,
            &scene.materials[batch.material],
            &mut images,
        ));
    }
    fs::create_dir_all(output)?;
    lighting["colorLut"] = lighting::write_color_lut(output, &scene)?;
    let textures = images.write_hd(&scene.textures, output)?;
    let cells = demand::cells(&batches, &scene.materials, &writer.materials);
    images.write(&mut writer, &scene.textures)?;
    let extras = lighting::write(&mut writer, &scene)?;
    geometry::write(&mut writer, &batches, &scene.materials)?;
    let bounds = writer.bounds;
    let (size, revision) = writer.finish(output, id, &extras)?;
    // A texture number or cell is meaningful only for this glTF layout.
    let quality = json!({"sceneRevision": revision, "textures": textures, "cells": cells});
    write_quality(output, &quality)?;
    println!("{id}: {size} bytes");
    Ok((size, bounds, lighting, revision))
}
