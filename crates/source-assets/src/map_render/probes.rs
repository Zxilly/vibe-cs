//! The light probe volumes of a map, sampled once per vertex of every lit
//! surface. Surfaces without a lightmap take their light from them; lightmapped
//! ones fall back on their irradiance where the baker left the lightmap unlit
//! ([`unbaked`]). A lightmap that the scene does not ship, as the 3D skybox's,
//! is sampled per vertex the same way.
//!
//! Volumes blend as the game's lightmap version 8.2 blends them: in order of
//! priority, each weighted by what the ones before it left uncovered, and an
//! `env_combined_light_probe_volume` fading out over its edge distances. The
//! sky's ambient light fills in what they leave of a probe-lit surface's light;
//! a lightmapped surface's stand-in fades out with them, as the game never
//! lights it from probes or sky. An entity's scale does not resize its volume.
//!
//! A probe-lit vertex also takes the volumes' baked shadows of the four
//! channels the lights shaded at run time read theirs from, and one of a
//! surface lit from behind the probes' light off its back as well: a two-sided
//! surface's back faces take it, as the game samples the probes along their
//! reversed normal, and a transmissive one adds it in its transmissive colour
//! (`F_TRANSMISSIVE_BACKFACE_NDOTL`, VRF `lighting.slang`
//! `CalculateIndirectLighting`).
//!
//! Follows `ValveResourceFormat` `SceneLightingVolume.cs`, `SceneLightProbe.cs`,
//! `SceneEnvMap.cs`, `Scene.cs` and `lighting_lpv.slang`, revision
//! de4b5fd2bcd5897e56ac887f71e3ea8333281d86 (MIT).
//! See ../../licenses/ValveResourceFormat-MIT.txt.
use std::collections::BTreeMap;

use super::{
    AssetSource, BatchLight, LightingFallback, LightingReport, MapRenderBatch, compiled,
    entities::Entity, invalid, lighting::Ambient, transform::basis,
};
use crate::{
    Result, VtexBlockFormat,
    bc6h::decode_bc6h_block,
    map_scene::{Lightmap, LightmapImage},
    read_vtex_volume,
    vector::dot,
};

/// The skin, in game units, that grows every volume's box on each side
/// (`SceneEnvMap.BoundsExtend`).
const BOUNDS_EXTEND: f32 = 0.1;
/// Coverage beyond which no further volume and no sky is blended.
const COVERED: f32 = 0.99;
/// Vertices that a thread takes at a time.
const JOB_VERTICES: usize = 1 << 14;
/// Most threads that bake the probe light. Each holds its own block caches,
/// about 8 MiB, for the whole bake; more threads gain little.
const MAX_THREADS: usize = 8;
/// Probes are sampled this far off the surface, so that a wall does not take
/// the light from inside itself.
const PROBE_LIFT: f32 = 2.0;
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
    mins: [f32; 3],
    maxs: [f32; 3],
    /// Bounds in the world, grown by the skin, to pass over most volumes
    /// quickly.
    low: [f32; 3],
    high: [f32; 3],
    /// The skin and the inverse fade width, in units of the box.
    extend: [f32; 3],
    fade: [f32; 3],
    /// Where the volume's probes start in the atlas, and how many there are.
    offset: [usize; 3],
    size: [usize; 3],
    /// Inner volumes have higher levels and win over outer ones.
    level: f64,
    handshake: f64,
    irradiance: usize,
    shadow: Option<usize>,
}

