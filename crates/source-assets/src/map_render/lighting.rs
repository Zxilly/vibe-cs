//! The lighting of a map: its sun, the sky's ambient light, the lights shaded
//! at run time ([`lights`]) and its two lightmap textures, with the post
//! processing [`post`](super::post) reads. [`probes`](super::probes) lights
//! whatever has no lightmap.
//!
//! Follows `ValveResourceFormat` `World.cs`, `WorldLightingInfo.cs` and
//! `SceneLight.cs`, revision de4b5fd2bcd5897e56ac887f71e3ea8333281d86 (MIT).
//! See ../../licenses/ValveResourceFormat-MIT.txt.
//!
//! Fog ([`fog`](super::fog)) and the environment maps water reflects
//! ([`envmap`](super::envmap)) are read apart. Not applied: directional
//! lightmaps.
use std::collections::BTreeMap;

use super::{
    AssetSource, entities::Entity, invalid, items, post, probes::Probes, transform::basis,
};
use crate::{
    Kv3Value, Result, SourceAssetError, VtexBlockFormat, VtexBlocks,
    map_scene::{ColorLut, Encoding, Lighting, Lightmap, LightmapImage, Post},
    material::srgb_to_linear,
};

/// Larger lightmap levels are not shipped.
const MAX_LIGHTMAP_EDGE: u32 = 4096;
/// The only lightmap layout that is read: version, then game version.
const LIGHTMAP_VERSION: (i64, i64) = (8, 2);

/// A map's lighting, how it is shown and the probes to bake the rest of its
/// light from.
pub(super) struct MapLight {
    pub(super) lighting: Lighting<LightmapImage>,
    pub(super) post: Post<ColorLut>,
    pub(super) probes: Probes,
}

/// How the vertices were lit, and what stood in for missing lighting data.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct LightingReport {
    pub lightmapped_vertices: u64,
    pub probe_lit_vertices: u64,
    pub unlit_vertices: u64,
    pub probe_volumes: usize,
    /// Volumes left out because their box or atlas cannot be read.
    pub unread_probe_volumes: usize,
    /// Lit vertices that the volumes do not wholly cover, every one of them
    /// in a map without volumes. The sky's ambient light fills in the rest of
    /// a probe-lit vertex's light; a lightmapped one keeps its lightmap there.
    pub uncovered_probe_vertices: u64,
    /// Lit draws whose light the baker left in a vertex stream.
    pub vertex_lit_draws: usize,
    /// Lit draws whose flags say their light is in a vertex stream, lit from
    /// it or not.
    pub flagged_vertex_light_draws: usize,
    /// Of those, the ones that are not lightmapped but bind no stream that
    /// can be read. The probes light them.
    pub unread_vertex_light_draws: usize,
    /// Lights shaded at run time, and how many of them have baked shadows.
    pub lights: usize,
    pub shadowed_lights: usize,
    /// Lights past the most a scene draws, or whose keys make no light.
    pub lights_left_out: usize,
    /// Lit draws that say they are lightmapped but bind no lightmap coordinates
    /// that can be read. The probes light them.
    pub draws_without_lightmap_uv: usize,
    /// What could not be had from the map, and why.
    pub fallbacks: BTreeMap<LightingFallback, String>,
}

/// A part of a map's lighting and what is drawn when it cannot be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum LightingFallback {
    /// An entity lump cannot be read, and what it holds is missing: its sun,
    /// post processing volume, light probes, entity models or skies.
    Entities,
    /// No sun, and no sky ambient light.
    Sun,
    /// The default filmic tone curve, at the master volume's exposure if there
    /// is one. Without the volume's post processing there is no bloom,
    /// vignette or colour correction either.
    Tonemap,
    /// No bloom, where the volume's cannot be read.
    Bloom,
    /// No colour correction, where the volume's table cannot be read.
    ColorCorrection,
    /// No vignette, where the volume's cannot be read.
    Vignette,
    /// Every lit vertex takes its light from the probes.
    Lightmap,
    /// Volumes that cannot be read are left out. With none at all, the sky's
    /// ambient light and the full sun.
    Probes,
}

