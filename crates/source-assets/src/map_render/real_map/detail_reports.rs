//! UV density, texture decoding, and clutter orientation audits for real maps.
use std::collections::{BTreeMap, BTreeSet, HashMap};

use super::super::{
    Assembler, AssetSource, MapRender, MapRenderReport, Packages, Transform, items, word,
};
use super::geometry::{Grid, bounds, dot, normal, percentile};
use super::mib;
use crate::{
    Kv3Value, VpkArchive, decode_vtex_atlas_chain, decode_vtex_mask_chain, decode_vtex_mip_chain,
    material::read_compiled_resource,
};

/// Coordinates have nothing to be compared against, but a wrong offset, stream
/// or format shows as collapsed triangles or an implausible texel density.
pub(super) fn report_coordinates(render: &MapRender) {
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
pub(super) fn check_textures(render: &MapRender, packages: &[&VpkArchive]) {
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
            Ok(mips) => mask_bytes += mips.iter().map(|mip| mip.data.len()).sum::<usize>(),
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
pub(super) fn report_clutter(map: &str, packages: &mut Packages<'_>, physics: &Grid<'_>) {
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
