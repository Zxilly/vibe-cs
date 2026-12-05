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
    collections::{BTreeMap, BTreeSet, HashMap},
    path::PathBuf,
    time::{Duration, Instant},
};

use super::{nodes::word, *};
use crate::{
    Cs2AssetStore, MapGeometry, SurfaceMaterial, decode_vtex_atlas_chain, decode_vtex_mask_chain,
    decode_vtex_mip_chain, extract_world_geometry,
    vector::{cross, dot, sub},
};

type Point = [f32; 3];
type Triangle = [Point; 3];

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

/// Unit normal and twice the area.
fn normal([a, b, c]: Triangle) -> (Point, f32) {
    let normal = cross(sub(b, a), sub(c, a));
    let length = dot(normal, normal).sqrt();
    if length == 0.0 {
        return ([0.0; 3], 0.0);
    }
    (normal.map(|value| value / length), length)
}

fn bounds(points: impl Iterator<Item = Point>) -> [Point; 2] {
    points.fold(
        [[f32::INFINITY; 3], [f32::NEG_INFINITY; 3]],
        |[low, high], point| {
            [
                std::array::from_fn(|axis| low[axis].min(point[axis])),
                std::array::from_fn(|axis| high[axis].max(point[axis])),
            ]
        },
    )
}

fn render_triangles(render: &MapRender) -> Vec<Triangle> {
    render
        .batches
        .iter()
        .flat_map(|batch| {
            batch
                .triangles
                .iter()
                .map(|triangle| triangle.map(|index| batch.positions[index as usize]))
        })
        .collect()
}

fn physics_triangles(geometry: &MapGeometry) -> Vec<Triangle> {
    geometry
        .triangles
        .iter()
        .map(|triangle| triangle.map(|index| geometry.vertices[index as usize]))
        .collect()
}

/// Triangles binned by the XY cells their bounds touch.
struct Grid<'a> {
    triangles: &'a [Triangle],
    cells: HashMap<[i32; 2], Vec<u32>>,
}

const CELL: f32 = 64.0;

fn cell(value: f32) -> i32 {
    (value / CELL).floor() as i32
}

impl<'a> Grid<'a> {
    fn new(triangles: &'a [Triangle]) -> Self {
        let mut cells = HashMap::<_, Vec<u32>>::new();
        for (index, triangle) in triangles.iter().enumerate() {
            let [low, high] = bounds(triangle.iter().copied());
            for x in cell(low[0])..=cell(high[0]) {
                for y in cell(low[1])..=cell(high[1]) {
                    cells.entry([x, y]).or_default().push(index as u32);
                }
            }
        }
        Self { triangles, cells }
    }

    fn column(&self, x: i32, y: i32) -> impl Iterator<Item = Triangle> + '_ {
        self.cells
            .get(&[x, y])
            .into_iter()
            .flatten()
            .map(|&index| self.triangles[index as usize])
    }

    /// The signed height and normal Z of the nearest roughly level surface
    /// straight above or below a point.
    fn nearest_floor(&self, point: Point) -> Option<(f32, f32)> {
        self.nearest_surface(point)
            .map(|(gap, normal)| (gap, normal[2]))
    }

    /// [`Self::nearest_floor`] with the whole unit normal.
    fn nearest_surface(&self, point: Point) -> Option<(f32, Point)> {
        self.column(cell(point[0]), cell(point[1]))
            .filter_map(|triangle| {
                let (normal, area) = normal(triangle);
                if area == 0.0 || normal[2].abs() < 0.5 {
                    return None;
                }
                let [a, b, c] = triangle;
                let edge = |from: Point, to: Point| {
                    (to[0] - from[0]) * (point[1] - from[1])
                        - (to[1] - from[1]) * (point[0] - from[0])
                };
                let sides = [edge(a, b), edge(b, c), edge(c, a)];
                let inside = sides.iter().all(|&side| side >= -1e-3)
                    || sides.iter().all(|&side| side <= 1e-3);
                if !inside {
                    return None;
                }
                let z = a[2]
                    - (normal[0] * (point[0] - a[0]) + normal[1] * (point[1] - a[1])) / normal[2];
                Some((z - point[2], normal))
            })
            .min_by(|left, right| left.0.abs().total_cmp(&right.0.abs()))
    }

    /// Distance to the closest triangle within `limit`, which must not exceed
    /// one cell.
    fn distance(&self, point: Point, limit: f32) -> f32 {
        let mut best = limit;
        for x in cell(point[0] - limit)..=cell(point[0] + limit) {
            for y in cell(point[1] - limit)..=cell(point[1] + limit) {
                for triangle in self.column(x, y) {
                    best = best.min(point_triangle_distance(point, triangle));
                }
            }
        }
        best
    }
}