/// Read the lighting of a map. A 3D skybox without a sun of its own borrows
/// `donor`, the map's, unshadowed; `lit`: the lights shaded at run time are
/// drawn, which they are only in the map itself. What is missing or
/// unreadable is noted in `report` and stood in for; only a package fault
/// fails.
pub(super) fn load(
    source: &mut impl AssetSource,
    world: &Kv3Value,
    entities: &[Entity],
    donor: Option<&Sun>,
    lit: bool,
    report: &mut LightingReport,
) -> Result<MapLight> {
    let (lights, left_out) = if lit {
        lights::read(entities)
    } else {
        (Vec::new(), 0)
    };
    report.lights = lights.len();
    report.shadowed_lights = lights
        .iter()
        .filter(|light| light.channel.is_some())
        .count();
    report.lights_left_out = left_out;
    let fallbacks = &mut report.fallbacks;
    // `WorldLightingInfo.BorrowSun`: the skybox's lightmaps have no sun baked in.
    let sun = sun(entities).or_else(|| {
        donor.map(|donor| Sun {
            channel: None,
            ..donor.clone()
        })
    });
    if sun.is_none() {
        fallbacks.insert(
            LightingFallback::Sun,
            "no usable light_environment".to_owned(),
        );
    }
    let channel = sun.as_ref().and_then(|sun| sun.channel);

    let post = post::post(source, entities, fallbacks)?;

    let lightmap = recover(
        lightmap(source, world, channel, report.shadowed_lights > 0),
        LightingFallback::Lightmap,
        fallbacks,
    )?;

    let ambient = sun.as_ref().map(|sun| sun.ambient).unwrap_or_default();
    let probes = Probes::load(source, entities, channel, ambient, report)?;

    let mut lighting = Lighting {
        lightmap,
        lights,
        ..Lighting::default()
    };
    if let Some(sun) = sun {
        lighting.sun_direction = sun.direction;
        lighting.sun_color = sun.color;
    }
    Ok(MapLight {
        lighting,
        post,
        probes,
    })
}

/// `None`, with the reason noted, for anything but a package fault.
pub(super) fn recover<T>(
    result: Result<T>,
    what: LightingFallback,
    fallbacks: &mut BTreeMap<LightingFallback, String>,
) -> Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.is_package_fault() => Err(error),
        Err(error) => {
            fallbacks.insert(what, error.to_string());
            Ok(None)
        }
    }
}

/// The map's `light_environment`.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Sun {
    /// Unit, toward the sun.
    direction: [f32; 3],
    /// Linear with the brightness applied; zero when the light is disabled.
    color: [f32; 3],
    /// The channel of the shadow textures that holds the sun's shadows.
    channel: Option<usize>,
    pub(super) ambient: Ambient,
}

/// The light of the sky and of the ground it bounces from, where no probe
/// volume reaches: `vertical * normal.z + constant`. It varies only with height.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Ambient {
    pub(super) vertical: [f32; 3],
    pub(super) constant: [f32; 3],
}

impl Ambient {
    /// The irradiance a surface facing `normal` receives.
    pub(super) fn at(&self, normal: [f32; 3]) -> [f32; 3] {
        std::array::from_fn(|i| self.vertical[i] * normal[2] + self.constant[i])
    }
}

/// The first `light_environment`. A disabled one still stands, with its
/// direction and shadow channel, at zero brightness, as `LightEntity.cs` turns
/// it off.
pub(super) fn sun(entities: &[Entity]) -> Option<Sun> {
    let light = entities
        .iter()
        .find(|entity| entity.class() == "light_environment")?;
    let direction = basis(light.vector("angles")?)[0].map(|axis| -axis);
    let enabled = !light.has("enabled") || light.flag("enabled");
    #[allow(
        clippy::cast_possible_truncation,
        reason = "a light's brightness is authored in single precision"
    )]
    let brightness = if enabled {
        (light.number("brightness").unwrap_or(1.0) * light.number("brightnessscale").unwrap_or(1.0))
            as f32
    } else {
        0.0
    };
    let color = light
        .vector::<3>("color")?
        .map(|byte| srgb_to_linear((byte / 255.0).max(0.0)) * brightness);
    let channel = light
        .number("bakedshadowindex")
        .or_else(|| light.number("bakelightindex"));
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "checked to be one of four channels"
    )]
    let channel = channel
        .filter(|channel| (0.0..4.0).contains(channel))
        .map(|channel| channel as usize);
    let ambient = ambient(light, direction, color);
    // Numbers that can each be held can still multiply out of range.
    let finite = |values: &[f32; 3]| values.iter().all(|value| value.is_finite());
    (finite(&color) && finite(&ambient.vertical) && finite(&ambient.constant)).then_some(Sun {
        direction,
        color,
        channel,
        ambient,
    })
}