impl Volume {
    /// `fades`: the volume fades out over its `edge_fade_dists`, where others
    /// end at their box.
    fn read(entity: &Entity, fades: bool) -> Option<Self> {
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
        let mins = entity.vector::<3>("box_mins")?;
        let maxs = entity.vector::<3>("box_maxs")?;
        let size = axes("size")?;
        let rows = basis(entity.vector("angles").unwrap_or([0.0; 3]));
        if size.contains(&0) || (0..3).any(|i| maxs[i] <= mins[i]) {
            return None;
        }
        let edges: [f32; 3] = std::array::from_fn(|i| maxs[i] - mins[i]);
        let fades = if fades {
            entity.vector::<3>("edge_fade_dists").unwrap_or([0.0; 3])
        } else {
            [0.0; 3]
        };
        // The world position of every corner of the grown box: the rotation's
        // inverse is its transpose.
        let mut low = [f32::INFINITY; 3];
        let mut high = [f32::NEG_INFINITY; 3];
        for corner in 0..8 {
            let local: [f32; 3] = std::array::from_fn(|i| {
                if corner >> i & 1 == 1 {
                    maxs[i] + BOUNDS_EXTEND
                } else {
                    mins[i] - BOUNDS_EXTEND
                }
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
            mins,
            maxs,
            low,
            high,
            extend: edges.map(|edge| BOUNDS_EXTEND / edge),
            // No fade is a hard edge (`SceneEnvMap.GetInverseEdgeFade`).
            fade: std::array::from_fn(|i| {
                if fades[i] > 0.0 {
                    edges[i] / fades[i]
                } else {
                    f32::MAX
                }
            }),
            offset: axes("atlas")?,
            size,
            level: entity.number("indoor_outdoor_level").unwrap_or(0.0),
            handshake: entity.number("handshake").unwrap_or(0.0),
            irradiance: 0,
            shadow: None,
        })
    }

    /// Where `point` lies in the box, each axis from 0 to 1 when inside.
    fn local(&self, point: [f32; 3]) -> [f32; 3] {
        let from: [f32; 3] = std::array::from_fn(|i| point[i] - self.origin[i]);
        std::array::from_fn(|i| {
            (dot(self.rows[i], from) - self.mins[i]) / (self.maxs[i] - self.mins[i])
        })
    }

    /// How much of the light at `point` the volume gives before any other
    /// does, and where the point lies in it; `None` where it gives none.
    fn weight(&self, point: [f32; 3]) -> Option<(f32, [f32; 3])> {
        if !(0..3).all(|i| point[i] >= self.low[i] && point[i] <= self.high[i]) {
            return None;
        }
        let local = self.local(point);
        let fade = (0..3)
            .map(|i| {
                let from_min = (local[i] + self.extend[i]) * self.fade[i];
                let from_max = (1.0 - local[i] + self.extend[i]) * self.fade[i];
                from_min.min(from_max).clamp(0.0, 1.0)
            })
            .fold(1.0, f32::min);
        let weight = fade * fade * (3.0 - 2.0 * fade);
        (weight > 0.0).then_some((weight, local))
    }

    fn volume(&self) -> f32 {
        (0..3).map(|i| self.maxs[i] - self.mins[i]).product()
    }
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
            return Err(invalid(format!("{name} is not {format:?}")));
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
    shadow: Cache<u8>,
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
        // Only the 3D skybox is sampled here, and it draws no run-time lights,
        // so its shadow lightmap is always the sun's one channel as BC4
        // (`lighting::lightmap` without `all`), or a block of zeros.
        let image = &self.lightmap.shadow;
        for (texel, weight) in footprint(image, uv) {
            let address = place(image, texel);
            let value = self.shadow.texel(0, address, || {
                let mut words = [0_u32; 16];
                texture2ddecoder::decode_bc4_block(
                    &image.level.data[address.0 * 8..][..8],
                    &mut words,
                );
                // The words are BGRA.
                words.map(|word| word.to_le_bytes()[2])
            });
            sample.sun -= weight * f32::from(value) / 255.0;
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

/// The light probe volumes of a map, in the order they apply, and the sky's
/// light where they do not reach.
#[derive(Debug)]
pub(super) struct Probes {
    volumes: Vec<Volume>,
    irradiance: Vec<Atlas>,
    shadows: Vec<Atlas>,
    channel: Option<usize>,
    ambient: Ambient,
}

/// Light arriving at a surface.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Sample {
    pub(super) irradiance: [f32; 3],
    /// Share of the sun that is not shadowed.
    pub(super) sun: f32,
}

impl Probes {
    fn new(channel: Option<usize>, ambient: Ambient) -> Self {
        Self {
            volumes: Vec::new(),
            irradiance: Vec::new(),
            shadows: Vec::new(),
            channel,
            ambient,
        }
    }

    /// Volumes whose box or irradiance cannot be read, or whose irradiance no
    /// longer fits [`ATLAS_BUDGET`], are left out and counted.
    pub(super) fn load(
        source: &mut impl AssetSource,
        entities: &[Entity],
        channel: Option<usize>,
        ambient: Ambient,
        report: &mut LightingReport,
    ) -> Result<Self> {
        Self::load_within(source, entities, channel, ambient, report, ATLAS_BUDGET)
    }

    /// [`Self::load`] keeping at most `budget` bytes of atlases.
    fn load_within(
        source: &mut impl AssetSource,
        entities: &[Entity],
        channel: Option<usize>,
        ambient: Ambient,
        report: &mut LightingReport,
        budget: usize,
    ) -> Result<Self> {
        let mut probes = Self::new(channel, ambient);
        let mut room = budget;
        // Atlases by name, so that volumes sharing one read it once.
        let mut irradiance = BTreeMap::new();
        let mut shadows = BTreeMap::new();
        let mut failure = None;
        for entity in entities {
            // Only a volume that also bakes a cubemap fades at its edges
            // (`EnvLightProbeVolume.cs`).
            let fades = match entity.class() {
                "env_combined_light_probe_volume" => true,
                "env_light_probe_volume" => false,
                _ => continue,
            };
            let Some(mut volume) = Volume::read(entity, fades) else {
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
                            Err(invalid(format!("{name} does not hold six faces")))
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

    /// Inner volumes first, then smaller ones, as the reference orders them;
    /// it sorts by handshake before that.
    fn sort(&mut self) {
        self.volumes.sort_by(|a, b| {
            b.level
                .total_cmp(&a.level)
                .then_with(|| a.volume().total_cmp(&b.volume()))
                .then_with(|| a.handshake.total_cmp(&b.handshake))
        });
    }

    /// A sampler with caches of its own, for one thread.
    pub(super) fn sampler(&self) -> Sampler<'_> {
        Sampler {
            probes: self,
            irradiance: Cache::new(),
            shadow: Cache::new(),
        }
    }

    /// Fill the per-vertex light of the lit batches, and say how many of their
    /// vertices the volumes do not wholly cover. The sky fills in only for
    /// probe-lit vertices: a lightmapped one's stand-in is the volumes' light
    /// alone, so that outside them its lightmap stands as it is. A batch lit
    /// from its vertex streams is left as it is: the game gives it neither
    /// probe light nor baked shadows. `shadows`: the probe-lit batches take
    /// the baked shadows of every channel. Every thread
    /// takes pieces of the batches in turn, each with caches of its own.
    pub(super) fn bake(&self, batches: &mut [MapRenderBatch], shadows: bool) -> u64 {
        let threads = std::thread::available_parallelism()
            .map_or(1, std::num::NonZero::get)
            .min(MAX_THREADS);
        // No more threads than there are pieces to take.
        let pieces = batches
            .iter()
            .filter(|batch| {
                matches!(
                    batch.light,
                    BatchLight::Vertex(_) | BatchLight::Lightmap { .. }
                )
            })
            .map(|batch| batch.positions.len().div_ceil(JOB_VERTICES))
            .sum::<usize>();
        let mut samplers = (0..threads.min(pieces))
            .map(|_| self.sampler())
            .collect::<Vec<_>>();
        let mut lit = batches
            .iter_mut()
            .filter_map(|batch| {
                let vertices = batch.positions.len();
                let (light, sky) = match &mut batch.light {
                    BatchLight::None | BatchLight::Stream(_) => return None,
                    BatchLight::Vertex(light) => (light, true),
                    BatchLight::Lightmap { light, .. } => (light, false),
                };
                *light = vec![[0; 4]; vertices];
                let stream = |wanted: bool| {
                    if wanted {
                        vec![[0; 4]; vertices]
                    } else {
                        Vec::new()
                    }
                };
                // A lightmapped surface takes no probe light from behind.
                let behind = sky && batch.surface.lit_from_behind();
                batch.shadows = stream(shadows && sky);
                batch.back_light = stream(behind);
                Some(Lit {
                    positions: &batch.positions,
                    normals: &batch.normals,
                    light,
                    shadows: &mut batch.shadows,
                    back_light: &mut batch.back_light,
                    flags: Flags { sky, behind },
                })
            })
            .collect::<Vec<_>>();
        Self::light_batches(&mut samplers, &mut lit)
    }

    /// Light the lit batches: their positions, normals and light.
    fn light_batches(samplers: &mut [Sampler<'_>], lit: &mut [Lit<'_>]) -> u64 {
        let jobs = lit
            .iter_mut()
            .flat_map(
                |Lit {
                     positions,
                     normals,
                     light,
                     shadows,
                     back_light,
                     flags,
                 }| {
                    let flags = *flags;
                    let mut shadows = shadows.chunks_mut(JOB_VERTICES);
                    let mut back_light = back_light.chunks_mut(JOB_VERTICES);
                    light
                        .chunks_mut(JOB_VERTICES)
                        .zip(
                            positions
                                .chunks(JOB_VERTICES)
                                .zip(normals.chunks(JOB_VERTICES)),
                        )
                        .map(move |(light, vertices)| Job {
                            vertices,
                            light,
                            shadows: shadows.next().unwrap_or_default(),
                            back_light: back_light.next().unwrap_or_default(),
                            flags,
                        })
                },
            )
            .collect::<Vec<_>>();
        let queue = std::sync::Mutex::new(jobs.into_iter());
        std::thread::scope(|scope| {
            let running = samplers
                .iter_mut()
                .map(|sampler| {
                    let queue = &queue;
                    scope.spawn(move || {
                        let mut outside = 0;
                        loop {
                            let job = queue.lock().expect("a probe bake thread panicked").next();
                            let Some(job) = job else {
                                return outside;
                            };
                            outside += sampler.light(job);
                        }
                    })
                })
                .collect::<Vec<_>>();
            running
                .into_iter()
                .map(|thread| thread.join().expect("a probe bake thread panicked"))
                .sum()
        })
    }
}

/// A lit batch's vertices and the light and shadows to fill in for them; no
/// shadows or light from behind when those are empty.
struct Lit<'a> {
    positions: &'a [[f32; 3]],
    normals: &'a [[f32; 3]],
    light: &'a mut [[u8; 4]],
    shadows: &'a mut [[u8; 4]],
    back_light: &'a mut [[u8; 4]],
    flags: Flags,
}

/// A piece of a lit batch that one thread lights: positions and normals, and
/// the streams to fill in for them, as in [`Lit`].
struct Job<'a> {
    vertices: (&'a [[f32; 3]], &'a [[f32; 3]]),
    light: &'a mut [[u8; 4]],
    shadows: &'a mut [[u8; 4]],
    back_light: &'a mut [[u8; 4]],
    flags: Flags,
}

/// How a lit batch takes its light.
#[derive(Debug, Clone, Copy)]
struct Flags {
    /// The sky fills in what the volumes leave, as it does for a probe-lit
    /// batch.
    sky: bool,
    /// Lit from behind: the probes' light off its back is baked as well.
    behind: bool,
}

/// Samples the probes, keeping the atlas blocks it decodes.
pub(super) struct Sampler<'a> {
    probes: &'a Probes,
    irradiance: Cache<[f32; 3]>,
    shadow: Cache<[u8; 4]>,
}

impl Sampler<'_> {
    /// The light at `point` on a surface facing `normal`, and whether the
    /// volumes wholly cover the point (`BlendLightProbeVolumes` of
    /// `lighting_lpv.slang`, without `PROBES_FROM_ENVMAPS`). Where they do
    /// not, the sky's ambient light fills in, unshadowed, if `sky`.
    #[cfg(test)]
    pub(super) fn sample(
        &mut self,
        point: [f32; 3],
        normal: [f32; 3],
        sky: bool,
    ) -> (Sample, bool) {
        let (sample, _, covered) = self.shadowed(point, normal, sky);
        (sample, covered)
    }