/// Ericson, Real-Time Collision Detection, closest point on a triangle.
fn point_triangle_distance(p: Point, [a, b, c]: Triangle) -> f32 {
    let along = |from: Point, direction: Point, t: f32| -> Point {
        std::array::from_fn(|axis| from[axis] + direction[axis] * t)
    };
    let distance = |q: Point| dot(sub(p, q), sub(p, q)).sqrt();
    let (ab, ac, ap) = (sub(b, a), sub(c, a), sub(p, a));
    let (d1, d2) = (dot(ab, ap), dot(ac, ap));
    if d1 <= 0.0 && d2 <= 0.0 {
        return distance(a);
    }
    let bp = sub(p, b);
    let (d3, d4) = (dot(ab, bp), dot(ac, bp));
    if d3 >= 0.0 && d4 <= d3 {
        return distance(b);
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        return distance(along(a, ab, d1 / (d1 - d3)));
    }
    let cp = sub(p, c);
    let (d5, d6) = (dot(ab, cp), dot(ac, cp));
    if d6 >= 0.0 && d5 <= d6 {
        return distance(c);
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        return distance(along(a, ac, d2 / (d2 - d6)));
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && d4 - d3 >= 0.0 && d5 - d6 >= 0.0 {
        return distance(along(b, sub(c, b), (d4 - d3) / ((d4 - d3) + (d5 - d6))));
    }
    let denominator = 1.0 / (va + vb + vc);
    distance(along(along(a, ab, vb * denominator), ac, vc * denominator))
}

struct Random(u64);

impl Random {
    /// xorshift64, seeded so that reruns sample the same points.
    fn unit(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 40) as f32 / 16_777_216.0
    }
}

fn percentile(sorted: &[f32], fraction: f32) -> f32 {
    sorted
        .get(((sorted.len().saturating_sub(1)) as f32 * fraction) as usize)
        .copied()
        .unwrap_or(f32::NAN)
}

