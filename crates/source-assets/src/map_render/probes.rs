//! The light probe volumes of a map, sampled once per vertex of every lit
//! surface. Surfaces without a lightmap take their light from them; lightmapped
//! ones fall back on their irradiance where the baker left the lightmap unlit
//! ([`unbaked`]). A lightmap that the scene does not ship, as the 3D skybox's,
//! is sampled per vertex the same way.
//!
//! Follows `ValveResourceFormat` `SceneLightingVolume.cs`, `SceneLightProbe.cs`,
//! `Scene.cs` and `lighting_lpv.slang`, revision
//! de4b5fd2bcd5897e56ac887f71e3ea8333281d86 (MIT).
//! See ../../licenses/ValveResourceFormat-MIT.txt.
use std::collections::BTreeMap;

use super::{
    AssetSource, BatchLight, LightingFallback, LightingReport, MapRenderBatch,
    entities::Entity,
    lighting::{basis, compiled, unusable},
};
use crate::{
    Result, VtexBlockFormat,
    bc6h::decode_bc6h_block,
    map_scene::{
        ACTOR_GRID_MAX_CELLS, ACTOR_GRID_MAX_EDGE, ActorLighting, Encoding, Lightmap,
        LightmapImage, bounds,
    },
    read_vtex_volume,
};

/// What lights a surface when there is no probe volume.
const UNPROBED_IRRADIANCE: f32 = 0.5;
/// Probes are sampled this far off the surface, so that a wall does not take
/// the light from inside itself.
const PROBE_LIFT: f32 = 2.0;
const ACTOR_GRID_STEP: f32 = 96.0;
const DIAGONAL: f32 = 0.577_350_26;
/// The stored irradiance byte `b` means `(b / 255)^2` times this.
const LIGHT_RANGE: f32 = 4.0;
/// A lightmap texel this many times darker than the probes around it, or
/// darker still, was left unlit by the baker, which lights only what players
/// can see: the probes' irradiance lights it instead, while the share of the
/// sun stays the lightmap's. From [`BAKED_FROM`] on the lightmap is
/// kept as it is. Measured over the lightmapped surfaces of Mirage, Nuke,
/// Inferno and Ancient, the lightmap is within a stop of the probes on 75-86%
/// of the area. Where it is below 2^-10 of them it is near black (irradiance
/// under 0.002) on 96-100% of that area; from there to 2^-7 the near black
/// share falls off, and above it are shadows the probes are too coarse to
/// hold.
const UNBAKED_BELOW: f32 = 1.0 / 1024.0;
const BAKED_FROM: f32 = 1.0 / 256.0;

/// Decoded blocks kept of each probe atlas kind, as a power of two.
const CACHE_BITS: u32 = 15;
/// Most bytes of probe atlases a world keeps unpacked. The largest shipped one,
/// `de_cache`, keeps 157 MiB; a small package can name any number of large ones.
const ATLAS_BUDGET: usize = 512 * 1024 * 1024;

/// One light probe volume: a box of probes inside an atlas.
#[derive(Debug)]
struct Volume {
    /// World to volume rotation, one axis a row.
    rows: [[f32; 3]; 3],
    origin: [f32; 3],
    scales: [f32; 3],
    mins: [f32; 3],
    maxs: [f32; 3],
    /// Bounds in the world, to pass over most volumes quickly.
    low: [f32; 3],
    high: [f32; 3],
    /// Where the volume's probes start in the atlas, and how many there are.
    offset: [usize; 3],
    size: [usize; 3],
    /// Inner volumes have higher levels and win over outer ones.
    level: f64,
    irradiance: usize,
    shadow: Option<usize>,
}

