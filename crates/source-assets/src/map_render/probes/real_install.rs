//! The lighting of installed maps, measured.
//!
//! `VIBE_CS2_INSTALL=<install root> cargo test --release -p
//! vibe-cs-source-assets map_render::probes::real_install -- --ignored
//! --nocapture`
//!
//! `VIBE_CS2_MAPS=de_mirage,de_nuke` names the maps (default Mirage).
//!
//! The oracle is the map itself: where a surface is lightmapped, the probes and
//! the lightmap were baked from the same lights, so they have to agree, and
//! must agree worse with the normal turned around. That holds only if the BC6H
//! decoder, the atlas addressing, the cube's face order and the lightmap
//! coordinates are all right.
use std::path::PathBuf;

use super::*;
use crate::{
    Cs2AssetStore, VpkArchive,
    map_render::{
        AssetSource, MapRender, MapRenderReport, Packages, assemble_packages, entities, lighting,
    },
    map_scene::Encoding,
};

/// Sampled triangles are every this many of the lightmapped ones.
const STRIDE: usize = 41;

fn maps() -> Vec<String> {
    std::env::var("VIBE_CS2_MAPS")
        .unwrap_or_else(|_| "de_mirage".to_owned())
        .split(',')
        .map(str::to_owned)
        .collect()
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|i| a[i] - b[i])
}

fn dot3(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

#[allow(clippy::cast_precision_loss, reason = "counts for printing")]
fn percent(part: usize, whole: usize) -> f64 {
    100.0 * part as f64 / whole.max(1) as f64
}

/// The irradiance lightmap, decoded.
struct Irradiance {
    width: usize,
    height: usize,
    texels: Vec<[f32; 3]>,
}

impl Irradiance {
    fn decode(level: &crate::VtexMip) -> Self {
        let (width, height) = (level.width as usize, level.height as usize);
        let wide = width.div_ceil(4);
        let mut texels = vec![[0.0; 3]; width * height];
        for (index, block) in level.data.as_chunks::<16>().0.iter().enumerate() {
            for (texel, value) in decode_bc6h_block(block).into_iter().enumerate() {
                let x = index % wide * 4 + texel % 4;
                let y = index / wide * 4 + texel / 4;
                if x < width && y < height {
                    texels[y * width + x] = value;
                }
            }
        }
        Self {
            width,
            height,
            texels,
        }
    }

    fn at(&self, [u, v]: [f32; 2]) -> [f32; 3] {
        let place = |unit: f32, edge: usize| {
            #[allow(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                clippy::cast_precision_loss,
                reason = "an atlas coordinate"
            )]
            let texel = (unit * edge as f32).max(0.0) as usize;
            texel.min(edge - 1)
        };
        self.texels[place(v, self.height) * self.width + place(u, self.width)]
    }
}

/// One byte per texel of the shipped shadow channel; 255 means shadowed.
fn shadow_channel(level: &crate::VtexMip, encoding: Encoding, mask: [f32; 4]) -> Vec<u8> {
    let (width, height) = (level.width as usize, level.height as usize);
    let mut words = vec![0_u32; width * height];
    match encoding {
        Encoding::Bc4 => texture2ddecoder::decode_bc4(&level.data, width, height, &mut words),
        Encoding::Bc5 => texture2ddecoder::decode_bc5(&level.data, width, height, &mut words),
        _ => texture2ddecoder::decode_bc7(&level.data, width, height, &mut words),
    }
    .expect("shadow blocks");
    let channel = mask.iter().position(|&weight| weight > 0.0).unwrap_or(0);
    let byte = [2, 1, 0, 3][channel];
    words
        .into_iter()
        .map(|word| word.to_le_bytes()[byte])
        .collect()
}

fn log_luminance([r, g, b]: [f32; 3]) -> f32 {
    (0.2126 * r + 0.7152 * g + 0.0722 * b).max(1e-3).log2()
}