/// Sample upward-facing collision surfaces by area and measure how far the
/// nearest render floor is.
fn report_floors(physics: &[Triangle], render: &Grid<'_>, label: &str, upward: f32) {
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
fn walkable_points(map: &VpkArchive, name: &str) -> Vec<Point> {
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
fn report_walkable(points: &[Point], physics: &Grid<'_>, render: &Grid<'_>) {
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
fn report_placements(map: &str, packages: &mut Packages<'_>, physics: &Grid<'_>) {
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

/// Coordinates have nothing to be compared against, but a wrong offset, stream
/// or format shows as collapsed triangles or an implausible texel density.
fn report_coordinates(render: &MapRender) {
    let mut density = Vec::new();
    let mut collapsed = 0;
    let mut total = 0;
    let mut largest = 0.0_f32;
    for batch in &render.batches {
        for triangle in &batch.triangles {
            let corners = triangle.map(|index| batch.positions[index as usize]);
            let [a, b, c] = triangle.map(|index| batch.uvs[index as usize]);
            largest = [a, b, c]
                .iter()
                .flatten()
                .fold(largest, |most, value| most.max(value.abs()));
            let (_, world) = normal(corners);
            if world < 1.0 {
                continue;
            }
            total += 1;
            let uv = ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])).abs();
            if uv <= 1e-9 {
                collapsed += 1;
            } else {
                density.push((world / uv).sqrt());
            }
        }
    }
    density.sort_by(f32::total_cmp);
    println!(
        "coordinates: of {total} triangles over half a square unit, {:.2}% have no UV area; world units per UV unit p01 {:.1} p10 {:.1} p50 {:.1} p90 {:.1} p99 {:.1}; largest |u| or |v| {largest:.1}",
        100.0 * collapsed as f32 / total.max(1) as f32,
        percentile(&density, 0.01),
        percentile(&density, 0.1),
        percentile(&density, 0.5),
        percentile(&density, 0.9),
        percentile(&density, 0.99),
    );
}

/// Every emitted batch must have textures that decode, since a renderer has
/// nothing right to put in their place.
fn check_textures(render: &MapRender, packages: &[&VpkArchive]) {
    let mut colors = BTreeSet::new();
    let mut masks = BTreeSet::new();
    for batch in &render.batches {
        let atlas = batch.surface.animation.is_some();
        colors.extend(
            batch
                .surface
                .color_texture
                .as_deref()
                .map(|name| (name, atlas)),
        );
        masks.extend(batch.surface.tint_mask.as_deref());
    }
    let mut failures = Vec::new();
    for &(name, atlas) in &colors {
        let chain = read_compiled_resource(packages, name).and_then(|bytes| {
            if atlas {
                decode_vtex_atlas_chain(&bytes, 512)
            } else {
                decode_vtex_mip_chain(&bytes, 512)
            }
        });
        if let Err(error) = chain {
            failures.push(format!("{name}: {error}"));
        }
    }
    let mut mask_bytes = 0;
    for name in &masks {
        match read_compiled_resource(packages, name)
            .and_then(|bytes| decode_vtex_mask_chain(&bytes, 512))
        {
            Ok(chain) => mask_bytes += chain.mips.iter().map(|mip| mip.data.len()).sum::<usize>(),
            Err(error) => failures.push(format!("{name}: {error}")),
        }
    }
    println!(
        "textures: {} colour and {} tint masks decode at 512 ({:.1} MiB of masks)",
        colors.len(),
        masks.len(),
        mib(mask_bytes)
    );
    assert!(failures.is_empty(), "{failures:#?}");
}

/// Litter tilted to lie on a slope tells a rotation from its inverse, which
/// the stored bounds and the height of the turned up axis cannot.
fn report_clutter_tilt(clutter: &Kv3Value, physics: &Grid<'_>, tally: &mut (usize, usize, f64)) {
    let positions = clutter
        .field("m_instancePositions")
        .unwrap()
        .array()
        .unwrap();
    let rotations = clutter
        .field("m_InstanceOrientations32")
        .unwrap()
        .array()
        .unwrap();
    for (position, rotation) in positions.iter().zip(rotations) {
        let packed = word(rotation.integer().unwrap()).unwrap();
        let Transform(rows) = Transform::instance([0.0; 3], packed, 1.0).unwrap();
        let turned = rows.map(|row| row[2]);
        let inverse = [rows[2][0], rows[2][1], rows[2][2]];
        let Some((gap, mut floor)) = physics.nearest_surface(position.vector::<3>().unwrap())
        else {
            continue;
        };
        if floor[2] < 0.0 {
            floor = floor.map(|value| -value);
        }
        // Both readings agree on level ground and on upright instances.
        if gap.abs() > 8.0 || floor[2] > 0.97 || turned[2] > 0.97 {
            continue;
        }
        let gain = dot(turned, floor) - dot(inverse, floor);
        tally.0 += usize::from(gain > 0.0);
        tally.1 += usize::from(gain < 0.0);
        tally.2 += f64::from(gain);
    }
}

/// The world node stores the bounds of each clutter object, which nothing in the
/// placement reads, so they check positions and scales.
fn report_clutter(map: &str, packages: &mut Packages<'_>, physics: &Grid<'_>) {
    let mut tilt = (0, 0, 0.0);
    let world = packages
        .data(&format!("maps/{map}/world.vwrld"))
        .unwrap()
        .unwrap();
    let mut gaps = Vec::new();
    let mut up = Vec::new();
    let (mut outside, mut longest) = (0.0_f32, 0.0_f32);
    for node in world.field("m_worldNodes").unwrap().array().unwrap() {
        let prefix = node.field("m_worldNodePrefix").unwrap().string().unwrap();
        let node = packages
            .data(&format!("{}.vwnod", prefix.replace('\\', "/")))
            .unwrap()
            .unwrap();
        for clutter in items(&node, "m_clutterSceneObjects").unwrap() {
            let mut assembler = Assembler {
                sky: false,
                source: &mut *packages,
                models: HashMap::new(),
                materials: HashMap::new(),
                batches: BTreeMap::new(),
                triangles: 0,
                lightmapped: false,
                report: MapRenderReport::default(),
            };
            assembler.clutter(clutter).unwrap();
            report_clutter_tilt(clutter, physics, &mut tilt);
            if assembler.batches.is_empty() {
                continue;
            }
            let computed = bounds(
                assembler
                    .batches
                    .values()
                    .flat_map(|batch| batch.positions.iter().copied()),
            );
            let stored = clutter.field("m_Bounds").unwrap();
            let stored = ["m_vMinBounds", "m_vMaxBounds"]
                .map(|name| stored.field(name).unwrap().vector::<3>().unwrap());
            // The stored box may be looser than the vertices, never tighter.
            let gap = (0..3)
                .flat_map(|axis| {
                    [0, 1].map(|end: usize| (computed[end][axis] - stored[end][axis]).abs())
                })
                .fold(0.0_f32, f32::max);
            outside = (0..3).fold(outside, |most, axis| {
                most.max(stored[0][axis] - computed[0][axis])
                    .max(computed[1][axis] - stored[1][axis])
            });
            gaps.push(gap);
            // A wrong bit layout gives vectors longer than one and grass that
            // points anywhere.
            for rotation in clutter
                .field("m_InstanceOrientations32")
                .unwrap()
                .array()
                .unwrap()
            {
                let packed = word(rotation.integer().unwrap()).unwrap();
                let turned = Transform::instance([0.0; 3], packed, 1.0).unwrap();
                up.push(turned.apply([0.0, 0.0, 1.0])[2]);
                let part = |shift: u32, most: u32| {
                    ((packed >> shift) & most) as f32 * (2.0 / most as f32) - 1.0
                };
                let (x, y, z) = (part(0, 0x7ff), part(11, 0x3ff), part(21, 0x3ff));
                longest = longest.max((x * x + y * y + z * z).sqrt());
            }
        }
    }
    if gaps.is_empty() {
        return;
    }
    gaps.sort_by(f32::total_cmp);
    up.sort_by(f32::total_cmp);
    println!(
        "clutter: {} objects; largest per-axis gap to the stored bounds p50 {:.3} p90 {:.3} max {:.3}, furthest outside them {outside:.3}",
        gaps.len(),
        percentile(&gaps, 0.5),
        percentile(&gaps, 0.9),
        percentile(&gaps, 1.0),
    );
    println!(
        "clutter rotations: {} instances; longest packed vector {longest:.4}; Z of the turned up axis p01 {:.3} p10 {:.3} p50 {:.3}",
        up.len(),
        percentile(&up, 0.01),
        percentile(&up, 0.1),
        percentile(&up, 0.5),
    );
    println!(
        "clutter tilt on sloped collision: up axis nearer the floor normal for the rotation in {} instances, for its inverse in {}; summed gain {:.1}",
        tilt.0, tilt.1, tilt.2,
    );
}

/// Which materials make up the red of the picture.
fn report_backfaces(render: &MapRender, red: &[usize]) {
    let mut pixels = BTreeMap::<&str, usize>::new();
    let mut owners = red.iter();
    for batch in &render.batches {
        for (_, &count) in batch.triangles.iter().zip(&mut owners) {
            *pixels.entry(&batch.material).or_default() += count;
        }
    }
    let total = pixels.values().sum::<usize>();
    let mut rows = pixels
        .into_iter()
        .filter(|row| row.1 > 0)
        .collect::<Vec<_>>();
    rows.sort_by_key(|row| std::cmp::Reverse(row.1));
    let described = rows
        .iter()
        .map(|&(material, count)| {
            let batch = render.batches.iter().find(|b| b.material == material);
            (material, count, &batch.expect("batch of a row").surface)
        })
        .collect::<Vec<_>>();
    let two_sided = described
        .iter()
        .filter(|row| row.2.two_sided)
        .map(|row| row.1)
        .sum::<usize>();
    println!(
        "red pixels: {total} from {} materials, {:.1}% of them two-sided materials",
        described.len(),
        100.0 * two_sided as f32 / total.max(1) as f32
    );
    for (material, count, surface) in described.iter().take(8) {
        println!(
            "  {:5.1}% {} two_sided={} {material}",
            100.0 * *count as f32 / total.max(1) as f32,
            surface.shader,
            surface.two_sided,
        );
    }
}

/// Frames the playable area; distant scenery would shrink it to a dot.
/// Returns, per triangle, how many red pixels of the picture it owns.
fn write_map_png(
    path: &std::path::Path,
    triangles: &[Triangle],
    physics: &[Triangle],
) -> Vec<usize> {
    let [low, high] = bounds(physics.iter().flatten().copied());
    let margin = 256.0;
    write_png(
        path,
        triangles,
        [
            low.map(|value| value - margin),
            high.map(|value| value + margin),
        ],
    )
}

/// Orthographic view from above, shaded by face normal. Surfaces whose front
/// faces down are red, so inverted winding cannot hide.
fn write_png(path: &std::path::Path, triangles: &[Triangle], frame: [Point; 2]) -> Vec<usize> {
    const SIZE: usize = 1600;
    let [low, high] = frame;
    let scale = (SIZE - 1) as f32 / (high[0] - low[0]).max(high[1] - low[1]);
    let width = (((high[0] - low[0]) * scale) as usize + 1).min(SIZE);
    let height = (((high[1] - low[1]) * scale) as usize + 1).min(SIZE);
    let mut depth = vec![f32::NEG_INFINITY; width * height];
    let mut pixels = vec![[0_u8; 3]; width * height];
    let mut owner = vec![None; width * height];
    for (index, &triangle) in triangles.iter().enumerate() {
        let (normal, area) = normal(triangle);
        if area == 0.0 {
            continue;
        }
        // North up: image rows run towards -Y.
        let screen = triangle.map(|p| [(p[0] - low[0]) * scale, (high[1] - p[1]) * scale, p[2]]);
        let [a, b, c] = screen;
        let denominator = (b[1] - c[1]) * (a[0] - c[0]) + (c[0] - b[0]) * (a[1] - c[1]);
        if denominator.abs() < 1e-9 {
            continue;
        }
        let [lo, hi] = bounds(screen.into_iter());
        if hi[0] < 0.0 || hi[1] < 0.0 || lo[0] > width as f32 || lo[1] > height as f32 {
            continue;
        }
        let light = (normal[0] * -0.4 + normal[1] * 0.5 + normal[2].abs() * 0.77).abs();
        for y in lo[1].max(0.0) as usize..=(hi[1].max(0.0) as usize).min(height - 1) {
            for x in lo[0].max(0.0) as usize..=(hi[0].max(0.0) as usize).min(width - 1) {
                let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                let u = ((b[1] - c[1]) * (px - c[0]) + (c[0] - b[0]) * (py - c[1])) / denominator;
                let v = ((c[1] - a[1]) * (px - c[0]) + (a[0] - c[0]) * (py - c[1])) / denominator;
                let w = 1.0 - u - v;
                if u < 0.0 || v < 0.0 || w < 0.0 {
                    continue;
                }
                let z = u * a[2] + v * b[2] + w * c[2];
                let at = y * width + x;
                if z <= depth[at] {
                    continue;
                }
                depth[at] = z;
                owner[at] = (normal[2] < -0.05).then_some(index);
                let height_tone = ((z - low[2]) / (high[2] - low[2])).clamp(0.0, 1.0);
                let shade = (40.0 + 120.0 * light + 95.0 * height_tone).clamp(0.0, 255.0) as u8;
                pixels[at] = if normal[2] < -0.05 {
                    [shade, shade / 5, shade / 5]
                } else {
                    [shade; 3]
                };
            }
        }
    }
    let file = std::io::BufWriter::new(std::fs::File::create(path).expect("PNG file"));
    let mut encoder = png::Encoder::new(file, width as u32, height as u32);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder
        .write_header()
        .and_then(|mut writer| writer.write_image_data(pixels.as_flattened()))
        .expect("PNG data");
    println!("wrote {} ({width}x{height})", path.display());
    let mut red = vec![0; triangles.len()];
    for index in owner.into_iter().flatten() {
        red[index] += 1;
    }
    red
}

/// Records how large the inputs held during assembly get, and where the time
/// goes.
struct Measured<'a> {
    packages: Packages<'a>,
    models: usize,
    model_bytes: usize,
    largest_model_bytes: usize,
    largest_resource_bytes: usize,
    reading: Duration,
    decoding: Duration,
}