impl Volume {
    fn read(entity: &Entity) -> Option<Self> {
        let axes = |name: &str| -> Option<[usize; 3]> {
            let mut values = [0; 3];
            for (value, axis) in values.iter_mut().zip(['x', 'y', 'z']) {
                let number = entity.number(&format!("light_probe_{name}_{axis}"))?;
                #[allow(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "checked to be a small whole count"
                )]
                let count = (0.0..65_536.0)
                    .contains(&number)
                    .then_some(number as usize)?;
                *value = count;
            }
            Some(values)
        };
        let origin = entity.vector::<3>("origin")?;
        let scales = entity.vector::<3>("scales").unwrap_or([1.0; 3]);
        let mins = entity.vector::<3>("box_mins")?;
        let maxs = entity.vector::<3>("box_maxs")?;
        let size = axes("size")?;
        let rows = basis(entity.vector("angles").unwrap_or([0.0; 3]));
        if size.contains(&0) || (0..3).any(|i| maxs[i] <= mins[i] || scales[i] == 0.0) {
            return None;
        }
        // The world position of every corner: the rotation's inverse is its
        // transpose.
        let mut low = [f32::INFINITY; 3];
        let mut high = [f32::NEG_INFINITY; 3];
        for corner in 0..8 {
            let local: [f32; 3] = std::array::from_fn(|i| {
                let face = if corner >> i & 1 == 1 { &maxs } else { &mins };
                face[i] * scales[i]
            });
            for i in 0..3 {
                let world = origin[i]
                    + local[0] * rows[0][i]
                    + local[1] * rows[1][i]
                    + local[2] * rows[2][i];
                low[i] = low[i].min(world);
                high[i] = high[i].max(world);
            }
        }
        Some(Self {
            rows,
            origin,
            scales,
            mins,
            maxs,
            low,
            high,
            offset: axes("atlas")?,
            size,
            level: entity.number("indoor_outdoor_level").unwrap_or(0.0),
            irradiance: 0,
            shadow: None,
        })
    }

    /// Where `point` lies in the box, each axis from 0 to 1 when inside.
    fn local(&self, point: [f32; 3]) -> [f32; 3] {
        let from: [f32; 3] = std::array::from_fn(|i| point[i] - self.origin[i]);
        std::array::from_fn(|i| {
            let rotated = dot(self.rows[i], from) / self.scales[i];
            (rotated - self.mins[i]) / (self.maxs[i] - self.mins[i])
        })
    }

    fn contains(&self, point: [f32; 3]) -> bool {
        (0..3).all(|i| point[i] >= self.low[i] && point[i] <= self.high[i])
            && self
                .local(point)
                .iter()
                .all(|axis| (0.0..=1.0).contains(axis))
    }

    /// Squared distance from the box, measured along its own axes.
    fn distance(&self, point: [f32; 3]) -> f32 {
        let local = self.local(point);
        (0..3)
            .map(|i| {
                let outside = (-local[i]).max(local[i] - 1.0).max(0.0);
                (outside * (self.maxs[i] - self.mins[i]) * self.scales[i]).powi(2)
            })
            .sum()
    }

    fn volume(&self) -> f32 {
        (0..3)
            .map(|i| (self.maxs[i] - self.mins[i]) * self.scales[i].abs())
            .product()
    }
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// A volume texture of 4x4 blocks, slice after slice.
#[derive(Debug)]
struct Atlas {
    width: usize,
    height: usize,
    depth: usize,
    blocks: Vec<u8>,
}

impl Atlas {
    fn read(
        source: &mut impl AssetSource,
        name: &str,
        format: VtexBlockFormat,
        max_bytes: usize,
    ) -> Result<Self> {
        let volume = read_vtex_volume(&compiled(source, name)?, max_bytes)?;
        if volume.format != format {
            return Err(unusable(format!("{name} is not {format:?}")));
        }
        Ok(Self {
            width: volume.width as usize,
            height: volume.height as usize,
            depth: volume.depth as usize,
            blocks: volume.data,
        })
    }

    /// The block holding a texel, and the texel's place in it.
    fn address(&self, [x, y, z]: [usize; 3]) -> (usize, usize) {
        let wide = self.width.div_ceil(4);
        let block = (z * self.height.div_ceil(4) + y / 4) * wide + x / 4;
        (block, (y % 4) * 4 + x % 4)
    }

    fn block(&self, index: usize) -> &[u8; 16] {
        self.blocks[index * 16..]
            .first_chunk()
            .expect("a volume holds all the blocks of its size")
    }
}

/// Recently decoded blocks: neighbouring vertices sample the same ones, and a
/// whole atlas of floats can exceed a gigabyte.
#[derive(Debug)]
struct Cache<T> {
    slots: Vec<Option<(u64, [T; 16])>>,
}

impl<T: Copy> Cache<T> {
    fn new() -> Self {
        Self {
            slots: vec![None; 1 << CACHE_BITS],
        }
    }