/// Median difference in stops and correlation of the log luminances.
#[allow(clippy::cast_precision_loss, reason = "statistics for printing")]
fn compare(pairs: &[(f32, f32)]) -> (f32, f64) {
    let count = pairs.len() as f64;
    let mean = pairs.iter().fold((0.0, 0.0), |sum, &(a, b)| {
        (sum.0 + f64::from(a) / count, sum.1 + f64::from(b) / count)
    });
    let (mut xx, mut yy, mut xy) = (0.0, 0.0, 0.0);
    for &(a, b) in pairs {
        let (a, b) = (f64::from(a) - mean.0, f64::from(b) - mean.1);
        xx += a * a;
        yy += b * b;
        xy += a * b;
    }
    let mut differences = pairs.iter().map(|(a, b)| (a - b).abs()).collect::<Vec<_>>();
    differences.sort_by(f32::total_cmp);
    let median = differences.get(differences.len() / 2).copied();
    (median.unwrap_or(f32::NAN), xy / (xx * yy).sqrt())
}

/// What the probes say about lightmapped spots against what the lightmap says.
fn agreement(render: &MapRender, probes: &Probes) {
    let Some(lightmap) = &render.lighting.lightmap else {
        println!("no lightmap to compare with");
        return;
    };
    let irradiance = Irradiance::decode(&lightmap.irradiance.level);
    let mut blocks = Blocks::new();
    let shadows = shadow_channel(
        &lightmap.shadow.level,
        lightmap.shadow.encoding,
        lightmap.shadow_mask,
    );
    let shadow_size = (
        lightmap.shadow.level.width as usize,
        lightmap.shadow.level.height as usize,
    );
    let black = irradiance
        .texels
        .iter()
        .filter(|texel| texel.iter().all(|value| value.to_bits() == 0))
        .count();
    let most = irradiance
        .texels
        .iter()
        .flatten()
        .copied()
        .fold(0.0_f32, f32::max);
    let finite = irradiance.texels.iter().flatten().all(|v| v.is_finite());
    println!(
        "irradiance texels: {:.2}% exactly black, largest {most}, all finite {finite}",
        percent(black, irradiance.texels.len())
    );

    let mut pairs = [Vec::new(), Vec::new()];
    let (mut agree, mut lit, mut sunlit) = (0, 0, 0);
    for batch in &render.batches {
        let BatchLight::Lightmap { coordinates, .. } = &batch.light else {
            continue;
        };
        if batch.overlay || batch.surface.alpha != crate::AlphaMode::Opaque {
            continue;
        }
        for triangle in batch.triangles.iter().step_by(STRIDE) {
            let corners = triangle.map(|index| batch.positions[index as usize]);
            let along = sub(corners[1], corners[0]);
            let across = sub(corners[2], corners[0]);
            let cross = [
                along[1] * across[2] - along[2] * across[1],
                along[2] * across[0] - along[0] * across[2],
                along[0] * across[1] - along[1] * across[0],
            ];
            let length = dot3(cross, cross).sqrt();
            if length < 200.0 {
                continue;
            }
            let normal = cross.map(|part| part / length);
            let point = std::array::from_fn(|i| {
                let centre: f32 = corners.iter().map(|corner| corner[i]).sum::<f32>() / 3.0;
                centre + 8.0 * normal[i]
            });
            let uv: [f32; 2] = std::array::from_fn(|axis| {
                let stored: f32 = triangle
                    .iter()
                    .map(|&index| f32::from(coordinates[index as usize][axis]))
                    .sum();
                stored / 3.0 / 65_535.0 * lightmap.uv_scale[axis]
            });
            let reference = log_luminance(irradiance.at(uv));
            for (side, sign) in [1.0_f32, -1.0].into_iter().enumerate() {
                let (sample, inside) =
                    probes.sample(&mut blocks, point, normal.map(|part| part * sign));
                if !inside {
                    continue;
                }
                pairs[side].push((reference, log_luminance(sample.irradiance)));
                if side == 0 && dot3(normal, render.lighting.sun_direction) > 0.2 {
                    #[allow(
                        clippy::cast_possible_truncation,
                        clippy::cast_sign_loss,
                        clippy::cast_precision_loss,
                        reason = "an atlas coordinate"
                    )]
                    let place = |unit: f32, edge: usize| {
                        ((unit * edge as f32).max(0.0) as usize).min(edge - 1)
                    };
                    let at =
                        place(uv[1], shadow_size.1) * shadow_size.0 + place(uv[0], shadow_size.0);
                    let baked = 1.0 - f32::from(shadows[at]) / 255.0;
                    lit += 1;
                    sunlit += usize::from(baked > 0.5);
                    agree += usize::from((baked > 0.5) == (sample.sun > 0.5));
                }
            }
        }
    }
    for (label, pairs) in ["normal", "flipped normal"].iter().zip(&pairs) {
        let (median, correlation) = compare(pairs);
        println!(
            "{label}: {} samples, median |stops| {median:.2}, correlation {correlation:.3}",
            pairs.len()
        );
    }
    println!(
        "sun visibility: probes and lightmap agree on {:.1}% of {lit} sun facing samples ({:.1}% lit)",
        percent(agree, lit),
        percent(sunlit, lit)
    );
}

