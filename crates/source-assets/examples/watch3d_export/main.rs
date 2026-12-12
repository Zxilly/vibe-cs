//! `cargo run --release -p vibe-cs-source-assets --example watch3d_export -- GAME_DIR [OUTPUT_DIR]`
//! Static miniature LOD: keep the original coordinates of surviving vertices;
//! omit sky, decals, translucent effects and dynamic entities. The native
//! material classifier already rejects editor helpers and sky occluders.

mod bounds;
mod color;
mod glb;
#[cfg(test)]
mod tests;

use std::{
    env,
    error::Error,
    fs,
    path::{Path, PathBuf},
};

use meshoptimizer_rs::{Positions, SimplifyOptions, SimplifySettings, Workspace, simplify};
use rayon::prelude::*;
use serde_json::json;
use vibe_cs_source_assets::{
    Cs2AssetStore, LightingFallback, NativeAlphaMode, NativeMapScene, VpkArchive,
    load_native_map_scene_with_store,
};

use bounds::Bounds;
use color::Albedo;

// Absolute meshoptimizer error targets in Source units, tuned for the web
// budget. Roof cuts favor the main routes over the highest climbable props.
const MAPS: [(&str, &str, f32, f32); 7] = [
    ("de_ancient", "Ancient", 4., 252.),
    ("de_anubis", "Anubis", 1.6, 168.),
    ("de_cache", "Cache", 1.9, 1824.),
    ("de_dust2", "Dust II", 1.2, 240.),
    ("de_inferno", "Inferno", 2.9, 304.),
    ("de_mirage", "Mirage", 0.55, 16.),
    ("de_nuke", "Nuke", 1.35, -208.),
];

fn main() -> Result<(), Box<dyn Error>> {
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
    let mut exports = Vec::new();
    for (id, name, error, cut) in MAPS {
        let package = VpkArchive::open(store.map_package_path(id)?)?;
        let playable = bounds::playable(&package.read(&format!("maps/{id}.nav"))?)?;
        let radar = store.extract_radar_overview(id)?.radar_transform()?;
        let (glb, bounds, lighting) = export(&store, id, error)?;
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
            "id": id, "name": name, "glbUrl": format!("/maps/{id}.glb"),
            "fileSizeBytes": glb.len(),
            "lighting": lighting,
            "boundsMin": bounds.min, "boundsMax": bounds.max, "center": bounds.center(),
            "playableBoundsMin": playable.min, "playableBoundsMax": playable.max,
            "defaultRoofCutZ": cut, "floors": floors,
            "radarPos": {"posX": radar.pos_x, "posY": radar.pos_y, "scale": radar.scale}
        }));
        exports.push((format!("{id}.glb"), glb));
    }
    let manifest = json!({
        "coordSystem": "source2-zup",
        "coordinates": "Raw Source 2 world (x, y, z), Z up, 1 unit per demo unit. For Three.js Y up apply (x, z, -y) once to both map and entities.",
        "maps": maps
    });
    fs::create_dir_all(&output)?;
    for (name, bytes) in exports {
        fs::write(output.join(name), bytes)?;
    }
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

fn lighting(scene: &NativeMapScene) -> Result<serde_json::Value, Box<dyn Error>> {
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
        "exposure": light.tonemap.scale / ENGINE_EXPOSURE_FACTOR,
        "exposureParams": light.exposure_params, "tonemap": light.tonemap, "bloom": light.bloom,
    }))
}

fn export(
    store: &Cs2AssetStore,
    id: &str,
    error: f32,
) -> Result<(Vec<u8>, Bounds, serde_json::Value), Box<dyn Error>> {
    let mut sources = store.map_scene_sources(id)?;
    sources.sky = None;
    let scene = load_native_map_scene_with_store(store, &sources)?;
    let lighting = lighting(&scene).map_err(|e| format!("{id}: {e}"))?;
    let batches = scene
        .batches
        .par_iter()
        .filter(|batch| {
            let material = &scene.materials[batch.material];
            !batch.overlay
                && (material.is_water
                    || matches!(
                        material.alpha,
                        NativeAlphaMode::Opaque | NativeAlphaMode::Cutout
                    ))
        })
        .map(|batch| {
            // Collapse edges within each material. Do not use the vertex-updating
            // variant: an index into the input always points at a real world vertex.
            let settings = SimplifySettings {
                target_index_count: 0,
                target_error: error,
                options: SimplifyOptions::ERROR_ABSOLUTE
                    | SimplifyOptions::PRUNE
                    | SimplifyOptions::PERMISSIVE,
            };
            let lod = simplify(
                &batch.indices,
                Positions::from_packed(&batch.positions),
                settings,
                &mut Workspace::default(),
            )?;
            Ok((batch, lod.indices))
        })
        .collect::<Result<Vec<_>, meshoptimizer_rs::Error>>()?;
    let mut writer = glb::Writer::default();
    for (batch, indices) in batches {
        if indices.is_empty() {
            continue;
        }
        let albedo = Albedo::new(&scene.materials[batch.material], &scene.textures)?;
        let triangles = indices.as_chunks::<3>().0;
        for triangle in triangles {
            writer.triangle(triangle.map(|index| {
                let i = index as usize;
                (batch.positions[i], albedo.vertex(batch, i))
            }));
        }
    }
    let count = writer.triangles;
    let (bytes, bounds) = writer.finish(id)?;
    println!("{id}: {count} triangles, {} bytes", bytes.len());
    Ok((bytes, bounds, lighting))
}