    fn texel(
        &mut self,
        atlas: usize,
        (block, texel): (usize, usize),
        decode: impl FnOnce() -> [T; 16],
    ) -> T {
        let key = (atlas as u64) << 40 | block as u64;
        #[allow(clippy::cast_possible_truncation, reason = "the top bits of the hash")]
        let slot = &mut self.slots
            [(key.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> (64 - CACHE_BITS)) as usize];
        match slot {
            Some((held, texels)) if *held == key => texels[texel],
            _ => slot.insert((key, decode())).1[texel],
        }
    }
}

/// Reads a lightmap at the vertices of the draws that would sample it, into
/// the light they carry instead.
pub(super) struct LightmapSampler<'a> {
    lightmap: &'a Lightmap<LightmapImage>,
    irradiance: Cache<[f32; 3]>,
    shadow: Cache<[u8; 4]>,
}

/// The four texels around a point of an image with their bilinear weights,
/// clamped at its edges.
fn footprint(image: &LightmapImage, uv: [f32; 2]) -> [([usize; 2], f32); 4] {
    let edges = [image.level.width as usize, image.level.height as usize];
    #[allow(clippy::cast_precision_loss, reason = "a texture edge")]
    let at: [f32; 2] =
        std::array::from_fn(|i| (uv[i] * edges[i] as f32 - 0.5).clamp(0.0, (edges[i] - 1) as f32));
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "not negative"
    )]
    let base = at.map(|value| value as usize);
    #[allow(clippy::cast_precision_loss, reason = "a texel coordinate")]
    let blend: [f32; 2] = std::array::from_fn(|i| at[i] - base[i] as f32);
    std::array::from_fn(|corner| {
        let step = [corner & 1, corner >> 1];
        let texel = std::array::from_fn(|i| (base[i] + step[i]).min(edges[i] - 1));
        let weight = (0..2)
            .map(|i| {
                if step[i] == 1 {
                    blend[i]
                } else {
                    1.0 - blend[i]
                }
            })
            .product();
        (texel, weight)
    })
}

/// The block holding a texel of an image, and the texel's place in it.
fn place(image: &LightmapImage, [x, y]: [usize; 2]) -> (usize, usize) {
    let wide = (image.level.width as usize).div_ceil(4);
    ((y / 4) * wide + x / 4, (y % 4) * 4 + x % 4)
}

impl<'a> LightmapSampler<'a> {
    pub(super) fn new(lightmap: &'a Lightmap<LightmapImage>) -> Self {
        Self {
            lightmap,
            irradiance: Cache::new(),
            shadow: Cache::new(),
        }
    }

    /// The light at stored lightmap coordinates, where the probes give
    /// `probes`; the scene format's light bytes in and out. The probes stand in
    /// for the irradiance only: the share of the sun stays the lightmap's, as
    /// the probes are too coarse to place a shadow.
    pub(super) fn vertex(&mut self, coordinates: [u16; 2], probes: [u8; 4]) -> [u8; 4] {
        let baked = self.sample(coordinates);
        let probes = decode(probes).irradiance;
        let share = unbaked(largest(baked.irradiance), largest(probes));
        encode(Sample {
            irradiance: std::array::from_fn(|i| {
                baked.irradiance[i] + (probes[i] - baked.irradiance[i]) * share
            }),
            sun: baked.sun,
        })
    }

    /// The light the lightmap holds at stored coordinates.
    fn sample(&mut self, coordinates: [u16; 2]) -> Sample {
        let scale = self.lightmap.uv_scale;
        let uv = std::array::from_fn(|i| f32::from(coordinates[i]) / 65_535.0 * scale[i]);
        let mut sample = Sample {
            irradiance: [0.0; 3],
            sun: 1.0,
        };
        let image = &self.lightmap.irradiance;
        for (texel, weight) in footprint(image, uv) {
            let address = place(image, texel);
            let value = self.irradiance.texel(0, address, || {
                let block = image.level.data[address.0 * 16..].first_chunk();
                decode_bc6h_block(block.expect("a level holds all the blocks of its size"))
            });
            for (sum, value) in sample.irradiance.iter_mut().zip(value) {
                *sum += weight * value;
            }
        }
        let image = &self.lightmap.shadow;
        let mask = self.lightmap.shadow_mask;
        // Bytes of one block.
        let size = if image.encoding == Encoding::Bc4 {
            8
        } else {
            16
        };
        for (texel, weight) in footprint(image, uv) {
            let address = place(image, texel);
            let value = self.shadow.texel(0, address, || {
                let mut words = [0_u32; 16];
                let block = &image.level.data[address.0 * size..][..size];
                match image.encoding {
                    Encoding::Bc4 => texture2ddecoder::decode_bc4_block(block, &mut words),
                    Encoding::Bc5 => texture2ddecoder::decode_bc5_block(block, &mut words),
                    _ => texture2ddecoder::decode_bc7_block(block, &mut words),
                }
                // The words are BGRA.
                words.map(|word| {
                    let [b, g, r, a] = word.to_le_bytes();
                    [r, g, b, a]
                })
            });
            let shadowed: f32 = value
                .iter()
                .zip(mask)
                .map(|(&byte, part)| f32::from(byte) / 255.0 * part)
                .sum();
            sample.sun -= weight * shadowed;
        }
        sample
    }
}

