//! Assembly of installed maps, checked against the collision geometry that is
//! extracted independently from `world_physics`.
//!
//! `VIBE_CS2_INSTALL=<install root> cargo test --release
//! -p vibe-cs-source-assets map_render::real_map -- --ignored --nocapture`
//! `VIBE_RENDER_PNG=<path>` also writes a top-down picture of Mirage there, and
//! the sweep writes `<map>-topdown.png` beside it.
#![allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::many_single_char_names,
    reason = "statistics and rasterising of bounded game coordinates"
)]
use std::{
    collections::BTreeSet,
    path::PathBuf,
    time::{Duration, Instant},
};

use super::*;
use crate::{Cs2AssetStore, extract_world_geometry};

mod detail_reports;
mod geometry;
mod inferno_a_site;
mod png_report;
mod summary;
mod surface_reports;

use detail_reports::{check_textures, report_clutter, report_coordinates};
use geometry::{Grid, Point, bounds, physics_triangles, render_triangles};
use png_report::{report_backfaces, write_map_png};
use summary::{Measured, mib, output_bytes, summarize};
use surface_reports::{report_floors, report_placements, report_walkable, walkable_points};

fn install() -> PathBuf {
    PathBuf::from(std::env::var_os("VIBE_CS2_INSTALL").expect("VIBE_CS2_INSTALL"))
}

/// The packages of a map in search order; the first is the map's own.
fn open(map: &str) -> Vec<VpkArchive> {
    Cs2AssetStore::open(install())
        .expect("installation")
        .map_scene_sources(map)
        .expect("map sources")
        .packages
        .iter()
        .map(|path| VpkArchive::open(path).expect("package"))
        .collect()
}

#[test]
#[ignore = "requires VIBE_CS2_INSTALL pointing at a real CS2 installation"]
fn assembles_real_mirage_render_geometry() {
    const MAP: &str = "de_mirage";
    let opened = open(MAP);
    let started = Instant::now();
    let packages = opened.iter().collect::<Vec<_>>();
    let map = packages[0];
    let mut source = Measured {
        packages: Packages(&packages),
        models: 0,
        model_bytes: 0,
        largest_model_bytes: 0,
        largest_resource_bytes: 0,
        reading: Duration::ZERO,
        decoding: Duration::ZERO,
    };
    // Without the skybox's own package its sky is noted as missing.
    let mut sky = Measured {
        packages: Packages(&packages),
        models: 0,
        model_bytes: 0,
        largest_model_bytes: 0,
        largest_resource_bytes: 0,
        reading: Duration::ZERO,
        decoding: Duration::ZERO,
    };
    let render = assemble(&mut source, &mut sky, MAP).expect("render geometry");
    let elapsed = started.elapsed();
    println!("\n== {MAP}: assembled in {elapsed:.2?}");
    summarize(&render);
    println!(
        "decoded {} models into {:.1} MiB of draws in total, largest {:.2} MiB; largest compiled model {:.2} MiB",
        source.models,
        mib(source.model_bytes),
        mib(source.largest_model_bytes),
        mib(source.largest_resource_bytes)
    );
    println!(
        "time reading packages {:.2?}, decoding {:.2?}",
        source.reading, source.decoding
    );
    // The uninstrumented path gives the same result.
    let public = assemble_packages(&packages, &packages, MAP).expect("render geometry");
    assert_eq!(public.report, render.report);
    assert_eq!(output_bytes(&public), output_bytes(&render));

    for batch in &render.batches {
        assert_eq!(batch.positions.len(), batch.uvs.len());
        assert_eq!(batch.positions.len(), batch.tints.len());
        assert!(
            batch
                .triangles
                .iter()
                .flatten()
                .all(|&index| (index as usize) < batch.positions.len())
        );
    }

    let geometry = extract_world_geometry(
        &map.read(&format!("maps/{MAP}/world_physics.vmdl_c"))
            .expect("world physics"),
    )
    .expect("collision geometry");
    let physics = physics_triangles(&geometry);
    let triangles = render_triangles(&render);
    let render_bounds = bounds(triangles.iter().flatten().copied());
    let physics_bounds = bounds(physics.iter().flatten().copied());
    println!("render bounds  {render_bounds:?}");
    println!("physics bounds {physics_bounds:?}");
    // Collision stops at the playable area while scenery extends past it.
    for axis in 0..2 {
        assert!(render_bounds[0][axis] <= physics_bounds[0][axis] + 512.0);
        assert!(render_bounds[1][axis] >= physics_bounds[1][axis] - 512.0);
    }

    let render_grid = Grid::new(&triangles);
    let physics_grid = Grid::new(&physics);
    report_walkable(&walkable_points(map, MAP), &physics_grid, &render_grid);
    report_floors(&physics, &render_grid, "collision floors (+Z wound)", 1.0);
    report_floors(
        &physics,
        &render_grid,
        "collision ceilings (-Z wound)",
        -1.0,
    );
    report_placements(MAP, &mut Packages(&packages), &physics_grid);

    report_coordinates(&render);
    check_textures(&render, &packages);
    if let Some(path) = std::env::var_os("VIBE_RENDER_PNG") {
        let red = write_map_png(&PathBuf::from(path), &triangles, &physics);
        report_backfaces(&render, &red);
    }
}