impl Measured<'_> {
    fn timed_read(&mut self, name: &str) -> Result<Option<Vec<u8>>> {
        let started = Instant::now();
        let bytes = self.packages.compiled(name);
        self.reading += started.elapsed();
        bytes
    }
}

impl AssetSource for Measured<'_> {
    fn compiled(&mut self, name: &str) -> Result<Option<Vec<u8>>> {
        self.timed_read(name)
    }

    fn lightmap(&mut self, name: &str, max_edge: u32) -> Result<Option<VtexBlocks>> {
        let started = Instant::now();
        let blocks = self.packages.lightmap(name, max_edge);
        self.reading += started.elapsed();
        blocks
    }

    fn data(&mut self, name: &str) -> Result<Option<Kv3Value>> {
        let Some(bytes) = self.timed_read(name)? else {
            return Ok(None);
        };
        let started = Instant::now();
        let data = decode_kv3(Resource::parse(&bytes)?.required(*b"DATA")?.data);
        self.decoding += started.elapsed();
        data.map(Some)
    }

    fn model(&mut self, name: &str) -> Result<Option<Model>> {
        let Some(bytes) = self.timed_read(name)? else {
            return Ok(None);
        };
        self.largest_resource_bytes = self.largest_resource_bytes.max(bytes.len());
        let started = Instant::now();
        let model = Some(Model::parse(&bytes)?);
        self.decoding += started.elapsed();
        if let Some(model) = &model {
            let bytes = model
                .meshes
                .iter()
                .flat_map(|mesh| &mesh.draws)
                .map(|draw| draw.positions.len() * 20 + draw.triangles.len() * 12)
                .sum::<usize>();
            self.models += 1;
            self.model_bytes += bytes;
            self.largest_model_bytes = self.largest_model_bytes.max(bytes);
        }
        Ok(model)
    }
}