/// How much of a lightmapped point's irradiance the probes give instead of the lightmap,
/// from the largest channel of each one's irradiance: 1 where the baker left
/// the lightmap unlit, exactly 0 where it baked it. The scene's renderer
/// applies the same rule per pixel.
fn unbaked(lightmap: f32, probes: f32) -> f32 {
    if probes <= 0.0 {
        return 0.0;
    }
    let t = ((lightmap / probes - UNBAKED_BELOW) / (BAKED_FROM - UNBAKED_BELOW)).clamp(0.0, 1.0);
    1.0 - t * t * (3.0 - 2.0 * t)
}

fn largest(irradiance: [f32; 3]) -> f32 {
    irradiance.into_iter().fold(0.0, f32::max)
}

/// The light probe volumes of a map, in the order they apply.
#[derive(Debug)]
pub(super) struct Probes {
    volumes: Vec<Volume>,
    irradiance: Vec<Atlas>,
    shadows: Vec<Atlas>,
    channel: Option<usize>,
}

/// The blocks of [`Probes`] that one sampler decoded last. Decoding gives the
/// same texels whoever does it, so each thread keeps its own.
#[derive(Debug)]
pub(super) struct Blocks {
    irradiance: Cache<[f32; 3]>,
    shadow: Cache<u8>,
}

impl Blocks {
    pub(super) fn new() -> Self {
        Self {
            irradiance: Cache::new(),
            shadow: Cache::new(),
        }
    }
}

/// Light arriving at a surface.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Sample {
    pub(super) irradiance: [f32; 3],
    /// Share of the sun that is not shadowed.
    pub(super) sun: f32,
}

impl Probes {
    fn new(channel: Option<usize>) -> Self {
        Self {
            volumes: Vec::new(),
            irradiance: Vec::new(),
            shadows: Vec::new(),
            channel,
        }
    }

    /// Volumes whose box or irradiance cannot be read, or whose irradiance no
    /// longer fits [`ATLAS_BUDGET`], are left out and counted.
    pub(super) fn load(
        source: &mut impl AssetSource,
        entities: &[Entity],
        channel: Option<usize>,
        report: &mut LightingReport,
    ) -> Result<Self> {
        Self::load_within(source, entities, channel, report, ATLAS_BUDGET)
    }

