//! The light probe volumes of a map, sampled once per vertex of every lit
//! surface. Surfaces without a lightmap take their light from them; lightmapped
//! ones fall back on their irradiance where the baker left the lightmap unlit
//! ([`lightmap::unbaked`]). A lightmap that the scene does not ship, as the 3D
//! skybox's, is sampled per vertex the same way.
//!
//! Follows `ValveResourceFormat` `SceneLightingVolume.cs`, `SceneLightProbe.cs`,
//! `Scene.cs` and `lighting_lpv.slang`, revision
//! de4b5fd2bcd5897e56ac887f71e3ea8333281d86 (MIT).
//! See ../../licenses/ValveResourceFormat-MIT.txt.
use std::collections::BTreeMap;

#[cfg(test)]
use super::BatchLight;
use super::{AssetSource, LightingFallback, LightingReport, entities::Entity, lighting::unusable};
#[cfg(test)]
use crate::bc6h::decode_bc6h_block;
use crate::{Result, VtexBlockFormat};

mod atlas;
mod lightmap;
mod sampling;
mod volume;

use atlas::{Atlas, Cache};
pub(super) use lightmap::LightmapSampler;
#[cfg(test)]
use lightmap::{BAKED_FROM, UNBAKED_BELOW, unbaked};
use volume::{Volume, dot};

/// What lights a surface when there is no probe volume.
const UNPROBED_IRRADIANCE: f32 = 0.5;
/// Probes are sampled this far off the surface, so that a wall does not take
/// the light from inside itself.
const PROBE_LIFT: f32 = 2.0;
const ACTOR_GRID_STEP: f32 = 96.0;
const DIAGONAL: f32 = 0.577_350_26;
/// The stored actor-grid irradiance byte `b` means `(b / 255)^2` times this
/// (`NativeActorLightingGrid`, decoded with the same range by the renderer).
const LIGHT_RANGE: f32 = 4.0;
/// The stored vertex-light irradiance byte `b` means `(b / 255)^2` times this.
/// Real CS2 probe peaks reach 18.7-23.6 (Nuke/Train/Dust2/Inferno), so the
/// per-vertex light keeps a wider range than the actor grid.
const VERTEX_LIGHT_RANGE: f32 = 25.0;
/// Most bytes of probe atlases a world keeps unpacked. The largest shipped one,
/// `de_cache`, keeps 157 MiB; a small package can name any number of large ones.
const ATLAS_BUDGET: usize = 512 * 1024 * 1024;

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

/// The vertex-light byte quad of the scene format: `rgb` is the square root of
/// the irradiance over [`VERTEX_LIGHT_RANGE`], `a` the share of the sun.
fn encode(sample: Sample) -> [u8; 4] {
    encode_in(sample, VERTEX_LIGHT_RANGE)
}

/// The actor-grid byte quad: as [`encode`], over [`LIGHT_RANGE`].
fn encode_grid(sample: Sample) -> [u8; 4] {
    encode_in(sample, LIGHT_RANGE)
}

fn encode_in(sample: Sample, range: f32) -> [u8; 4] {
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped to the byte range first"
    )]
    let byte = |unit: f32| (unit.clamp(0.0, 1.0) * 255.0).round() as u8;
    let [r, g, b] = sample
        .irradiance
        .map(|value| byte((value.max(0.0) / range).sqrt()));
    [r, g, b, byte(sample.sun)]
}

/// What [`encode`] stored.
fn decode([r, g, b, a]: [u8; 4]) -> Sample {
    let unit = |byte: u8| f32::from(byte) / 255.0;
    Sample {
        irradiance: [r, g, b].map(|byte| unit(byte).powi(2) * VERTEX_LIGHT_RANGE),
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
