use super::{
    AssetSource,
    baked_texture::{BakedTexture, Shape},
    compiled, items, unusable,
};
use crate::{
    Kv3Value, Result, SourceAssetError, VtexBlockFormat, VtexBlocks,
    map_scene::{Encoding, Lightmap, LightmapImage},
};

/// Larger lightmap levels are not shipped.
pub(super) const MAX_LIGHTMAP_EDGE: u32 = 4096;
/// The only lightmap layout that is read: version, then game version.
const LIGHTMAP_VERSION: (i64, i64) = (8, 2);

/// The sun-only projection used by the current scene format.
/// The world's irradiance and native per-light shadow channels.
pub(super) fn lightmap(
    source: &mut impl AssetSource,
    world: &Kv3Value,
    channel: Option<usize>,
) -> Result<Lightmap<LightmapImage>> {
    let info = world.field("m_worldLightingInfo")?;
    let version = (
        info.field("m_nLightmapVersionNumber")?.integer()?,
        info.field("m_nLightmapGameVersionNumber")?.integer()?,
    );
    if version != LIGHTMAP_VERSION {
        return Err(unusable(format!(
            "lightmap version {}.{} is not read",
            version.0, version.1
        )));
    }
    let names = items(info, "m_lightMaps")?;
    let irradiance = lightmap_texture(source, names, "irradiance.vtex")?;
    if irradiance.format != VtexBlockFormat::Bc6h {
        return Err(unusable("irradiance lightmap is not BC6H"));
    }
    let direct_shadows = read_direct_shadow_atlas(lightmap_texture(
        source,
        names,
        "direct_light_shadows.vtex",
    )?)?;
    let (shadow, shadow_mask) = shadows(direct_shadows, channel)?;
    let uv_scale = info.field("m_vLightmapUvScale")?.vector::<2>()?;
    Ok(Lightmap {
        irradiance: image(Encoding::Bc6h, irradiance),
        directional: None,
        shadow,
        shadow_mask,
        uv_scale: uv_scale.map(|scale| if scale > 0.0 { scale } else { 1.0 }),
    })
}

fn lightmap_texture(
    source: &mut impl AssetSource,
    names: &[Kv3Value],
    file: &str,
) -> Result<VtexBlocks> {
    let name = names
        .iter()
        .filter_map(|name| name.string().ok())
        .find(|name| name.rsplit(['/', '\\']).next() == Some(file))
        .ok_or_else(|| unusable(format!("the world names no {file}")))?
        .replace('\\', "/");
    source
        .lightmap(&name, MAX_LIGHTMAP_EDGE)?
        .ok_or_else(|| SourceAssetError::EntryNotFound(format!("{name}_c")))
}

/// The scene-resolution mip, in native compressed blocks. The channel order
/// stays R for BC4, RG for BC5, and RGBA for BC7. Each channel stores occlusion.
pub(super) fn read_direct_shadow_atlas(blocks: VtexBlocks) -> Result<VtexBlocks> {
    if blocks.format == VtexBlockFormat::Bc6h {
        return Err(unusable("shadow lightmap holds colour"));
    }
    Ok(blocks)
}

pub(super) fn directional(
    source: &mut impl AssetSource,
    world: &Kv3Value,
    irradiance: &crate::VtexMip,
) -> Result<Option<LightmapImage>> {
    let maps = items(world.field("m_worldLightingInfo")?, "m_lightMaps")?;
    let Some(name) = maps
        .iter()
        .filter_map(|name| name.string().ok())
        .find(|name| name.rsplit(['/', '\\']).next() == Some("directional_irradiance.vtex"))
    else {
        return Ok(None);
    };
    let bytes = compiled(source, &name.replace('\\', "/"))?;
    let texture = BakedTexture::read(&bytes, Shape::Directional)?;
    let level = (0..texture.levels)
        .find(|&level| {
            u32::from((texture.width >> level).max(1)) == irradiance.width
                && u32::from((texture.height >> level).max(1)) == irradiance.height
        })
        .ok_or_else(|| unusable("directional and irradiance lightmap atlas dimensions differ"))?;
    Ok(Some(LightmapImage {
        encoding: Encoding::Bc1,
        level: crate::VtexMip {
            width: irradiance.width,
            height: irradiance.height,
            data: texture.level(level)?,
        },
    }))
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

/// Keep the native occlusion atlas and select the sun's authored component.
fn shadows(blocks: VtexBlocks, channel: Option<usize>) -> Result<(LightmapImage, [f32; 4])> {
    let (encoding, stored) = match blocks.format {
        VtexBlockFormat::Bc4 => (Encoding::Bc4, 1),
        VtexBlockFormat::Bc5 => (Encoding::Bc5, 2),
        VtexBlockFormat::Bc7 => (Encoding::Bc7, 4),
        VtexBlockFormat::Bc6h => return Err(unusable("shadow lightmap holds colour")),
    };
    let mut mask = [0.0; 4];
    if let Some(channel) = channel {
        if channel >= stored {
            return Err(unusable(format!(
                "shadow lightmap lacks the sun's channel {channel}"
            )));
        }
        mask[channel] = 1.0;
    }
    Ok((image(encoding, blocks), mask))
}