/// `WorldLightingInfo.UpdateAmbientLighting` for a `light_environment`: CS2
/// takes the branch that blends the sky by the bounce colour's alpha, unless the
/// light says whether its lower hemisphere is black.
fn ambient(light: &Entity, direction: [f32; 3], sun: [f32; 3]) -> Ambient {
    // A colour key: white when absent, black when unreadable, as `EntityLump.cs`
    // reads it.
    let color = |key: &str| -> [f32; 3] {
        if !light.has(key) {
            return [1.0; 3];
        }
        light.vector::<3>(key).map_or([0.0; 3], |bytes| {
            bytes.map(|byte| srgb_to_linear(byte.clamp(0.0, 255.0) / 255.0))
        })
    };
    #[allow(
        clippy::cast_possible_truncation,
        reason = "a light's intensity is authored in single precision"
    )]
    let intensity = light.number("skyintensity").unwrap_or(1.0) as f32;
    let sky = color("skycolor").map(|part| part * intensity);
    let bounce = color("skyambientbounce");
    let alpha = light
        .vector::<4>("skyambientbounce")
        .map_or(1.0, |bytes| bytes[3].clamp(0.0, 255.0) / 255.0);
    // Negative while the sun is above the horizon.
    let sun_down = -direction[2];
    let sun_bounce: [f32; 3] = std::array::from_fn(|i| sun[i] * bounce[i] * 0.5);

    let mut ambient = Ambient::default();
    for i in 0..3 {
        let (vertical, constant) = if light.has("lower_hemisphere_is_black") {
            let black = light.flag("lower_hemisphere_is_black");
            // A black lower hemisphere halves the sky and moves it all above.
            let half = if black { sky[i] * 0.5 } else { sky[i] };
            let upper = if black { half } else { 0.0 };
            let sky_bounce = half * bounce[i] * 0.5;
            (
                upper - sky_bounce + sun_bounce[i] * sun_down,
                half + sky_bounce + sun_bounce[i] * sun_down.abs(),
            )
        } else {
            let half_bounce = 0.5 * alpha;
            let sky_bounce = sky[i] * bounce[i] * half_bounce;
            let bounced_sun = sun_bounce[i] * alpha;
            (
                sky[i] * half_bounce - sky_bounce + bounced_sun * sun_down,
                sky[i] * (1.0 - half_bounce) + sky_bounce + bounced_sun * sun_down.abs(),
            )
        };
        ambient.vertical[i] = vertical;
        ambient.constant[i] = constant;
    }
    ambient
}

/// The world's irradiance and shadow lightmaps, their blocks as stored. The
/// shadows ship as stored when a drawn light has some (`all`); otherwise only
/// the sun's channel ships.
fn lightmap(
    source: &mut impl AssetSource,
    world: &Kv3Value,
    channel: Option<usize>,
    all: bool,
) -> Result<Lightmap<LightmapImage>> {
    let info = world.field("m_worldLightingInfo")?;
    let version = (
        info.field("m_nLightmapVersionNumber")?.integer()?,
        info.field("m_nLightmapGameVersionNumber")?.integer()?,
    );
    if version != LIGHTMAP_VERSION {
        return Err(invalid(format!(
            "lightmap version {}.{} is not read",
            version.0, version.1
        )));
    }
    let names = items(info, "m_lightMaps")?;
    let mut read = |file: &str| -> Result<VtexBlocks> {
        let name = names
            .iter()
            .filter_map(|name| name.string().ok())
            .find(|name| name.rsplit(['/', '\\']).next() == Some(file))
            .ok_or_else(|| invalid(format!("the world names no {file}")))?;
        let name = name.replace('\\', "/");
        source
            .lightmap(&name, MAX_LIGHTMAP_EDGE)?
            .ok_or_else(|| SourceAssetError::EntryNotFound(format!("{name}_c")))
    };
    let irradiance = read("irradiance.vtex")?;
    if irradiance.format != VtexBlockFormat::Bc6h {
        return Err(invalid("irradiance lightmap is not BC6H"));
    }
    // A sun without baked shadows is never shadowed: one block of zeros.
    let (shadow, sun_channel) = match (all, channel) {
        (true, _) => stored(read("direct_light_shadows.vtex")?, channel)?,
        (false, Some(channel)) => (
            shadows(read("direct_light_shadows.vtex")?, channel)?,
            Some(0),
        ),
        (false, None) => (
            LightmapImage {
                encoding: Encoding::Bc4,
                level: crate::VtexMip {
                    width: 4,
                    height: 4,
                    data: vec![0; 8],
                },
            },
            None,
        ),
    };
    let uv_scale = info.field("m_vLightmapUvScale")?.vector::<2>()?;
    Ok(Lightmap {
        irradiance: image(Encoding::Bc6h, irradiance),
        shadow,
        sun_channel,
        // As `World.cs` reads it, a component that is not positive means one.
        uv_scale: uv_scale.map(|scale| if scale > 0.0 { scale } else { 1.0 }),
    })
}