/// The share of probe lit vertices whose irradiance is clipped by the byte form.
fn report_vertex_range(render: &MapRender) {
    let (mut clipped, mut count) = (0, 0);
    let mut levels = [0_usize; 256];
    for batch in &render.batches {
        if let BatchLight::Vertex(light) = &batch.light {
            for &[r, g, b, _] in light {
                let largest = r.max(g).max(b);
                clipped += usize::from(largest == 255);
                levels[usize::from(largest)] += 1;
                count += 1;
            }
        }
    }
    let mut seen = 0;
    let median = levels
        .iter()
        .position(|&held| {
            seen += held;
            seen * 2 >= count
        })
        .unwrap_or(0);
    #[allow(clippy::cast_precision_loss, reason = "a byte for printing")]
    let median = (median as f32 / 255.0).powi(2) * VERTEX_LIGHT_RANGE;
    println!(
        "probe lit vertices: {:.3}% clipped at irradiance {VERTEX_LIGHT_RANGE}, median largest channel {median:.3}",
        percent(clipped, count)
    );
}

#[test]
#[ignore = "requires VIBE_CS2_INSTALL pointing at a real CS2 installation"]
fn probes_agree_with_the_lightmaps_of_installed_maps() {
    let root = PathBuf::from(std::env::var_os("VIBE_CS2_INSTALL").expect("VIBE_CS2_INSTALL"));
    let store = Cs2AssetStore::open(root).expect("installation");
    for map in maps() {
        println!("\n== {map}");
        let opened = store
            .map_scene_sources(&map)
            .expect("sources")
            .packages
            .iter()
            .map(|path| VpkArchive::open(path).expect("package"))
            .collect::<Vec<_>>();
        let packages = opened.iter().collect::<Vec<_>>();
        let render = assemble_packages(&packages, &packages, &map).expect("assembly");
        let lit = &render.lighting;
        println!(
            "sun direction {:?} colour {:?}\ntonemap {:?}",
            lit.sun_direction, lit.sun_color, lit.tonemap
        );
        match &lit.lightmap {
            Some(lightmap) => println!(
                "lightmap: irradiance {}x{}, shadow {:?} {}x{} mask {:?}, uv scale {:?}",
                lightmap.irradiance.level.width,
                lightmap.irradiance.level.height,
                lightmap.shadow.encoding,
                lightmap.shadow.level.width,
                lightmap.shadow.level.height,
                lightmap.shadow_mask,
                lightmap.uv_scale
            ),
            None => println!("lightmap: none"),
        }
        println!("{:#?}", render.report.lighting);
        report_vertex_range(&render);

        let mut source = Packages(&packages);
        let world = source
            .data(&format!("maps/{map}/world.vwrld"))
            .expect("world")
            .expect("installed");
        let mut report = MapRenderReport::default();
        let entities = entities::read(&mut source, &world, &mut report).expect("entities");
        let light =
            lighting::load(&mut source, &world, &entities, &mut report.lighting).expect("lighting");
        let atlases = light.probes.irradiance.iter().chain(&light.probes.shadows);
        println!(
            "probe atlases hold {} MiB of the {} allowed",
            atlases.map(|atlas| atlas.blocks.len()).sum::<usize>() >> 20,
            ATLAS_BUDGET >> 20
        );
        agreement(&render, &light.probes);
    }
}
