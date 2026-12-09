use std::collections::BTreeMap;

use super::{
    geometry::{Triangle, dot, normal, sub},
    *,
};

const MAP: &str = "de_inferno";
const SITE: [Point; 2] = [[1700.0, -80.0, 80.0], [2450.0, 620.0, 220.0]];
const TARGETS: [[Point; 2]; 5] = [
    [[2355.9, -40.1, 80.0], [2364.1, 4.1, 220.0]],
    [[1883.7, -66.4, 180.6], [1884.1, -66.0, 181.1]],
    [[1822.2, 214.8, 161.2], [1822.7, 215.2, 161.8]],
    [[2331.9, 267.9, 80.0], [2332.1, 268.1, 220.0]],
    [[2395.9, 263.9, 80.0], [2396.1, 264.1, 220.0]],
];
const SEAMS: [Point; 2] = [
    [1883.875, -66.203_125, 180.859_38],
    [1_822.453_1, 215.0, 161.468_75],
];

fn overlaps([a, b]: [Point; 2], [c, d]: [Point; 2]) -> bool {
    (0..3).all(|i| a[i] <= d[i] && c[i] <= b[i])
}

fn hits(triangles: impl Iterator<Item = Triangle>) -> [usize; TARGETS.len()] {
    let mut hits = [0; TARGETS.len()];
    for triangle in triangles {
        let bb = bounds(triangle.into_iter());
        for (hits, target) in hits.iter_mut().zip(TARGETS) {
            *hits += usize::from(overlaps(bb, target));
        }
    }
    hits
}

fn report_open_edges(render: &MapRender) {
    for seam in SEAMS {
        let mut edges = BTreeMap::<_, ([Point; 2], Vec<_>)>::new();
        for (batch, mesh) in render.batches.iter().enumerate() {
            for indices in &mesh.triangles {
                let triangle = indices.map(|i| mesh.positions[i as usize]);
                if normal(triangle).0[2] < 0.5 {
                    continue;
                }
                for [a, b] in [[0, 1], [1, 2], [2, 0]].map(|edge| edge.map(|i| triangle[i])) {
                    let along = sub(b, a);
                    let len_sq = dot(along, along);
                    let t = (dot(sub(seam, a), along) / len_sq).clamp(0.0, 1.0);
                    let closest = std::array::from_fn(|i| a[i] + along[i] * t);
                    let delta = sub(seam, closest);
                    let distance = dot(delta, delta).sqrt();
                    if distance <= 0.5 {
                        let mut key = [a, b].map(|p| p.map(f32::to_bits));
                        key.sort_unstable();
                        edges
                            .entry(key)
                            .or_insert_with(|| ([a, b], Vec::new()))
                            .1
                            .push((batch, distance, len_sq.sqrt()));
                    }
                }
            }
        }
        for (edge, owners) in edges.values().filter(|(_, owners)| owners.len() == 1) {
            let (batch, distance, length) = owners[0];
            println!(
                "seam {seam:?}: distance={distance:.4} length={length:.3} edge={edge:?} batch={batch} mat={}",
                render.batches[batch].material
            );
        }
    }
}

