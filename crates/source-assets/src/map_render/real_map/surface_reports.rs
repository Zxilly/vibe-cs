//! Collision-vs-render floor, nav-walkable, and transform placement audits.
use std::collections::{BTreeMap, HashMap};

use super::geometry::{Grid, Point, Random, Triangle, dot, normal, percentile, sub};
use super::super::{AssetSource, Packages, Transform, items, text};
use crate::VpkArchive;

/// Sample upward-facing collision surfaces by area and measure how far the
/// nearest render floor is.
pub(super) fn report_floors(physics: &[Triangle], render: &Grid<'_>, label: &str, upward: f32) {
    const SAMPLES: usize = 20_000;
    let floors = physics
        .iter()
        .filter_map(|&triangle| {
            let (normal, area) = normal(triangle);
            (normal[2] * upward > 0.7).then_some((triangle, area))
        })
        .collect::<Vec<_>>();
    let mut cumulative = Vec::with_capacity(floors.len());
    let mut total = 0.0_f64;
    for (_, area) in &floors {
        total += f64::from(*area);
        cumulative.push(total);
    }
    let mut random = Random(0x9e37_79b9_7f4a_7c15);
    let mut gaps = Vec::new();
    let mut signed = Vec::new();
    let mut facing_up = 0;
    let mut missing = 0;
    for _ in 0..SAMPLES {
        let pick = f64::from(random.unit()) * total;
        let index = cumulative.partition_point(|&sum| sum < pick);
        let [a, b, c] = floors[index.min(floors.len() - 1)].0;
        let (mut u, mut v) = (random.unit(), random.unit());
        if u + v > 1.0 {
            (u, v) = (1.0 - u, 1.0 - v);
        }
        let point: Point =
            std::array::from_fn(|axis| a[axis] + (b[axis] - a[axis]) * u + (c[axis] - a[axis]) * v);
        match render.nearest_floor(point) {
            Some((gap, up)) if gap.abs() <= 64.0 => {
                gaps.push(gap.abs());
                signed.push(gap);
                facing_up += usize::from(up > 0.0);
            }
            _ => missing += 1,
        }
    }
    gaps.sort_by(f32::total_cmp);
    signed.sort_by(f32::total_cmp);
    let within = |limit: f32| {
        100.0 * gaps.iter().filter(|&&gap| gap <= limit).count() as f32 / SAMPLES as f32
    };
    println!(
        "{label}: {} triangles, {SAMPLES} samples; no render floor within 64u: {:.2}%",
        floors.len(),
        100.0 * missing as f32 / SAMPLES as f32
    );
    println!(
        "  within 1u {:.1}%, 2u {:.1}%, 4u {:.1}%, 8u {:.1}%, 16u {:.1}% (of all samples)",
        within(1.0),
        within(2.0),
        within(4.0),
        within(8.0),
        within(16.0)
    );
    println!(
        "  |gap| p50 {:.3} p90 {:.3} p95 {:.3} p99 {:.3}; signed p05 {:.3} p50 {:.3} p95 {:.3}",
        percentile(&gaps, 0.5),
        percentile(&gaps, 0.9),
        percentile(&gaps, 0.95),
        percentile(&gaps, 0.99),
        percentile(&signed, 0.05),
        percentile(&signed, 0.5),
        percentile(&signed, 0.95),
    );
    println!(
        "  nearest render floor wound counter-clockwise seen from above: {:.2}%",
        100.0 * facing_up as f32 / gaps.len().max(1) as f32
    );
}