    /// [`Self::sample`] with the baked shadows of the four channels, one where
    /// shadowed.
    fn shadowed(
        &mut self,
        point: [f32; 3],
        normal: [f32; 3],
        sky: bool,
    ) -> (Sample, [f32; 4], bool) {
        let (mut sample, shadows, coverage) = self.blend(point, normal);
        if sky && coverage < COVERED {
            let sky = self.probes.ambient.at(normal);
            for (sum, sky) in sample.irradiance.iter_mut().zip(sky) {
                *sum += (1.0 - coverage) * sky;
            }
        }
        (sample, shadows, coverage >= COVERED)
    }

    /// The volumes' light and shadows at `point` on a surface facing
    /// `normal`, and how much of it they cover.
    fn blend(&mut self, point: [f32; 3], normal: [f32; 3]) -> (Sample, [f32; 4], f32) {
        let probes = self.probes;
        let mut irradiance = [0.0; 3];
        let mut shadowed = [0.0; 4];
        let mut coverage = 0.0;
        for volume in &probes.volumes {
            let Some((weight, local)) = volume.weight(point) else {
                continue;
            };
            let weight = weight * (1.0 - coverage);
            let (light, shadow) = self.volume(volume, local, normal);
            for (sum, light) in irradiance.iter_mut().zip(light) {
                *sum += weight * light;
            }
            for (sum, shadow) in shadowed.iter_mut().zip(shadow) {
                *sum += weight * shadow;
            }
            coverage += weight;
            if coverage > COVERED {
                break;
            }
        }
        let sample = Sample {
            irradiance,
            sun: 1.0 - probes.channel.map_or(0.0, |channel| shadowed[channel]),
        };
        (sample, shadowed, coverage)
    }

