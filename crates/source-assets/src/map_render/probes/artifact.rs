//! Convert each occupied BC6H probe rectangle once. Its containing atlas can
//! have several unused slices and thousands of padding blocks.
use super::{Atlas, Cache, Probes, Volume, decode_bc6h_block};
use crate::{
    Result, SourceAssetError, VpkArchive,
    container::Section,
    map_light_probes::{FORMAT, MAX_VOLUMES, Manifest, ProbeVolume},
    map_render::{AssetSource, MapRenderReport, Packages, entities, lighting},
};

pub(crate) fn artifact_bytes(archives: &[&VpkArchive], map: &str) -> Result<Vec<u8>> {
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
    .encode()
}

impl Probes {
    pub(super) fn encode(&self) -> Result<Vec<u8>> {
        if self.volumes.len() > MAX_VOLUMES {
            return Err(FORMAT.invalid("volume count"));
        }
        let cell_count = |v: &Volume| v.size.into_iter().try_fold(1_usize, usize::checked_mul);
        let cells = self
            .volumes
            .iter()
            .try_fold(0_usize, |n, v| n.checked_add(cell_count(v)?))
            .filter(|&n| n <= FORMAT.limit / 24)
            .ok_or_else(|| FORMAT.invalid("irradiance exceeds budget"))?;
        let mut binary = Section::new(FORMAT, cells * 25, FORMAT.limit);
        let mut volumes = Vec::with_capacity(self.volumes.len());
        let mut faces = Cache::new();
        let mut shadows = Cache::new();
        for volume in &self.volumes {
            let irradiance = binary.bytes.len();
            let atlas = &self.irradiance[volume.irradiance];
            let mut sun = Vec::new();
            let shadow = volume.shadow.zip(self.channel);
            for z in 0..volume.size[2] {
                for y in 0..volume.size[1] {
                    for x in 0..volume.size[0] {
                        let at = [
                            volume.offset[0] + x,
                            volume.offset[1] + y,
                            volume.offset[2] + z,
                        ];
                        append_ambient_cube(
                            &mut binary.bytes,
                            &mut faces,
                            atlas,
                            volume.irradiance,
                            at,
                        );
                        if let Some((atlas, channel)) = shadow {
                            sun.push(255 - self.shadow_texel(&mut shadows, atlas, channel, at));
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
            volumes.push(ProbeVolume {
                origin: volume.origin,
                rows: volume.rows,
                scales: volume.scales,
                mins: volume.mins,
                maxs: volume.maxs,
                dimensions,
                irradiance,
                sun_dimensions,
                sun: binary.view(sun)?,
            });
        }
        FORMAT.seal(&Manifest { volumes }, binary.bytes, FORMAT.limit)
    }
}

/// Keep decoded HDR texels in the block cache. Each lookup supplies one of the
/// six faces for a cell and later rows revisit the same 4-by-4 block.
fn append_ambient_cube(
    bytes: &mut Vec<u8>,
    cache: &mut Cache<u32>,
    atlas: &Atlas,
    index: usize,
    at: [usize; 3],
) {
    for face in 0..6 {
        let address = atlas.address([at[0], at[1], at[2] + face * (atlas.depth / 6)]);
        let color = cache.texel(index, address, || {
            decode_bc6h_block(atlas.block(address.0)).map(rgb9e5)
        });
        bytes.extend_from_slice(&color.to_le_bytes());
    }
}

/// `GL_RGB9_E5`, one shared exponent and three unsigned nine-bit mantissas.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "nonnegative mantissas are rounded to at most nine bits"
)]
pub(in crate::map_render) fn rgb9e5(rgb: [f32; 3]) -> u32 {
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
