//! Scenes of installed maps, measured.
//!
//! `VIBE_CS2_INSTALL=<install root> VIBE_SCENE_OUT=<directory> cargo test
//! --release -p vibe-cs-source-assets map_scene::real_install --
//! --ignored --nocapture`
//!
//! `VIBE_CS2_MAPS=de_mirage,de_nuke` names the maps (default Mirage). Each is
//! written as `<map>.vmsc` into `VIBE_SCENE_OUT`. `VIBE_SCENE_SAMPLES=1` also
//! writes `<map>.samples.json`, source triangles and texture checksums for an
//! independent reader to look up in the artifact.
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    time::Instant,
};

use serde_json::json;

use super::{tests::Decoded, *};
use crate::{Cs2AssetStore, MapRenderBatch};

fn install() -> Cs2AssetStore {
    let root = std::env::var_os("VIBE_CS2_INSTALL").expect("VIBE_CS2_INSTALL");
    Cs2AssetStore::open(PathBuf::from(root)).expect("installation")
}

fn maps() -> Vec<String> {
    std::env::var("VIBE_CS2_MAPS")
        .unwrap_or_else(|_| "de_mirage".to_owned())
        .split(',')
        .map(str::to_owned)
        .collect()
}

fn open(paths: &[PathBuf]) -> Vec<VpkArchive> {
    paths
        .iter()
        .map(|path| VpkArchive::open(path).expect("package"))
        .collect()
}

#[allow(clippy::cast_precision_loss, reason = "sizes for printing")]
fn mib(bytes: usize) -> f64 {
    bytes as f64 / 1_048_576.0
}

/// Triangles drawn and missing, and what the missing ones lack.
fn report_coverage(label: &str, world: &MapRenderReport, drawn: u64) {
    let mut reasons = BTreeMap::<String, (usize, u64)>::new();
    let mut missing = 0;
    for skip in world.skipped_materials.values() {
        let entry = reasons.entry(format!("{:?}", skip.reason)).or_default();
        entry.0 += 1;
        entry.1 += skip.triangles;
        if skip.reason.is_missing() {
            missing += skip.triangles;
        }
    }
    #[allow(clippy::cast_precision_loss, reason = "a percentage")]
    let share = 100.0 * missing as f64 / (missing + drawn).max(1) as f64;
    println!(
        "{label}: {drawn} triangles drawn, {missing} missing ({share:.3}%); skips by reason (materials, triangles): {reasons:?}"
    );
    for (name, skip) in &world.skipped_materials {
        if skip.reason.is_missing() && skip.triangles > drawn / 1000 {
            println!("    {:?} {} {name}", skip.reason, skip.triangles);
        }
    }
}

#[test]
#[ignore = "requires VIBE_CS2_INSTALL pointing at a real CS2 installation"]
fn measures_what_the_addon_and_engine_packages_add() {
    let store = install();
    for map in maps() {
        let full = store.map_scene_package_paths(&map).expect("packages");
        let shared = store.content_root().join("pak01_dir.vpk");
        let baseline = [full[0].clone(), shared];
        println!("\n== {map}");
        for (label, paths) in [
            ("map + csgo pak01", &baseline[..]),
            ("search order", &full[..]),
        ] {
            let opened = open(paths);
            let packages = opened.iter().collect::<Vec<_>>();
            let render = map_render::assemble_packages(&packages, &map).expect("assembly");
            report_coverage(label, &render.report, triangle_count(&render));
        }
    }
}

fn triangle_count(render: &MapRender) -> u64 {
    render
        .batches
        .iter()
        .map(|batch| batch.triangles.len() as u64)
        .sum()
}

/// Some triangles of the source, with what an artifact must say about them.
fn write_samples(path: &std::path::Path, render: &MapRender, textures: &mut PackageTextures<'_>) {
    const SAMPLES: usize = 4000;
    let total = render
        .batches
        .iter()
        .map(|batch| batch.triangles.len())
        .sum::<usize>();
    let stride = (total / SAMPLES).max(1);
    let mut seen = 0;
    let mut samples = Vec::new();
    for batch in &render.batches {
        // Every batch is represented, however small.
        for (ordinal, triangle) in batch.triangles.iter().enumerate() {
            if ordinal == 0 || seen % stride == 0 {
                samples.push(sample(batch, *triangle));
            }
            seen += 1;
        }
    }
    let colors = render
        .batches
        .iter()
        .filter_map(|batch| batch.surface.color_texture.clone())
        .collect::<BTreeSet<_>>();
    let colors = colors
        .into_iter()
        .filter_map(|name| {
            let chain = textures.color(&name).ok()?;
            let levels = chain
                .mips
                .iter()
                .map(|mip| json!([mip.width, mip.height, crc32fast::hash(&mip.data)]))
                .collect::<Vec<_>>();
            Some((name, levels))
        })
        .collect::<BTreeMap<_, _>>();
    let mut layers = BTreeMap::<(bool, i32), usize>::new();
    for batch in &render.batches {
        *layers
            .entry((batch.overlay || batch.surface.overlay, batch.overlay_order))
            .or_default() += batch.triangles.len();
    }
    let vertices = render
        .batches
        .iter()
        .map(|batch| batch.positions.len())
        .sum::<usize>();
    let document = json!({
        "triangles": total,
        "vertices": vertices,
        "layers": layers
            .into_iter()
            .map(|((overlay, order), count)| json!([overlay, order, count]))
            .collect::<Vec<_>>(),
        "textures": colors,
        "samples": samples,
    });
    std::fs::write(path, serde_json::to_vec(&document).expect("JSON")).expect("samples");
}