/// Centres and half way corner points of the nav mesh polygons: places players
/// actually stand. Only the corner table and polygon list are read, found by
/// their shape, which spares decoding the header that precedes them.
pub(super) fn walkable_points(map: &VpkArchive, name: &str) -> Vec<Point> {
    let data = map.read(&format!("maps/{name}.nav")).expect("nav mesh");
    let word = |at: usize| {
        data.get(at..at + 4)
            .map(|bytes| u32::from_le_bytes(bytes.try_into().unwrap()))
    };
    let polygons = |start: usize| -> Option<Vec<Vec<Point>>> {
        let count = word(start)? as usize;
        if !(500..200_000).contains(&count) {
            return None;
        }
        let mut corners = Vec::with_capacity(count);
        for corner in 0..count {
            let mut point = [0.0; 3];
            for (axis, value) in point.iter_mut().enumerate() {
                *value = f32::from_bits(word(start + 4 + corner * 12 + axis * 4)?);
                if !value.is_finite() || value.abs() >= 20_000.0 {
                    return None;
                }
            }
            corners.push(point);
        }
        let mut at = start + 4 + count * 12;
        let total = word(at)? as usize;
        if !(100..100_000).contains(&total) {
            return None;
        }
        at += 4;
        (0..total)
            .map(|_| {
                let size = usize::from(*data.get(at)?);
                if !(3..=32).contains(&size) {
                    return None;
                }
                let polygon = (0..size)
                    .map(|i| corners.get(word(at + 1 + i * 4)? as usize).copied())
                    .collect::<Option<Vec<_>>>()?;
                // Each polygon ends with the id of its movable mesh.
                at += 1 + size * 4 + 4;
                Some(polygon)
            })
            .collect()
    };
    (16..4096)
        .find_map(polygons)
        .expect("nav polygons")
        .iter()
        .flat_map(|corners| {
            let centre: Point = std::array::from_fn(|axis| {
                corners.iter().map(|c| c[axis]).sum::<f32>() / corners.len() as f32
            });
            std::iter::once(centre).chain(
                corners
                    .iter()
                    .map(move |c| std::array::from_fn(|axis| f32::midpoint(c[axis], centre[axis]))),
            )
        })
        .collect()
}

/// Where players stand, find the collision floor under each point and then the
/// render floor nearest to that collision floor.
pub(super) fn report_walkable(points: &[Point], physics: &Grid<'_>, render: &Grid<'_>) {
    let mut gaps = Vec::new();
    let mut floors = 0;
    let mut facing_up = 0;
    for &point in points {
        let Some((drop, _)) = physics
            .nearest_floor(point)
            .filter(|floor| floor.0.abs() <= 24.0)
        else {
            continue;
        };
        floors += 1;
        let floor = [point[0], point[1], point[2] + drop];
        if let Some((gap, up)) = render
            .nearest_floor(floor)
            .filter(|floor| floor.0.abs() <= 64.0)
        {
            gaps.push(gap.abs());
            facing_up += usize::from(up > 0.0);
        }
    }
    gaps.sort_by(f32::total_cmp);
    let within = |limit: f32| {
        100.0 * gaps.iter().filter(|&&gap| gap <= limit).count() as f32 / floors.max(1) as f32
    };
    println!(
        "walkable: {} nav points, {floors} over a collision floor; render floor within 0.5u {:.1}%, 1u {:.1}%, 4u {:.1}%, 8u {:.1}%, 64u {:.1}%",
        points.len(),
        within(0.5),
        within(1.0),
        within(4.0),
        within(8.0),
        within(64.0),
    );
    println!(
        "  |gap| p50 {:.3} p90 {:.3} p95 {:.3} p99 {:.3}; counter-clockwise from above {:.2}%",
        percentile(&gaps, 0.5),
        percentile(&gaps, 0.9),
        percentile(&gaps, 0.95),
        percentile(&gaps, 0.99),
        100.0 * facing_up as f32 / gaps.len().max(1) as f32
    );
}