    /// The irradiance and the shadows of one volume at `local`.
    fn volume(
        &mut self,
        volume: &Volume,
        local: [f32; 3],
        normal: [f32; 3],
    ) -> ([f32; 3], [f32; 4]) {
        let probes = self.probes;
        // Atlas texel coordinates, held half a texel inside the volume so that
        // filtering never reaches a neighbour's probes.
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

        let atlas = &probes.irradiance[volume.irradiance];
        let face_depth = atlas.depth / 6;
        let mut irradiance = [0.0; 3];
        let mut shadowed = [0.0; 4];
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
                let value = self.irradiance.texel(volume.irradiance, address, || {
                    decode_bc6h_block(atlas.block(address.0))
                });
                let share = weight * toward * toward;
                for (sum, value) in irradiance.iter_mut().zip(value) {
                    *sum += share * value;
                }
            }
            if let Some(shadow) = volume.shadow {
                let atlas = &probes.shadows[shadow];
                let address = atlas.address(texel);
                let value = self.shadow.texel(shadow, address, || {
                    let mut texels = [0_u32; 16];
                    texture2ddecoder::decode_bc7_block(atlas.block(address.0), &mut texels);
                    // The words are BGRA.
                    texels.map(|word| {
                        let [b, g, r, a] = word.to_le_bytes();
                        [r, g, b, a]
                    })
                });
                for (sum, value) in shadowed.iter_mut().zip(value) {
                    *sum += weight * f32::from(value) / 255.0;
                }
            }
        }
        (irradiance, shadowed)
    }

    /// Light each vertex from the probes off its surface, and off its back as
    /// well when the light from behind is wanted, and say how many the volumes
    /// do not wholly cover. The share of the sun and the shadows of a vertex
    /// lit from both sides are the mean of the sides', as the game samples
    /// them on the surface itself; the back's irradiance goes in a stream of
    /// its own, with a zero share of the sun.
    fn light(&mut self, job: Job<'_>) -> u64 {
        let Job {
            vertices: (positions, normals),
            light,
            shadows,
            back_light,
            flags,
        } = job;
        let mut outside = 0;
        for (vertex, (position, &normal)) in positions.iter().zip(normals).enumerate() {
            let mut side = |normal: [f32; 3]| {
                let point = std::array::from_fn(|i| position[i] + PROBE_LIFT * normal[i]);
                self.shadowed(point, normal, flags.sky)
            };
            let (mut sample, mut shadowed, mut covered) = side(normal);
            if flags.behind {
                let (back, back_shadowed, back_covered) = side(normal.map(|axis| -axis));
                sample.sun = f32::midpoint(sample.sun, back.sun);
                for (mean, back) in shadowed.iter_mut().zip(back_shadowed) {
                    *mean = f32::midpoint(*mean, back);
                }
                covered &= back_covered;
                back_light[vertex] = encode(Sample {
                    irradiance: back.irradiance,
                    sun: 0.0,
                });
            }
            outside += u64::from(!covered);
            light[vertex] = encode(sample);
            if let Some(shadows) = shadows.get_mut(vertex) {
                *shadows = shadowed.map(unit_byte);
            }
        }
        outside
    }
}

/// The light byte quad of the scene format: `rgb` is the square root of the
/// irradiance over its range, `a` the share of the sun.
fn encode(sample: Sample) -> [u8; 4] {
    let [r, g, b] = sample
        .irradiance
        .map(|value| unit_byte((value.max(0.0) / LIGHT_RANGE).sqrt()));
    [r, g, b, unit_byte(sample.sun)]
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "clamped to the byte range first"
)]
fn unit_byte(unit: f32) -> u8 {
    (unit.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// What [`encode`] stored.
fn decode([r, g, b, a]: [u8; 4]) -> Sample {
    let unit = |byte: u8| f32::from(byte) / 255.0;
    Sample {
        irradiance: [r, g, b].map(|byte| unit(byte).powi(2) * LIGHT_RANGE),
        sun: unit(a),
    }
}

#[cfg(test)]
mod real_install;
#[cfg(test)]
mod tests;