    /// [`Self::load`] keeping at most `budget` bytes of atlases.
    fn load_within(
        source: &mut impl AssetSource,
        entities: &[Entity],
        channel: Option<usize>,
        report: &mut LightingReport,
        budget: usize,
    ) -> Result<Self> {
        let mut probes = Self::new(channel);
        let mut room = budget;
        // Atlases by name, so that volumes sharing one read it once.
        let mut irradiance = BTreeMap::new();
        let mut shadows = BTreeMap::new();
        let mut failure = None;
        for entity in entities {
            if !matches!(
                entity.class(),
                "env_combined_light_probe_volume" | "env_light_probe_volume"
            ) {
                continue;
            }
            let Some(mut volume) = Volume::read(entity) else {
                report.unread_probe_volumes += 1;
                failure = Some("a volume lacks its box or atlas place".to_owned());
                continue;
            };
            let name = entity.path("lightprobetexture");
            if !irradiance.contains_key(&name) {
                let atlas =
                    Atlas::read(source, &name, VtexBlockFormat::Bc6h, room).and_then(|atlas| {
                        // Six faces of a cube follow each other in depth.
                        if atlas.depth.is_multiple_of(6) {
                            Ok(atlas)
                        } else {
                            Err(unusable(format!("{name} does not hold six faces")))
                        }
                    });
                let index = match atlas {
                    Ok(atlas) => {
                        room -= atlas.blocks.len();
                        probes.irradiance.push(atlas);
                        Some(probes.irradiance.len() - 1)
                    }
                    Err(error) if error.is_package_fault() => return Err(error),
                    Err(error) => {
                        failure = Some(error.to_string());
                        None
                    }
                };
                irradiance.insert(name.clone(), index);
            }
            let Some(index) = irradiance[&name] else {
                report.unread_probe_volumes += 1;
                continue;
            };
            volume.irradiance = index;

            let atlas = &probes.irradiance[index];
            let size = [atlas.width, atlas.height, atlas.depth / 6];
            if (0..3).any(|axis| volume.offset[axis] + volume.size[axis] > size[axis]) {
                report.unread_probe_volumes += 1;
                failure = Some("a probe rectangle exceeds its atlas".to_owned());
                continue;
            }
            let name = entity.path("lightprobetexture_dlshd");
            if !name.is_empty() && !shadows.contains_key(&name) {
                let atlas = Atlas::read(source, &name, VtexBlockFormat::Bc7, room);
                let index = match atlas {
                    Ok(atlas) => {
                        room -= atlas.blocks.len();
                        probes.shadows.push(atlas);
                        Some(probes.shadows.len() - 1)
                    }
                    Err(error) if error.is_package_fault() => return Err(error),
                    Err(error) => {
                        failure = Some(error.to_string());
                        None
                    }
                };
                shadows.insert(name.clone(), index);
            }
            // Without a shadow atlas of the same layout the sun is unshadowed.
            volume.shadow = shadows.get(&name).copied().flatten().filter(|&shadow| {
                let atlas = &probes.shadows[shadow];
                let fits = [atlas.width, atlas.height, atlas.depth] == size;
                if !fits {
                    failure = Some(format!("{name} is not laid out like its irradiance"));
                }
                fits
            });
            probes.volumes.push(volume);
        }
        probes.sort();
        report.probe_volumes = probes.volumes.len();
        if probes.volumes.is_empty() {
            failure.get_or_insert_with(|| "no light probe volumes".to_owned());
        }
        if let Some(reason) = failure {
            report.fallbacks.insert(LightingFallback::Probes, reason);
        }
        Ok(probes)
    }

    /// Inner volumes first, then smaller ones, as the reference picks them.
    fn sort(&mut self) {
        self.volumes.sort_by(|a, b| {
            b.level
                .total_cmp(&a.level)
                .then_with(|| a.volume().total_cmp(&b.volume()))
        });
    }

    fn shadow_texel(
        &self,
        cache: &mut Cache<u8>,
        shadow: usize,
        channel: usize,
        texel: [usize; 3],
    ) -> u8 {
        let atlas = &self.shadows[shadow];
        let address = atlas.address(texel);
        cache.texel(shadow, address, || {
            let mut texels = [0_u32; 16];
            texture2ddecoder::decode_bc7_block(atlas.block(address.0), &mut texels);
            // The decoder returns BGRA words; the light names an RGBA channel.
            let byte = [2, 1, 0, 3][channel];
            texels.map(|word| word.to_le_bytes()[byte])
        })
    }

    pub(super) fn available(&self) -> bool {
        !self.volumes.is_empty()
    }