/// World collision includes the solid props, so a correctly placed prop lies on
/// it. For every non-identity placement, compare the row-major reading with the
/// transposed rotation, using only vertices the two put well apart, and tally
/// which reading puts more of them on collision.
pub(super) fn report_placements(map: &str, packages: &mut Packages<'_>, physics: &Grid<'_>) {
    const APART: f32 = 8.0;
    const ON: f32 = 2.0;
    let world = packages
        .data(&format!("maps/{map}/world.vwrld"))
        .unwrap()
        .unwrap();
    let mut placements = Vec::new();
    for node in world.field("m_worldNodes").unwrap().array().unwrap() {
        let prefix = node.field("m_worldNodePrefix").unwrap().string().unwrap();
        let node = packages
            .data(&format!("{}.vwnod", prefix.replace('\\', "/")))
            .unwrap()
            .unwrap();
        for object in items(&node, "m_sceneObjects").unwrap() {
            placements.push((
                "scene object",
                text(object, "m_renderableModel").unwrap().to_owned(),
                None,
                Transform::read(object.field("m_vTransform").unwrap()).unwrap(),
            ));
        }
        for aggregate in items(&node, "m_aggregateSceneObjects").unwrap() {
            let name = text(aggregate, "m_renderableModel").unwrap();
            let mut transforms = items(aggregate, "m_fragmentTransforms").unwrap().iter();
            for fragment in aggregate
                .field("m_aggregateMeshes")
                .unwrap()
                .array()
                .unwrap()
            {
                if fragment
                    .field("m_bHasTransform")
                    .unwrap()
                    .boolean()
                    .unwrap()
                {
                    placements.push((
                        "fragment",
                        name.to_owned(),
                        Some(fragment.field("m_nDrawCallIndex").unwrap().index().unwrap()),
                        Transform::read(transforms.next().unwrap()).unwrap(),
                    ));
                }
            }
        }
    }
    // [non-identity, distinguishable, row-major wins, transposed wins], then
    // the vertices on collision under each reading.
    let mut totals = BTreeMap::<&str, ([usize; 4], [usize; 3])>::new();
    let mut models = HashMap::new();
    for (kind, name, draw, transform) in &placements {
        if *transform == Transform::IDENTITY {
            continue;
        }
        let entry = totals.entry(kind).or_default();
        entry.0[0] += 1;
        let [x, y, z] = transform.0;
        let transposed = Transform([
            [x[0], y[0], z[0], x[3]],
            [x[1], y[1], z[1], y[3]],
            [x[2], y[2], z[2], z[3]],
        ]);
        let model = models
            .entry(name.clone())
            .or_insert_with(|| packages.model(name).unwrap());
        let Some(model) = model else {
            continue;
        };
        let mut on = [0_usize; 2];
        let mut distinct = 0;
        for mesh in &model.meshes {
            for (ordinal, part) in mesh.draws.iter().enumerate() {
                if draw.is_some_and(|draw| draw != ordinal) {
                    continue;
                }
                for &position in &part.positions {
                    let readings = [transform, &transposed].map(|t| t.apply(position));
                    let apart = sub(readings[0], readings[1]);
                    if dot(apart, apart) <= APART * APART {
                        continue;
                    }
                    distinct += 1;
                    for (count, point) in on.iter_mut().zip(readings) {
                        *count += usize::from(physics.distance(point, ON) < ON);
                    }
                }
            }
        }
        if distinct == 0 {
            continue;
        }
        entry.0[1] += 1;
        entry.0[2] += usize::from(on[0] > on[1]);
        entry.0[3] += usize::from(on[1] > on[0]);
        entry.1[0] += distinct;
        entry.1[1] += on[0];
        entry.1[2] += on[1];
    }
    println!("placements: {} in the world nodes", placements.len());
    for (kind, ([moved, distinguishable, row, transposed], [vertices, on_row, on_transposed])) in
        totals
    {
        println!(
            "  {kind}: {moved} non-identity, {distinguishable} distinguishable; winner per placement: row-major {row}, transposed {transposed}; of {vertices} telling vertices within {ON}u of collision: row-major {on_row}, transposed {on_transposed}"
        );
    }
}