/// Bytes of vertex and index data held by the assembled batches.
fn output_bytes(render: &MapRender) -> usize {
    render
        .batches
        .iter()
        .map(|batch| batch.positions.len() * 24 + batch.triangles.len() * 12)
        .sum()
}

fn mib(bytes: usize) -> f32 {
    bytes as f32 / 1_048_576.0
}

fn summarize(render: &MapRender) {
    let vertices = render
        .batches
        .iter()
        .map(|b| b.positions.len())
        .sum::<usize>();
    let triangles = render
        .batches
        .iter()
        .map(|b| b.triangles.len())
        .sum::<usize>();
    let materials = render
        .batches
        .iter()
        .map(|batch| &batch.material)
        .collect::<BTreeSet<_>>();
    let where_material = |holds: fn(&SurfaceMaterial) -> bool| {
        render
            .batches
            .iter()
            .filter(|batch| holds(&batch.surface))
            .map(|batch| batch.triangles.len())
            .sum::<usize>()
    };
    println!(
        "material traits (triangles): tint mask {}, second UV set {}, csgo_effects {}; ordered overlay batches {}",
        where_material(|surface| surface.tint_mask.is_some()),
        where_material(|surface| surface.uv_set == 2),
        where_material(SurfaceMaterial::is_effect_sheet),
        render
            .batches
            .iter()
            .filter(|b| b.overlay_order != 0)
            .count(),
    );
    println!(
        "{triangles} triangles, {vertices} vertices, {} batches ({} materials, {} overlay batches with {} triangles)",
        render.batches.len(),
        materials.len(),
        render.batches.iter().filter(|b| b.overlay).count(),
        render
            .batches
            .iter()
            .filter(|b| b.overlay)
            .map(|b| b.triangles.len())
            .sum::<usize>(),
    );
    println!(
        "output {:.1} MiB; largest batch {} vertices / {} triangles",
        mib(output_bytes(render)),
        render
            .batches
            .iter()
            .map(|b| b.positions.len())
            .max()
            .unwrap_or(0),
        render
            .batches
            .iter()
            .map(|b| b.triangles.len())
            .max()
            .unwrap_or(0),
    );
    let report = &render.report;
    println!(
        "nodes {}, placed draws {}, transformed {}, mirrored {}, without UV {}, hidden-layer {}, LOD fragments {}, degenerate {}, clutter instances {}",
        report.world_nodes,
        report.placed_draws,
        report.transformed_draws,
        report.mirrored_draws,
        report.draws_without_uv,
        report.hidden_layer_objects,
        report.lod_fragments,
        report.degenerate_placements,
        report.clutter_instances,
    );
    for (name, skip) in &report.skipped_materials {
        println!(
            "  skipped material {:?} {:8} triangles {name}",
            skip.reason, skip.triangles
        );
    }
    for (name, skip) in &report.skipped_models {
        println!(
            "  skipped model {:?}: {} placements, {name}",
            skip.reason, skip.placements
        );
    }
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

/// Which two-sided lit materials keep the front's normal on back faces. CS2
/// turns the normal of a back face towards the viewer unless the material sets
/// `F_DONT_FLIP_BACKFACE_NORMALS` (VRF `texturing.slang`), which
/// `SurfaceMaterial::keep_back_normals` carries.
#[test]
#[ignore = "requires VIBE_CS2_INSTALL pointing at a real CS2 installation"]
fn surveys_back_face_normal_flags() {
    let maps = std::env::var("VIBE_CS2_MAPS").unwrap_or_else(|_| {
        "de_mirage,de_ancient,de_overpass,de_nuke,cs_office,de_vertigo".to_owned()
    });
    let int_param = |material: &Kv3Value, name: &str| {
        material
            .get("m_intParams")
            .and_then(|params| params.array().ok())
            .into_iter()
            .flatten()
            .find(|param| param.get("m_name").and_then(|name| name.string().ok()) == Some(name))
            .and_then(|param| param.get("m_nValue")?.integer().ok())
            .unwrap_or(0)
    };
    let mut flagged = BTreeSet::new();
    for name in maps.split(',') {
        let opened = open(name);
        let packages = opened.iter().collect::<Vec<_>>();
        let render = assemble_packages(&packages, &packages, name).expect("assembled");
        let batches = render
            .batches
            .iter()
            .chain(render.sky.iter().flat_map(|sky| &sky.render.batches));
        let mut lit_two_sided = BTreeSet::new();
        let mut materials = BTreeSet::new();
        for batch in batches {
            materials.insert(&batch.material);
            if batch.surface.two_sided && !batch.surface.unlit {
                lit_two_sided.insert(&batch.material);
            }
        }
        let mut source = Packages(&packages);
        let mut kept = Vec::new();
        for material in &materials {
            let Some(data) = source.data(material).expect("material") else {
                continue;
            };
            if int_param(&data, "F_DONT_FLIP_BACKFACE_NORMALS") != 0 {
                kept.push((
                    lit_two_sided.contains(material),
                    data.get("m_shaderName")
                        .and_then(|shader| shader.string().ok())
                        .unwrap_or_default()
                        .to_owned(),
                    (*material).clone(),
                ));
            }
        }
        println!(
            "{name}: {} materials, {} two-sided and lit; keeping back-face normals: {kept:?}",
            materials.len(),
            lit_two_sided.len(),
        );
        flagged.extend(
            kept.into_iter()
                .filter(|row| row.0)
                .map(|row| (name.to_owned(), row.2)),
        );
    }
    println!("two-sided lit materials keeping back-face normals: {flagged:#?}");
}