#[test]
#[ignore = "requires VIBE_CS2_INSTALL pointing at a real CS2 installation"]
fn inferno_a_site_floor_geometry() {
    let opened = open(MAP);
    let packages = opened.iter().collect::<Vec<_>>();
    let render = assemble_packages(&packages, &packages, MAP).unwrap();
    let mut source = Packages(&packages);
    let world = source
        .data(&format!("maps/{MAP}/world.vwrld"))
        .unwrap()
        .unwrap();
    let mut old_skipped = 0;
    let mut intersects_site = 0;
    let mut per_draw_would_keep = 0;
    let mut per_draw_skips = 0;
    for node in items(&world, "m_worldNodes").unwrap() {
        let prefix = text(node, "m_worldNodePrefix").unwrap().replace('\\', "/");
        let node = source.data(&format!("{prefix}.vwnod")).unwrap().unwrap();
        for aggregate in items(&node, "m_aggregateSceneObjects").unwrap() {
            let name = text(aggregate, "m_renderableModel").unwrap();
            let fragments = items(aggregate, "m_aggregateMeshes").unwrap();
            let mut transforms = items(aggregate, "m_fragmentTransforms").unwrap().iter();
            let Some(model) = source.model(name).unwrap() else {
                continue;
            };
            let Some(mesh) = model.meshes.iter().find(|mesh| mesh.shown) else {
                continue;
            };
            let records = fragments
                .iter()
                .map(|fragment| {
                    let draw = fragment.field("m_nDrawCallIndex").unwrap().index().unwrap();
                    let setup = fragment
                        .get("m_nLODSetupIndex")
                        .map_or(-1, |v| v.integer().unwrap());
                    let mask = fragment
                        .get("m_nLODGroupMask")
                        .map_or(0, |v| v.unsigned().unwrap());
                    let transform = if fragment
                        .field("m_bHasTransform")
                        .unwrap()
                        .boolean()
                        .unwrap()
                    {
                        Transform::read(transforms.next().unwrap()).unwrap()
                    } else {
                        Transform::IDENTITY
                    };
                    (draw, setup, mask, transform, fragment.get("m_objectFlags"))
                })
                .collect::<Vec<_>>();
            let mut setup_masks = BTreeMap::<_, u64>::new();
            let mut draw_masks = BTreeMap::<_, u64>::new();
            for &(draw, setup, mask, ..) in &records {
                *setup_masks.entry(setup).or_default() |= mask;
                *draw_masks.entry((setup, draw)).or_default() |= mask;
            }
            for (fragment, (draw_index, setup, mask, transform, flags)) in
                records.into_iter().enumerate()
            {
                let draw = &mesh.draws[draw_index];
                let world_positions = draw
                    .positions
                    .iter()
                    .map(|&p| transform.apply(p))
                    .collect::<Vec<_>>();
                let bb = bounds(world_positions.iter().copied());
                let det = transform.determinant();
                let skipped =
                    det != 0.0 && mask != 0 && !model::in_lowest_level(mask, setup_masks[&setup]);
                let draw_low = draw_masks[&(setup, draw_index)];
                let kept_by_draw = model::in_lowest_level(mask, draw_low);
                per_draw_skips += usize::from(det != 0.0 && mask != 0 && !kept_by_draw);
                if skipped {
                    old_skipped += 1;
                    let in_site = overlaps(bb, SITE);
                    intersects_site += usize::from(in_site);
                    per_draw_would_keep += usize::from(kept_by_draw);
                    println!(
                        "skip {name} fragment={fragment} draw={draw_index} setup={setup} mask={mask:#x} setup_mask={:#x} draw_mask={draw_low:#x} site={in_site} per_draw_keeps={kept_by_draw} world={bb:?} mat={}",
                        setup_masks[&setup], draw.material
                    );
                }
                if TARGETS.iter().any(|&target| overlaps(bb, target)) {
                    let hit = hits(
                        draw.triangles
                            .iter()
                            .map(|t| t.map(|i| world_positions[i as usize])),
                    );
                    if hit.iter().any(|&n| n != 0) {
                        println!(
                            "target {name} fragment={fragment} draw={draw_index} setup={setup} mask={mask:#x} skipped={skipped} det={det} flags={flags:?} world={bb:?} hits={hit:?} mat={}",
                            draw.material
                        );
                    }
                }
            }
        }
    }
    println!(
        "setup-wide skips={old_skipped}, site intersections={intersects_site}, per-draw keeps={per_draw_would_keep}, assembled skips={}",
        render.report.lod_fragments
    );
    // Coarse levels coinciding with a finer draw of their setup are also skipped now.
    assert!(render.report.lod_fragments >= per_draw_skips);
    for (i, batch) in render.batches.iter().enumerate() {
        let hit = hits(
            batch
                .triangles
                .iter()
                .map(|t| t.map(|j| batch.positions[j as usize])),
        );
        if hit.iter().any(|&n| n != 0) {
            println!(
                "batch {i} overlay={} surface_overlay={} hits={hit:?} mat={}",
                batch.overlay, batch.surface.overlay, batch.material
            );
        }
    }
    report_open_edges(&render);
    let floor = render
        .batches
        .iter()
        .filter(|batch| {
            !batch.overlay
                && !batch.surface.overlay
                && matches!(batch.surface.alpha, crate::AlphaMode::Opaque)
        })
        .flat_map(|batch| {
            batch
                .triangles
                .iter()
                .map(|triangle| triangle.map(|i| batch.positions[i as usize]))
        })
        .filter(|&t| normal(t).0[2] >= 0.5 && overlaps(bounds(t.into_iter()), SITE))
        .collect::<Vec<_>>();
    let grid = Grid::new(&floor);
    let physics = packages[0]
        .read(&format!("maps/{MAP}/world_physics.vmdl_c"))
        .unwrap();
    let collision = physics_triangles(&extract_world_geometry(&physics).unwrap());
    let collision_grid = Grid::new(&collision);
    for (x, y) in [
        (2356, -40),
        (2360, -20),
        (2364, 4),
        (2332, 268),
        (2396, 264),
    ] {
        let sample = [x as f32, y as f32, 160.0];
        let rendered = grid.nearest_floor(sample);
        let solid = collision_grid.nearest_floor(sample);
        println!("sample {sample:?} floor render={rendered:?} collision={solid:?}");
        assert!(
            rendered
                .zip(solid)
                .is_some_and(|((render_gap, _), (collision_gap, _))| (-80.0..=60.0)
                    .contains(&render_gap)
                    && (render_gap - collision_gap).abs() < 2.0),
            "the A-site floor must cover {sample:?} near its collision surface"
        );
    }
    let has_floor = |x, y| {
        grid.nearest_floor([x, y, 160.0])
            .is_some_and(|(gap, _)| (-80.0..=60.0).contains(&gap))
    };
    for x in (2356..=2364).step_by(4) {
        for y in (-40..=4).step_by(4) {
            assert!(
                has_floor(x as f32, y as f32),
                "uncovered A-site floor at ({x}, {y})"
            );
        }
    }
    for x in (1700..=2450).step_by(4) {
        for y in (-80..=620).step_by(4) {
            let (x, y) = (x as f32, y as f32);
            if !has_floor(x, y) {
                let neighbors = [[4.0, 0.0], [-4.0, 0.0], [0.0, 4.0], [0.0, -4.0]]
                    .into_iter()
                    .filter(|[dx, dy]| has_floor(x + dx, y + dy))
                    .count();
                if neighbors >= 3 {
                    println!("uncovered floor sample [{x}, {y}, 160] neighbors={neighbors}");
                }
            }
        }
    }
}