    /// Average the six faces of the local ambient cube for moving actors. Use
    /// a coarser grid if the map bounds would otherwise make the artifact huge.
    pub(super) fn actor_lighting(
        &self,
        batches: &[MapRenderBatch],
    ) -> Option<ActorLighting<Vec<[u8; 4]>>> {
        if self.volumes.is_empty() {
            return None;
        }
        // Outdoor volumes can span several times the bounds of playable
        // geometry. Allocate probes only around the world the player inhabits.
        let (low, high) = bounds(
            batches
                .iter()
                .flat_map(|batch| batch.positions.iter().copied()),
        );
        let ranges: [[f32; 2]; 3] =
            std::array::from_fn(|axis| [low[axis] - ACTOR_GRID_STEP, high[axis] + ACTOR_GRID_STEP]);
        if ranges.iter().flatten().any(|value| !value.is_finite()) {
            return None;
        }
        let origin = ranges.map(|[low, _]| low);
        let mut step = f64::from(ACTOR_GRID_STEP);
        let dimensions = loop {
            let cells =
                ranges.map(|[low, high]| ((f64::from(high) - f64::from(low)) / step).ceil() + 1.0);
            if cells
                .iter()
                .all(|&count| count <= f64::from(ACTOR_GRID_MAX_EDGE))
                && cells.iter().product::<f64>() <= f64::from(ACTOR_GRID_MAX_CELLS)
            {
                #[allow(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "bounded whole cell counts"
                )]
                break cells.map(|count| count as u32);
            }
            step *= 2.0;
        };
        #[allow(
            clippy::cast_possible_truncation,
            reason = "step covers finite Source map coordinates"
        )]
        let step = step as f32;
        if !step.is_finite() {
            return None;
        }
        let mut blocks = Blocks::new();
        let mut data = Vec::with_capacity(dimensions.iter().product::<u32>() as usize);
        for z in 0..dimensions[2] {
            for y in 0..dimensions[1] {
                for x in 0..dimensions[0] {
                    #[allow(
                        clippy::cast_precision_loss,
                        reason = "the grid has at most 262144 cells"
                    )]
                    let point =
                        std::array::from_fn(|axis| origin[axis] + [x, y, z][axis] as f32 * step);
                    let (a, _) = self.sample(&mut blocks, point, [DIAGONAL; 3]);
                    let (b, _) = self.sample(&mut blocks, point, [-DIAGONAL; 3]);
                    data.push(encode(Sample {
                        irradiance: std::array::from_fn(|i| {
                            f32::midpoint(a.irradiance[i], b.irradiance[i])
                        }),
                        sun: a.sun,
                    }));
                }
            }
        }
        Some(ActorLighting {
            origin,
            step,
            dimensions,
            data,
        })
    }

    /// The light at `point` on a surface facing `normal`, and whether a volume
    /// contains the point. Outside all of them the nearest one answers; volumes
    /// are not blended at their edges.
    pub(super) fn sample(
        &self,
        blocks: &mut Blocks,
        point: [f32; 3],
        normal: [f32; 3],
    ) -> (Sample, bool) {
        let found = self.volumes.iter().find(|volume| volume.contains(point));
        let inside = found.is_some();
        let Some(volume) = found.or_else(|| {
            self.volumes
                .iter()
                .min_by(|a, b| a.distance(point).total_cmp(&b.distance(point)))
        }) else {
            return (
                Sample {
                    irradiance: [UNPROBED_IRRADIANCE; 3],
                    sun: 1.0,
                },
                false,
            );
        };

        // Atlas texel coordinates, held half a texel inside the volume so that
        // filtering never reaches a neighbour's probes.
        let local = volume.local(point);
        #[allow(clippy::cast_precision_loss, reason = "atlas coordinates are small")]
        let at: [f32; 3] = std::array::from_fn(|i| {
            let size = volume.size[i] as f32;
            (local[i] * size).clamp(0.5, size - 0.5) + volume.offset[i] as f32 - 0.5
        });
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "not negative"
        )]
        let base = at.map(|value| value as usize);
        #[allow(clippy::cast_precision_loss, reason = "atlas coordinates are small")]
        let blend: [f32; 3] = std::array::from_fn(|i| at[i] - base[i] as f32);

        let atlas = &self.irradiance[volume.irradiance];
        let face_depth = atlas.depth / 6;
        let mut irradiance = [0.0; 3];
        let mut shadowed = 0.0;
        for corner in 0..8 {
            let step: [usize; 3] = std::array::from_fn(|i| corner >> i & 1);
            let weight: f32 = (0..3)
                .map(|i| {
                    if step[i] == 1 {
                        blend[i]
                    } else {
                        1.0 - blend[i]
                    }
                })
                .product();
            if weight <= 0.0 {
                continue;
            }
            let texel = [
                (base[0] + step[0]).min(atlas.width - 1),
                (base[1] + step[1]).min(atlas.height - 1),
                (base[2] + step[2]).min(face_depth - 1),
            ];
            // An ambient cube: the faces the normal points into, weighted by the
            // square of each of its components.
            for (axis, toward) in normal.into_iter().enumerate() {
                let face = if toward >= 0.0 { axis } else { axis + 3 };
                let address = atlas.address([texel[0], texel[1], texel[2] + face * face_depth]);
                let value = blocks.irradiance.texel(volume.irradiance, address, || {
                    decode_bc6h_block(atlas.block(address.0))
                });
                let share = weight * toward * toward;
                for (sum, value) in irradiance.iter_mut().zip(value) {
                    *sum += share * value;
                }
            }
            if let (Some(shadow), Some(channel)) = (volume.shadow, self.channel) {
                let value = self.shadow_texel(&mut blocks.shadow, shadow, channel, texel);
                shadowed += weight * f32::from(value) / 255.0;
            }
        }
        let sample = Sample {
            irradiance,
            sun: 1.0 - shadowed,
        };
        (sample, inside)
    }

    /// Fill the per-vertex light of a lit batch, and say how many of its
    /// vertices lie outside every volume. Without volumes a lightmapped batch
    /// gets no probe light, so that its lightmap stands as it is.
    pub(super) fn bake(&self, blocks: &mut Blocks, batch: &mut MapRenderBatch) -> u64 {
        let light = match &mut batch.light {
            BatchLight::None => return 0,
            BatchLight::Lightmap { light, .. } if self.volumes.is_empty() => {
                *light = vec![[0; 4]; batch.positions.len()];
                return 0;
            }
            BatchLight::Vertex(light) | BatchLight::Lightmap { light, .. } => light,
        };
        let mut outside = 0;
        *light = normals(&batch.positions, &batch.triangles)
            .into_iter()
            .zip(&batch.positions)
            .map(|(normal, &position)| {
                let point = std::array::from_fn(|i| position[i] + PROBE_LIFT * normal[i]);
                let (sample, inside) = self.sample(blocks, point, normal);
                outside += u64::from(!inside && !self.volumes.is_empty());
                encode(sample)
            })
            .collect();
        outside
    }

    /// Unpack each occupied BC6H probe volume once into in-memory 6-face `RGB9_E5`
    /// ambient cubes and `R8` sun visibility without any container encoding.
    pub(super) fn extract_volumes(
        &self,
    ) -> Result<Vec<crate::map_light_probes::NativeProbeVolume>> {
        use crate::map_light_probes::{
            MAX_PROBE_IRRADIANCE_BYTES, MAX_PROBE_VOLUMES, NativeProbeVolume,
        };

        if self.volumes.len() > MAX_PROBE_VOLUMES {
            return Err(unusable("light probe volume count exceeds limit"));
        }
        let cell_count = |v: &Volume| v.size.into_iter().try_fold(1_usize, usize::checked_mul);
        let _cells = self
            .volumes
            .iter()
            .try_fold(0_usize, |n, v| n.checked_add(cell_count(v)?))
            .filter(|&n| n <= MAX_PROBE_IRRADIANCE_BYTES / 24)
            .ok_or_else(|| unusable("light probe irradiance exceeds budget"))?;

        let mut volumes = Vec::with_capacity(self.volumes.len());
        let mut faces = Cache::<u32>::new();
        let mut shadows = Cache::<u8>::new();
        for volume in &self.volumes {
            let atlas = &self.irradiance[volume.irradiance];
            let face_depth = atlas.depth / 6;
            let count = volume.size[0] * volume.size[1] * volume.size[2];
            let mut irradiance_rgb9e5 = Vec::with_capacity(count * 6);
            let mut sun = Vec::with_capacity(if volume.shadow.is_some() && self.channel.is_some() {
                count
            } else {
                1
            });
            let shadow = volume.shadow.zip(self.channel);
            for z in 0..volume.size[2] {
                for y in 0..volume.size[1] {
                    for x in 0..volume.size[0] {
                        let at = [
                            volume.offset[0] + x,
                            volume.offset[1] + y,
                            volume.offset[2] + z,
                        ];
                        for face in 0..6 {
                            let address = atlas.address([at[0], at[1], at[2] + face * face_depth]);
                            let color = faces.texel(volume.irradiance, address, || {
                                decode_bc6h_block(atlas.block(address.0)).map(rgb9e5)
                            });
                            irradiance_rgb9e5.push(color);
                        }
                        if let Some((shadow_atlas, channel)) = shadow {
                            sun.push(255 - self.shadow_texel(&mut shadows, shadow_atlas, channel, at));
                        }
                    }
                }
            }
            if shadow.is_none() {
                sun.push(255);
            }
            let dimensions = volume
                .size
                .map(|axis| u32::try_from(axis).expect("16-bit entity dimension"));
            let sun_dimensions = if sun.iter().all(|&v| v == sun[0]) {
                sun.truncate(1);
                [1; 3]
            } else {
                dimensions
            };
            volumes.push(NativeProbeVolume {
                origin: volume.origin,
                rows: volume.rows,
                scales: volume.scales,
                mins: volume.mins,
                maxs: volume.maxs,
                dimensions,
                irradiance_rgb9e5,
                sun_dimensions,
                sun,
            });
        }
        Ok(volumes)
    }
}

