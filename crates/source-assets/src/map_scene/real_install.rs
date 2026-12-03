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
//!
//! `builds_the_scenes_of_installed_maps` does only what the application does,
//! so that a run of one map measures the memory and time of a build.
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
        let full = store.map_scene_sources(&map).expect("sources").packages;
        let shared = store.content_root().join("pak01_dir.vpk");
        let baseline = [full[0].clone(), shared];
        println!("\n== {map}");
        for (label, paths) in [
            ("map + csgo pak01", &baseline[..]),
            ("search order", &full[..]),
        ] {
            let opened = open(paths);
            let packages = opened.iter().collect::<Vec<_>>();
            let render =
                map_render::assemble_packages(&packages, &packages, &map).expect("assembly");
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
fn write_samples(path: &std::path::Path, render: &MapRender, textures: &PackageTextures<'_>) {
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
            let chain = textures.color(&name, 512, false).ok()?;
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

/// The transforms that sample the first and the second set of a material.
fn transforms(material: &format::Material) -> [Vec<[f32; 6]>; 2] {
    let [u, v] = material.uv_scale;
    let own = [u, 0.0, 0.0, 0.0, v, 0.0];
    match &material.blend {
        None => [vec![own], Vec::new()],
        Some(Blend::Decal { .. }) => [vec![own], vec![[1.0, 0.0, 0.0, 0.0, 1.0, 0.0]]],
        Some(Blend::Mask {
            layer1_uv,
            layer2_uv,
            mask,
            ..
        }) => [
            [*layer1_uv, *layer2_uv]
                .into_iter()
                .chain(mask.iter().map(|mask| mask.params.uv))
                .collect(),
            Vec::new(),
        ],
        Some(Blend::Height {
            layers, overlay, ..
        }) => [1, 2].map(|set| {
            layers
                .iter()
                .map(|layer| (layer.params.uv_set, layer.params.uv))
                .chain(overlay.iter().map(|o| (o.params.uv_set, o.params.uv)))
                .filter(|&(used, _)| used == set)
                .map(|(_, uv)| uv)
                .collect()
        }),
    }
}

/// How far the quantised coordinates of each batch can be off, in texels.
fn report_coordinate_steps(scene: &Decoded) {
    let manifest = &scene.manifest;
    for (set, label) in [(0, "first"), (1, "second")] {
        let mut bounds = Vec::new();
        for batch in &manifest.batches {
            let material = &manifest.materials[batch.material];
            let Some(texture) = material.texture else {
                continue;
            };
            let top = &manifest.textures[texture].mips[0];
            #[allow(clippy::cast_precision_loss, reason = "a texture edge")]
            let [width, height] = [top.width as f32, top.height as f32];
            let (read, origin, step) = if set == 0 {
                (scene.uvs(batch), batch.uv_origin, batch.uv_step)
            } else {
                let Some(uvs2) = &batch.uvs2 else {
                    continue;
                };
                (scene.uvs2(batch), uvs2.origin, uvs2.step)
            };
            let matrices = &transforms(material)[set];
            let worst = (0..2)
                // A flat axis is stored exactly, whatever its step says.
                .filter(|&i| read.iter().any(|uv| uv[i].to_bits() != origin[i].to_bits()))
                .map(|i| {
                    let stretch = matrices
                        .iter()
                        .map(|m| (width * m[i]).hypot(height * m[3 + i]))
                        .fold(0.0, f32::max);
                    step[i] / 2.0 * stretch
                })
                .fold(0.0_f32, f32::max);
            bounds.push((worst, batch.index_count / 3, material.blend.is_some()));
        }
        for blended in [false, true] {
            let chosen = || bounds.iter().filter(|b| b.2 == blended);
            let total = chosen().map(|b| b.1).sum::<usize>();
            let over = |limit: f32| chosen().filter(|b| b.0 > limit).map(|b| b.1).sum::<usize>();
            println!(
                "{label} set, blend {blended}: textured triangles {total}; in a batch whose half step exceeds 0.25 texel {}, 1 texel {}, 4 texels {}; worst {:.2}",
                over(0.25),
                over(1.0),
                over(4.0),
                chosen().map(|b| b.0).fold(0.0, f32::max)
            );
        }
    }
}

/// What blends, water and animated surfaces add to the artifact.
fn report_layers(scene: &Decoded) {
    let manifest = &scene.manifest;
    let mut streams = [0_usize; 3];
    for batch in &manifest.batches {
        let present = [
            batch.paint.is_some(),
            batch.uvs2.is_some(),
            batch.colors.is_some(),
        ];
        for (total, present) in streams.iter_mut().zip(present) {
            *total += usize::from(present) * batch.vertex_count * 4;
        }
    }
    // Textures by the slot that first needs them, base colour first.
    let mut slots = BTreeMap::<usize, &str>::new();
    for material in &manifest.materials {
        if let Some(index) = material.texture {
            slots.insert(index, "base");
        }
    }
    for material in &manifest.materials {
        let mut further = |index: usize, slot| {
            slots.entry(index).or_insert(slot);
        };
        match &material.blend {
            Some(Blend::Height {
                layers, overlay, ..
            }) => {
                for layer in layers {
                    further(layer.texture, "layer colour");
                    further(layer.height, "height");
                }
                if let Some(overlay) = overlay {
                    further(overlay.texture, "overlay and decal");
                }
            }
            Some(Blend::Mask { layer2, mask, .. }) => {
                further(*layer2, "layer colour");
                if let Some(mask) = mask {
                    further(mask.texture, "blend mask");
                }
            }
            Some(Blend::Decal { texture, .. }) => further(*texture, "overlay and decal"),
            None => {}
        }
        if let Some(water) = &material.water {
            further(water.waves, "water");
            if let Some(debris) = water.debris {
                further(debris, "water");
            }
        }
    }
    let mut bytes = BTreeMap::<&str, usize>::new();
    for (index, slot) in slots {
        if slot != "base" {
            let length = manifest.textures[index].mips.iter().map(|m| m.length);
            *bytes.entry(slot).or_default() += length.sum::<usize>();
        }
    }
    println!(
        "layer streams MiB: paint {:.2}, uvs2 {:.2}, colors {:.2}; further textures KiB: {:?}",
        mib(streams[0]),
        mib(streams[1]),
        mib(streams[2]),
        bytes
            .into_iter()
            .map(|(slot, length)| (slot, length / 1024))
            .collect::<Vec<_>>()
    );
}

/// The blend, water and animated surfaces of an assembled world.
fn report_assembled_layers(render: &MapRender) {
    let mut kinds = BTreeMap::<String, (BTreeSet<&str>, usize)>::new();
    let mut named = BTreeMap::<(&str, String), usize>::new();
    for batch in &render.batches {
        let surface = &batch.surface;
        let shader = surface.shader.as_str();
        let kind = surface.blend.as_deref().map(|blend| match blend {
            Blend::Height {
                new_blending,
                layers,
                ..
            } => format!(
                "height {} layers{}",
                layers.len(),
                if *new_blending { " new" } else { "" }
            ),
            Blend::Mask { mask, .. } => format!(
                "mask {shader} {:?}",
                mask.as_ref().map(|m| m.params.channel)
            ),
            Blend::Decal { multiply, .. } => format!("decal {shader} multiply {multiply}"),
        });
        if let Some(kind) = kind {
            let entry = kinds.entry(kind).or_default();
            entry.0.insert(&batch.material);
            entry.1 += batch.triangles.len();
        }
        let detail = if let Some(water) = &surface.water {
            Some(format!(
                "water depth {:.1} (lift {}), {} octaves",
                water.params.depth, surface.lift, water.params.iterations
            ))
        } else if let Some(animation) = surface.animation {
            Some(format!("animated {animation:?}"))
        } else {
            (surface.scroll.map(f32::to_bits) != [0; 2])
                .then(|| format!("scroll {:?}", surface.scroll))
        };
        if let Some(detail) = detail {
            *named.entry((&batch.material, detail)).or_default() += batch.triangles.len();
        }
    }
    let mut total = 0;
    for (kind, (materials, triangles)) in &kinds {
        println!(
            "blend {kind}: {} materials, {triangles} triangles",
            materials.len()
        );
        total += triangles;
    }
    let drawn = triangle_count(render);
    #[allow(clippy::cast_precision_loss, reason = "a percentage")]
    let share = 100.0 * total as f64 / drawn.max(1) as f64;
    println!(
        "blend triangles {total} ({share:.1}% of drawn), {} without blend paint; vertex streams applied {}, mismatched {}, unmatched {}",
        render.report.unpainted_blend_triangles,
        render.report.applied_vertex_streams,
        render.report.mismatched_vertex_streams,
        render.report.unmatched_vertex_streams
    );
    for ((material, detail), triangles) in named {
        println!("{material}: {triangles} triangles, {detail}");
    }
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
    println!("unread layer textures: {:?}", report.unread_layer_textures);
    report_layers(&decoded);
    report_lighting(&report.world.lighting, &decoded.manifest);
    report_entities_and_skies(scene);
}

/// What the entities and the two skies put into the scene.
fn report_entities_and_skies(scene: &MapScene) {
    let report = &scene.report;
    let worlds = [
        ("map", Some(&report.world)),
        ("skybox", report.sky.as_ref()),
    ];
    for (label, world) in worlds {
        let Some(world) = world else {
            continue;
        };
        println!(
            "{label} entities: {} models placed ({} posed, {} unposed), {} hidden, not drawn by class {:?}",
            world.entity_models,
            world.posed_entities,
            world.unposed_entities,
            world.hidden_entities,
            world.undrawn_entity_classes
        );
        for (name, skip) in &world.skipped_models {
            println!(
                "{label} skipped model {:?}, {} placements: {name}",
                skip.reason, skip.placements
            );
        }
    }
    // Parsed in place: a copy of the artifact would show in a memory measurement.
    let (manifest, _) = format::parse(&scene.bytes).expect("valid artifact");
    match (&manifest.sky, &report.sky) {
        (Some(sky), Some(world)) => {
            let triangles = sky.batches.iter().map(|batch| batch.index_count / 3);
            report_coverage("skybox", world, triangles.clone().map(|n| n as u64).sum());
            println!(
                "skybox: reference {:?}, camera {:?} scale {}, {} batches, {} triangles, {} vertices, max position error {:.3} sky units, sun {:?}",
                sky.reference,
                sky.camera.origin,
                sky.camera.scale,
                sky.batches.len(),
                triangles.sum::<usize>(),
                sky.batches
                    .iter()
                    .map(|batch| batch.vertex_count)
                    .sum::<usize>(),
                report.max_sky_position_error,
                sky.sun_color
            );
            println!("skybox lighting fallbacks: {:?}", world.lighting.fallbacks);
        }
        _ => println!("no skybox: {:?}", report.world.sky_fallback),
    }
    match &manifest.backdrop {
        Some(backdrop) => println!(
            "backdrop: {} texels a face, {} levels, {:.2} MiB, intensity {:?}, yaw {}",
            backdrop.size,
            backdrop.mips.len(),
            mib(backdrop.mips.iter().map(|mip| mip.length).sum()),
            backdrop.intensity,
            backdrop.yaw
        ),
        None => println!("no backdrop: {:?}", report.world.backdrop_fallback),
    }
}

/// Exactly what the application runs, one line of results per map. An artifact
/// over the limit is built again without one, to say how large it would be.
#[test]
#[ignore = "requires VIBE_CS2_INSTALL and VIBE_SCENE_OUT"]
fn builds_the_scenes_of_installed_maps() {
    let store = install();
    let out = PathBuf::from(std::env::var_os("VIBE_SCENE_OUT").expect("VIBE_SCENE_OUT"));
    std::fs::create_dir_all(&out).expect("output directory");
    let mut failures = Vec::new();
    for map in maps() {
        let started = Instant::now();
        let built = store
            .map_scene_sources(&map)
            .and_then(|sources| build_map_scene(&sources).map(|scene| (sources, scene)));
        let elapsed = started.elapsed();
        match built {
            Ok((sources, scene)) => {
                std::fs::write(out.join(format!("{map}.vmsc")), &scene.bytes).expect("artifact");
                println!(
                    "RESULT {map}: {} bytes ({:.1} MiB), built in {elapsed:.1?}, {} triangles, {} batches, sky package {:?}, skybox {}, backdrop {}",
                    scene.bytes.len(),
                    mib(scene.bytes.len()),
                    scene.report.triangles,
                    scene.report.batches,
                    sources.sky,
                    scene.report.sky.is_some(),
                    scene.report.backdrop
                );
                let (manifest, _) = format::parse(&scene.bytes).expect("v13 manifest");
                let props = &manifest.dynamic_props;
                let breakables = props
                    .iter()
                    .filter(|prop| prop.identity.kind == DynamicPropKind::Breakable)
                    .count();
                let empty = props
                    .iter()
                    .filter(|prop| prop.geometry.batches.is_empty())
                    .count();
                let dynamic = &scene.report.dynamic_prop_models;
                let missing = dynamic
                    .skipped_materials
                    .values()
                    .filter(|skip| skip.reason.is_missing())
                    .map(|skip| skip.triangles)
                    .sum::<u64>();
                println!(
                    "DYNAMIC {map}: {} breakables, {} rotating doors, {empty} without geometry, {missing} missing-material triangles, {} draws without UVs",
                    breakables,
                    props.len() - breakables,
                    dynamic.draws_without_uv,
                );
                if empty != 0 || missing != 0 || dynamic.draws_without_uv != 0 {
                    println!(
                        "dynamic model skips {:?}; material skips {:?}",
                        dynamic.skipped_models, dynamic.skipped_materials
                    );
                    for prop in props.iter().filter(|prop| prop.geometry.batches.is_empty()) {
                        println!("empty prop {:?}", prop.identity);
                    }
                    failures.push(map.clone());
                }
                report_world_response(&manifest);
                let top = |index: usize| {
                    let mip = &manifest.textures[index].mips[0];
                    mip.width.max(mip.height)
                };
                let colors = manifest
                    .materials
                    .iter()
                    .filter_map(|m| m.texture)
                    .collect::<BTreeSet<_>>();
                let normal = manifest
                    .materials
                    .iter()
                    .flat_map(|m| {
                        m.surface_layers
                            .iter()
                            .filter_map(|layer| layer.normal_roughness)
                    })
                    .collect::<BTreeSet<_>>();
                let ao = manifest
                    .materials
                    .iter()
                    .flat_map(|m| m.surface_layers.iter().filter_map(|layer| layer.occlusion))
                    .collect::<BTreeSet<_>>();
                let at = |indices: &BTreeSet<usize>, edge| {
                    indices.iter().filter(|&&i| top(i) == edge).count()
                };
                let detail = manifest
                    .materials
                    .iter()
                    .flat_map(|m| &m.response.detail)
                    .collect::<Vec<_>>();
                let overlay = manifest
                    .batches
                    .iter()
                    .filter(|b| b.overlay)
                    .map(|b| b.index_count / 3)
                    .sum::<usize>();
                println!(
                    "V13 {map}: bytes={} 1024={} color1024={} normals1024={} normals512={} ao1024={} ao512={} detail_colors={} detail_normals={} detail_materials={} overlay_triangles={} projected={} brdf={}",
                    scene.bytes.len(),
                    (0..manifest.textures.len())
                        .filter(|&i| top(i) == 1024)
                        .count(),
                    at(&colors, 1024),
                    at(&normal, 1024),
                    at(&normal, 512),
                    at(&ao, 1024),
                    at(&ao, 512),
                    detail
                        .iter()
                        .filter_map(|d| d.color)
                        .collect::<BTreeSet<_>>()
                        .len(),
                    detail
                        .iter()
                        .filter_map(|d| d.normal)
                        .collect::<BTreeSet<_>>()
                        .len(),
                    manifest
                        .materials
                        .iter()
                        .filter(|m| !m.response.detail.is_empty())
                        .count(),
                    overlay,
                    scene.report.world.projected_overlay_triangles,
                    manifest.environment_brdf.is_some()
                );
                let world = &scene.report.world;
                println!(
                    "lighting fallbacks: {:?}; unread layer textures {:?}; unread tint masks {:?}",
                    world.lighting.fallbacks,
                    scene.report.unread_layer_textures,
                    scene.report.unread_tint_masks
                );
                report_coverage("map and skybox", world, scene.report.triangles);
                report_entities_and_skies(&scene);
            }
            Err(SourceAssetError::LimitExceeded {
                kind: "map scene bytes",
                ..
            }) => {
                let sources = store.map_scene_sources(&map).expect("sources");
                let scene = build(&sources, usize::MAX).expect("an unbounded build");
                println!(
                    "RESULT {map}: OVER THE LIMIT at {:.1} MiB",
                    mib(scene.bytes.len())
                );
                failures.push(map);
            }
            Err(error) => {
                println!("RESULT {map}: failed after {elapsed:.1?}: {error}");
                failures.push(map);
            }
        }
    }
    assert!(failures.is_empty(), "failed: {failures:?}");
}

fn report_world_response(manifest: &format::Manifest) {
    let directional = manifest
        .lighting
        .lightmap
        .as_ref()
        .and_then(|lightmap| lightmap.directional)
        .map(|index| manifest.textures[index].mips[0].length);
    let reflection = manifest.lighting.local_ibl.as_ref().map(|ibl| {
        let columns = reflection_columns(ibl.slices);
        let bytes = (0..ibl.mips.len())
            .map(|level| (columns * (REFLECTION_EDGE >> level)).pow(2) * 4)
            .sum::<usize>();
        (ibl.slices, ibl.probes.len(), bytes)
    });
    let mut counts = [0; 3];
    for material in &manifest.materials {
        counts[0] += usize::from(material.water.is_some());
        counts[1] += usize::from(material.response.glass.is_some());
        counts[2] += usize::from(material.response.parallax.is_some());
    }
    println!(
        "VMSC v13: directional bytes {directional:?}; IBL (slices, probes, bytes) {reflection:?}; fog {:?}; water/glass/parallax {counts:?}",
        manifest.lighting.fog
    );
}

/// What the lighting adds to the artifact, and what stood in for missing data.
fn report_lighting(report: &crate::LightingReport, manifest: &format::Manifest) {
    let lightmaps = manifest.lighting.lightmap.as_ref().map_or_else(
        || "no lightmap".to_owned(),
        |lightmap| {
            let describe = |index: usize| {
                let texture = &manifest.textures[index];
                let top = &texture.mips[0];
                format!(
                    "{:?} {}x{} {:.1} MiB",
                    texture.encoding,
                    top.width,
                    top.height,
                    mib(top.length)
                )
            };
            format!(
                "irradiance {}, shadow {}",
                describe(lightmap.irradiance),
                describe(lightmap.shadow)
            )
        },
    );
    let vertices = |light: bool| {
        manifest
            .batches
            .iter()
            .filter(|batch| {
                let stream = if light {
                    batch.light
                } else {
                    batch.lightmap_uvs
                };
                stream.is_some()
            })
            .map(|batch| batch.vertex_count)
            .sum::<usize>()
    };
    println!(
        "lighting: {lightmaps}; light streams {:.1} MiB (lightmap coordinates of {} vertices, vertex light of {})",
        mib((vertices(true) + vertices(false)) * 4),
        vertices(false),
        vertices(true)
    );
    println!(
        "lit before splitting: {} lightmapped, {} probe lit, {} unlit; {} volumes ({} unread), {} vertices outside all, {} draws without lightmap coordinates",
        report.lightmapped_vertices,
        report.probe_lit_vertices,
        report.unlit_vertices,
        report.probe_volumes,
        report.unread_probe_volumes,
        report.outside_probe_vertices,
        report.draws_without_lightmap_uv
    );
    println!(
        "sun {:?}, tone scale {}, white {}; fallbacks: {:?}",
        manifest.lighting.sun_color,
        manifest.lighting.tonemap.scale,
        manifest.lighting.tonemap.white,
        report.fallbacks
    );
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
        let sources = store.map_scene_sources(&map).expect("sources");
        println!(
            "packages: {:?}, sky {:?}",
            sources
                .packages
                .iter()
                .map(|path| path.strip_prefix(store.installation_root()).unwrap_or(path))
                .collect::<Vec<_>>(),
            sources.sky
        );
        let started = Instant::now();
        let opened = Opened::new(&sources).expect("packages");
        let (packages, sky_packages) = opened.search_orders();
        let render =
            map_render::assemble_packages(&packages, &sky_packages, &map).expect("assembly");
        let dynamic = DynamicProps::extract(&render, &packages, &map).expect("dynamic props");
        let assembled = started.elapsed();
        report_coverage("assembled", &render.report, triangle_count(&render));
        let clipped = render
            .batches
            .iter()
            .filter(|batch| batch.surface.tint.iter().any(|&channel| channel > 1.0))
            .map(|batch| batch.triangles.len())
            .sum::<usize>();
        println!("triangles whose material tint exceeds 1 and is clipped: {clipped}");
        report_assembled_layers(&render);
        let texture_order = opened.texture_order();
        let textures = PackageTextures(&texture_order);
        if std::env::var_os("VIBE_SCENE_SAMPLES").is_some() {
            write_samples(&out.join(format!("{map}.samples.json")), &render, &textures);
        }
        // Sampling reads textures of its own and is not part of the time.
        let finishing = Instant::now();
        match finish(render, dynamic, &textures, &map, MAP_SCENE_MAX_BYTES) {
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