fn sample(batch: &MapRenderBatch, triangle: [u32; 3]) -> serde_json::Value {
    let corners = triangle.map(|index| index as usize);
    let surface = &batch.surface;
    json!({
        "material": batch.material,
        "texture": surface.color_texture,
        "tint": surface.tint,
        "modelTintAmount": surface.model_tint_amount,
        "overlay": batch.overlay || surface.overlay,
        "order": batch.overlay_order,
        "twoSided": surface.two_sided,
        "uvScale": surface.uv_scale,
        "positions": corners.map(|index| batch.positions[index]),
        "uvs": corners.map(|index| batch.uvs[index]),
        "instanceTints": corners.map(|index| batch.tints[index]),
    })
}

/// How far the quantised coordinates of each batch can be off, in texels.
fn report_coordinate_steps(scene: &Decoded) {
    let manifest = &scene.manifest;
    let mut bounds = manifest
        .batches
        .iter()
        .filter_map(|batch| {
            let material = &manifest.materials[batch.material];
            let top = &manifest.textures[material.texture?].mips[0];
            #[allow(clippy::cast_precision_loss, reason = "a texture edge")]
            let edges = [top.width as f32, top.height as f32];
            let read = scene.uvs(batch);
            let worst = (0..2)
                // A flat axis is stored exactly, whatever its step says.
                .filter(|&i| {
                    read.iter()
                        .any(|uv| uv[i].to_bits() != batch.uv_origin[i].to_bits())
                })
                .map(|i| batch.uv_step[i] / 2.0 * material.uv_scale[i].abs() * edges[i])
                .fold(0.0_f32, f32::max);
            Some((worst, batch.index_count / 3))
        })
        .collect::<Vec<_>>();
    bounds.sort_by(|a, b| a.0.total_cmp(&b.0));
    let total = bounds.iter().map(|b| b.1).sum::<usize>();
    let over = |limit: f32| {
        bounds
            .iter()
            .filter(|b| b.0 > limit)
            .map(|b| b.1)
            .sum::<usize>()
    };
    println!(
        "textured triangles {total}; in a batch whose half step exceeds 0.25 texel {}, 1 texel {}, 4 texels {}",
        over(0.25),
        over(1.0),
        over(4.0)
    );
}

fn report_scene(scene: &MapScene) {
    let report = &scene.report;
    println!(
        "artifact {:.1} MiB: textures {:.1} MiB in {}, geometry and manifest {:.1} MiB",
        mib(scene.bytes.len()),
        mib(report.texture_bytes),
        report.textures,
        mib(scene.bytes.len() - report.texture_bytes)
    );
    println!(
        "{} triangles, {} vertices, {} batches, {} materials",
        report.triangles, report.vertices, report.batches, report.materials
    );
    let decoded = Decoded::new(&scene.bytes);
    println!(
        "max position error {:.4} units (steps {:?}, origin {:?}); max UV error {:.4} texels",
        report.max_position_error,
        decoded.manifest.position.step,
        decoded.manifest.position.origin,
        report.max_uv_error_texels
    );
    report_coordinate_steps(&decoded);
    println!("unread tint masks: {:?}", report.unread_tint_masks);
}

#[test]
#[ignore = "requires VIBE_CS2_INSTALL and VIBE_SCENE_OUT"]
fn writes_the_scenes_of_installed_maps() {
    let store = install();
    let out = PathBuf::from(std::env::var_os("VIBE_SCENE_OUT").expect("VIBE_SCENE_OUT"));
    std::fs::create_dir_all(&out).expect("output directory");
    let mut failures = Vec::new();
    for map in maps() {
        println!("\n== {map}");
        let paths = store.map_scene_package_paths(&map).expect("packages");
        println!(
            "packages: {:?}",
            paths
                .iter()
                .map(|path| path.strip_prefix(store.installation_root()).unwrap_or(path))
                .collect::<Vec<_>>()
        );
        let started = Instant::now();
        let opened = open(&paths);
        let packages = opened.iter().collect::<Vec<_>>();
        let render = map_render::assemble_packages(&packages, &map).expect("assembly");
        let assembled = started.elapsed();
        report_coverage("assembled", &render.report, triangle_count(&render));
        let clipped = render
            .batches
            .iter()
            .filter(|batch| batch.surface.tint.iter().any(|&channel| channel > 1.0))
            .map(|batch| batch.triangles.len())
            .sum::<usize>();
        println!("triangles whose material tint exceeds 1 and is clipped: {clipped}");
        let mut textures = PackageTextures(&packages);
        if std::env::var_os("VIBE_SCENE_SAMPLES").is_some() {
            write_samples(
                &out.join(format!("{map}.samples.json")),
                &render,
                &mut textures,
            );
        }
        // Sampling reads textures of its own and is not part of the time.
        let finishing = Instant::now();
        match finish(render, &mut textures, &map, MAP_SCENE_MAX_BYTES) {
            Ok(scene) => {
                let finished = finishing.elapsed();
                println!(
                    "time {:.1?}: assembly {assembled:.1?}, textures and encoding {finished:.1?}",
                    assembled + finished
                );
                report_coverage("written", &scene.report.world, scene.report.triangles);
                let path = out.join(format!("{map}.vmsc"));
                std::fs::write(&path, &scene.bytes).expect("artifact");
                let before = Instant::now();
                validate_map_scene(&scene.bytes).expect("valid artifact");
                println!("validated in {:.2?}", before.elapsed());
                report_scene(&scene);
            }
            Err(error) => {
                println!("failed after {:.1?}: {error}", started.elapsed());
                failures.push(map);
            }
        }
    }
    assert!(failures.is_empty(), "failed: {failures:?}");
}