pub(crate) fn load_probe_volumes(
    archives: &[&crate::VpkArchive],
    map: &str,
) -> Result<Vec<crate::map_light_probes::NativeProbeVolume>> {
    use super::{MapRenderReport, Packages, entities, lighting};
    use crate::SourceAssetError;

    let mut source = Packages(archives);
    let name = format!("maps/{map}/world.vwrld");
    let world = source
        .data(&name)?
        .ok_or_else(|| SourceAssetError::EntryNotFound(format!("{name}_c")))?;
    let mut report = MapRenderReport::default();
    let entities = entities::read(&mut source, &world, &mut report)?;
    Probes::load(
        &mut source,
        &entities,
        lighting::probe_sun_channel(&entities),
        &mut report.lighting,
    )?
    .extract_volumes()
}

/// The light byte quad of the scene format: `rgb` is the square root of the
/// irradiance over its range, `a` the share of the sun.
fn encode(sample: Sample) -> [u8; 4] {
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped to the byte range first"
    )]
    let byte = |unit: f32| (unit.clamp(0.0, 1.0) * 255.0).round() as u8;
    let [r, g, b] = sample
        .irradiance
        .map(|value| byte((value.max(0.0) / LIGHT_RANGE).sqrt()));
    [r, g, b, byte(sample.sun)]
}