fn image(encoding: Encoding, blocks: VtexBlocks) -> LightmapImage {
    LightmapImage {
        encoding,
        level: crate::VtexMip {
            width: blocks.width,
            height: blocks.height,
            data: blocks.data,
        },
    }
}

/// The shadow texture as stored, with the sun's channel in it.
fn stored(blocks: VtexBlocks, sun: Option<usize>) -> Result<(LightmapImage, Option<u8>)> {
    let (encoding, channels) = match blocks.format {
        VtexBlockFormat::Bc4 => (Encoding::Bc4, 1),
        VtexBlockFormat::Bc5 => (Encoding::Bc5, 2),
        VtexBlockFormat::Bc7 => (Encoding::Bc7, 4),
        VtexBlockFormat::Bc6h => return Err(invalid("shadow lightmap holds colour")),
    };
    if sun.is_some_and(|sun| sun >= channels) {
        return Err(invalid(format!(
            "shadow lightmap lacks the sun's channel {sun:?}"
        )));
    }
    #[allow(clippy::cast_possible_truncation, reason = "one of four channels")]
    Ok((image(encoding, blocks), sun.map(|sun| sun as u8)))
}

/// The sun's shadows, `channel` of the shadow texture. Only that channel is
/// ever read, so it ships alone: the sun's half of each two-channel block,
/// which is a one-channel block as it is, or the sun's channel of a
/// four-channel one, encoded again.
fn shadows(mut blocks: VtexBlocks, sun: usize) -> Result<LightmapImage> {
    let stored = match blocks.format {
        VtexBlockFormat::Bc4 => 1,
        VtexBlockFormat::Bc5 => 2,
        VtexBlockFormat::Bc7 => 4,
        VtexBlockFormat::Bc6h => return Err(invalid("shadow lightmap holds colour")),
    };
    if sun >= stored {
        return Err(invalid(format!(
            "shadow lightmap lacks the sun's channel {sun}"
        )));
    }
    match blocks.format {
        VtexBlockFormat::Bc5 => {
            blocks.data = blocks
                .data
                .as_chunks::<16>()
                .0
                .iter()
                .flat_map(|block| block[sun * 8..sun * 8 + 8].iter().copied())
                .collect();
        }
        VtexBlockFormat::Bc7 => {
            // The decoded words are BGRA.
            let byte = [2, 1, 0, 3][sun];
            let transcode = |blocks: &[[u8; 16]]| -> Vec<u8> {
                blocks
                    .iter()
                    .flat_map(|block| {
                        let mut words = [0_u32; 16];
                        texture2ddecoder::decode_bc7_block(block, &mut words);
                        encode_bc4_block(words.map(|word| word.to_le_bytes()[byte]))
                    })
                    .collect()
            };
            // A million blocks at 4096 texels a side: every thread takes a part.
            let all = blocks.data.as_chunks::<16>().0;
            let threads = std::thread::available_parallelism().map_or(1, std::num::NonZero::get);
            let parts = std::thread::scope(|scope| {
                all.chunks(all.len().div_ceil(threads).max(1))
                    .map(|part| scope.spawn(move || transcode(part)))
                    .collect::<Vec<_>>()
                    .into_iter()
                    .map(|part| part.join().expect("a shadow transcode thread panicked"))
                    .collect::<Vec<_>>()
            });
            blocks.data = parts.concat();
        }
        VtexBlockFormat::Bc4 | VtexBlockFormat::Bc6h => {}
    }
    Ok(image(Encoding::Bc4, blocks))
}

/// One BC4 block of 16 values, row by row: its two endpoints are the largest
/// and the smallest value, with the six levels between, and each value takes
/// the nearest level. That is off by at most a fourteenth of the block's range.
fn encode_bc4_block(values: [u8; 16]) -> [u8; 8] {
    let high = values.into_iter().max().unwrap_or(0);
    let low = values.into_iter().min().unwrap_or(0);
    let mut bits = 0_u64;
    if high > low {
        let span = f32::from(high - low);
        for (texel, value) in values.into_iter().enumerate() {
            // Level k of the eight lies k sevenths of the way from high to low,
            // and is stored as index 0 or 1 for the endpoints, k + 1 between.
            #[allow(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "a level from 0 to 7"
            )]
            let level = ((f32::from(high - value) / span * 7.0).round() as u64).min(7);
            let index = match level {
                0 => 0,
                7 => 1,
                between => between + 1,
            };
            bits |= index << (3 * texel);
        }
    }
    let mut block = [0; 8];
    block[0] = high;
    block[1] = low;
    block[2..].copy_from_slice(&bits.to_le_bytes()[..6]);
    block
}

mod lights;
#[cfg(test)]
pub(super) mod tests;