#[test]
#[ignore = "requires VIBE_CS2_INSTALL pointing at a real CS2 installation"]
fn assembles_every_installed_map() {
    let root = install();
    let mut names = std::fs::read_dir(root.join("game/csgo/maps"))
        .expect("maps directory")
        .filter_map(|entry| {
            let name = entry.ok()?.file_name().into_string().ok()?;
            let name = name.strip_suffix(".vpk")?;
            (name.starts_with("de_") && !name.ends_with("_vanity")).then(|| name.to_owned())
        })
        .collect::<Vec<_>>();
    names.sort();
    // `VIBE_CS2_MAPS=de_dust2,de_nuke` narrows the sweep.
    if let Ok(wanted) = std::env::var("VIBE_CS2_MAPS") {
        names.retain(|name| wanted.split(',').any(|wanted| wanted == name));
    }
    let mut failures = Vec::new();
    for name in names {
        let opened = open(&name);
        let started = Instant::now();
        let packages = opened.iter().collect::<Vec<_>>();
        let map = packages[0];
        match assemble_packages(&packages, &packages, &name) {
            Ok(render) => {
                println!("\n== {name}: assembled in {:.2?}", started.elapsed());
                summarize(&render);
                let collision = map
                    .read(&format!("maps/{name}/world_physics.vmdl_c"))
                    .and_then(|bytes| extract_world_geometry(&bytes));
                match collision {
                    Ok(geometry) => {
                        let physics = physics_triangles(&geometry);
                        let physics_grid = Grid::new(&physics);
                        let triangles = render_triangles(&render);
                        if map.entry(&format!("maps/{name}.nav")).unwrap().is_some() {
                            report_walkable(
                                &walkable_points(map, &name),
                                &physics_grid,
                                &Grid::new(&triangles),
                            );
                        }
                        report_placements(&name, &mut Packages(&packages), &physics_grid);
                        if let Some(path) = std::env::var_os("VIBE_RENDER_PNG") {
                            let _ = write_map_png(
                                &PathBuf::from(path).with_file_name(format!("{name}-topdown.png")),
                                &triangles,
                                &physics,
                            );
                        }
                    }
                    Err(error) => println!("no collision oracle: {error}"),
                }
                if render.report.clutter_instances > 0 {
                    let geometry = extract_world_geometry(
                        &map.read(&format!("maps/{name}/world_physics.vmdl_c"))
                            .expect("world physics"),
                    )
                    .expect("collision geometry");
                    let physics = physics_triangles(&geometry);
                    report_clutter(&name, &mut Packages(&packages), &Grid::new(&physics));
                }
                check_textures(&render, &packages);
            }
            Err(error) => {
                println!("\n== {name}: {error}");
                failures.push(name);
            }
        }
    }
    assert!(failures.is_empty(), "failed: {failures:?}");
}

/// The collision of a posed model was baked in the posed frame, so its bounds
/// say which way the spawn animation has to move the mesh.
#[test]
#[ignore = "requires VIBE_CS2_INSTALL pointing at a real CS2 installation"]
fn poses_entity_models_like_their_collision() {
    let maps = std::env::var("VIBE_CS2_MAPS")
        .unwrap_or_else(|_| "de_mirage,de_nuke,de_overpass,de_inferno".to_owned());
    for name in maps.split(',') {
        let opened = open(name);
        let packages = opened.iter().collect::<Vec<_>>();
        let mut source = Packages(&packages);
        let world = source
            .data(&format!("maps/{name}/world.vwrld"))
            .expect("world")
            .expect("installed");
        let mut seen = BTreeSet::new();
        let read = entities::read(&mut source, &world, &mut MapRenderReport::default());
        for entity in read.expect("entities") {
            let path = entity.path("model");
            if path.is_empty() || !seen.insert(path.clone()) {
                continue;
            }
            let Ok(Some(model)) = source.model(&path) else {
                continue;
            };
            let Some(rig) = &model.rig else {
                continue;
            };
            let pose = props::spawn_pose(&entity, rig);
            let compiled = source.compiled(&path).expect("model").expect("installed");
            let collision = extract_world_geometry(&compiled)
                .ok()
                .map(|geometry| bounds(geometry.vertices.iter().copied()));
            // How far the bounds of the mesh lie from those of the collision.
            let mismatch = |moved: Option<&Transform>| {
                let points = model.meshes.iter().flat_map(|mesh| {
                    let moved = moved.filter(|_| mesh.skinned);
                    mesh.draws.iter().flat_map(move |draw| {
                        draw.positions
                            .iter()
                            .map(move |&point| moved.map_or(point, |pose| pose.apply(point)))
                    })
                });
                let drawn = bounds(points);
                collision.map(|collision| {
                    drawn
                        .iter()
                        .flatten()
                        .zip(collision.iter().flatten())
                        .map(|(a, b)| (a - b).abs())
                        .fold(0.0, f32::max)
                })
            };
            let (state, posed) = match &pose {
                pose::Pose::Moved(transform) => {
                    let still = [
                        [0.0; 3],
                        [32.0, 0.0, 0.0],
                        [0.0, 32.0, 0.0],
                        [0.0, 0.0, 32.0],
                    ]
                    .into_iter()
                    .all(|point: Point| {
                        let moved = transform.apply(point);
                        (0..3).all(|axis| (moved[axis] - point[axis]).abs() < 0.25)
                    });
                    (if still { "unmoved" } else { "moved" }, Some(transform))
                }
                pose::Pose::Missing => ("missing", None),
                pose::Pose::Unreadable => ("unreadable", None),
            };
            println!(
                "{name} {state:10} PHYS mismatch bind {:?} posed {:?}  {} {path}",
                mismatch(None),
                posed.and_then(|posed| mismatch(Some(posed))),
                entity.class()
            );
        }
    }
}