/// What [`encode`] stored.
fn decode([r, g, b, a]: [u8; 4]) -> Sample {
    let unit = |byte: u8| f32::from(byte) / 255.0;
    Sample {
        irradiance: [r, g, b].map(|byte| unit(byte).powi(2) * LIGHT_RANGE),
        sun: unit(a),
    }
}

/// One normal per vertex, the faces around it weighted by their area; up where
/// there is none to speak of.
pub(crate) fn normals(positions: &[[f32; 3]], triangles: &[[u32; 3]]) -> Vec<[f32; 3]> {
    let mut normals = vec![[0.0_f32; 3]; positions.len()];
    for triangle in triangles {
        let [first, second, third] = triangle.map(|index| positions[index as usize]);
        let along: [f32; 3] = std::array::from_fn(|i| second[i] - first[i]);
        let across: [f32; 3] = std::array::from_fn(|i| third[i] - first[i]);
        let face = [
            along[1] * across[2] - along[2] * across[1],
            along[2] * across[0] - along[0] * across[2],
            along[0] * across[1] - along[1] * across[0],
        ];
        for &index in triangle {
            for (sum, part) in normals[index as usize].iter_mut().zip(face) {
                *sum += part;
            }
        }
    }
    for normal in &mut normals {
        let length = dot(*normal, *normal).sqrt();
        *normal = if length > 0.0 && length.is_finite() {
            normal.map(|part| part / length)
        } else {
            [0.0, 0.0, 1.0]
        };
    }
    normals
}

/// `GL_RGB9_E5`, one shared exponent and three unsigned nine-bit mantissas.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "nonnegative mantissas are rounded to at most nine bits"
)]
pub(super) fn rgb9e5(rgb: [f32; 3]) -> u32 {
    let rgb = rgb.map(|v| v.clamp(0.0, 65_408.0));
    let maximum = rgb.into_iter().fold(0.0, f32::max);
    let mut exponent = (maximum.to_bits() >> 23).saturating_sub(111);
    let mut scale = f32::from_bits((151 - exponent) << 23);
    if (maximum * scale + 0.5) >= 512.0 {
        exponent += 1;
        scale *= 0.5;
    }
    let [r, g, b] = rgb.map(|v| (v * scale + 0.5) as u32);
    r | (g << 9) | (b << 18) | (exponent << 27)
}

#[cfg(test)]
mod real_install;
#[cfg(test)]
mod tests;
