//! Whether a manifest can be drawn from its binary section: every view inside
//! it, every reference in range and of a kind its slot takes, and each batch lit
//! in exactly the way its material and the scene's lighting call for.
use super::{
    format::{
        Backdrop, Batch, Encoding, MAX_BATCH_VERTICES, Manifest, Material, Texture, invalid, view,
    },
    shading::{Blend, Slot},
};
use crate::Result;

/// Larger sky faces are never shipped.
const MAX_BACKDROP_EDGE: u32 = 512;

pub(super) fn check(manifest: &Manifest, binary: &[u8]) -> Result<()> {
    for texture in &manifest.textures {
        if texture.mips.is_empty() {
            return Err(invalid("texture without levels"));
        }
        for mip in &texture.mips {
            view(binary, mip.offset, mip.length)?;
        }
    }
    let lightmaps = lightmaps(manifest)?;
    for material in &manifest.materials {
        check_material(material, &manifest.textures, &lightmaps)?;
    }
    let lightmapped = !lightmaps.is_empty();
    for batch in &manifest.batches {
        check_batch(manifest, batch, binary, lightmapped)?;
    }
    if let Some(sky) = &manifest.sky {
        if sky.camera.scale <= 0.0 {
            return Err(invalid("sky camera scale"));
        }
        for batch in &sky.batches {
            check_batch(manifest, batch, binary, false)?;
        }
    }
    if let Some(backdrop) = &manifest.backdrop {
        check_backdrop(backdrop, binary)?;
    }
    Ok(())
}

fn texture(textures: &[Texture], index: usize) -> Result<&Texture> {
    textures
        .get(index)
        .ok_or_else(|| invalid("texture reference"))
}

/// The two lightmap textures, if there are any. They clamp where every material
/// texture repeats, so no material may share them.
fn lightmaps(manifest: &Manifest) -> Result<Vec<usize>> {
    let Some(lightmap) = &manifest.lighting.lightmap else {
        return Ok(Vec::new());
    };
    for (index, encodings) in [
        (lightmap.irradiance, &[Encoding::Bc6h][..]),
        (lightmap.shadow, &[Encoding::Bc4, Encoding::Bc7][..]),
    ] {
        let texture = texture(&manifest.textures, index)?;
        if !encodings.contains(&texture.encoding) || texture.mips.len() != 1 {
            return Err(invalid("lightmap texture"));
        }
    }
    Ok(vec![lightmap.irradiance, lightmap.shadow])
}

fn check_material(material: &Material, textures: &[Texture], lightmaps: &[usize]) -> Result<()> {
    let reference = |index: usize, accepts: fn(Encoding) -> bool| {
        if lightmaps.contains(&index) || !accepts(texture(textures, index)?.encoding) {
            return Err(invalid("texture of the wrong kind for its slot"));
        }
        Ok(index)
    };
    let slot = |&index: &usize, slot: Slot| match slot {
        Slot::Colour => reference(index, Encoding::is_colour),
        Slot::ColourOrMask => reference(index, |encoding| {
            encoding.is_colour() || encoding == Encoding::R8
        }),
    };
    if let Some(index) = material.texture {
        reference(index, Encoding::is_colour)?;
    }
    if let Some(index) = material.tint_mask {
        reference(index, |encoding| encoding == Encoding::R8)?;
    }
    if let Some(blend) = &material.blend {
        blend.try_map(slot)?;
        if let Blend::Height {
            layers, overlay, ..
        } = blend
        {
            // The shader is chosen by these, and layer 1 is the material's own.
            let sets_hold = layers
                .iter()
                .map(|layer| layer.params.uv_set)
                .chain(overlay.iter().map(|overlay| overlay.params.uv_set))
                .all(|set| set <= 2);
            if !(2..=3).contains(&layers.len())
                || !sets_hold
                || layers
                    .iter()
                    .any(|layer| layer.params.vertex_color_mode > 2)
                || material.texture != layers.first().map(|layer| layer.texture)
                || material.tint_mask.is_some()
            {
                return Err(invalid("height blend"));
            }
        }
    }
    if let Some(water) = &material.water {
        water.try_map(slot)?;
        if !(1..=4).contains(&water.params.iterations) || material.blend.is_some() {
            return Err(invalid("water"));
        }
    }
    if let Some(animation) = material.animation {
        let [columns, rows] = animation.grid;
        if animation.frames == 0
            || u64::from(animation.frames) > u64::from(columns) * u64::from(rows)
            || animation.frame_seconds <= 0.0
        {
            return Err(invalid("animation"));
        }
    }
    Ok(())
}

fn check_batch(manifest: &Manifest, batch: &Batch, binary: &[u8], lightmapped: bool) -> Result<()> {
    let material = manifest
        .materials
        .get(batch.material)
        .ok_or_else(|| invalid("material reference"))?;
    let vertices = batch.vertex_count;
    if !(1..=MAX_BATCH_VERTICES).contains(&vertices)
        || batch.index_count == 0
        || !batch.index_count.is_multiple_of(3)
        || batch.index_count > binary.len() / 2
    {
        return Err(invalid("batch counts"));
    }
    view(binary, batch.positions, vertices * 6)?;
    view(binary, batch.uvs, vertices * 4)?;
    if let Some(uvs2) = &batch.uvs2 {
        view(binary, uvs2.offset, vertices * 4)?;
    }
    for stream in [
        batch.tints,
        batch.paint,
        batch.colors,
        batch.lightmap_uvs,
        batch.light,
    ]
    .into_iter()
    .flatten()
    {
        view(binary, stream, vertices * 4)?;
    }
    // A lit batch has probe light, and lightmap coordinates only when the
    // scene has a lightmap; an unlit one neither.
    if batch.light.is_some() == material.unlit
        || (batch.lightmap_uvs.is_some() && (material.unlit || !lightmapped))
    {
        return Err(invalid("batch light"));
    }
    let indices = view(binary, batch.indices, batch.index_count * 2)?;
    if indices
        .as_chunks::<2>()
        .0
        .iter()
        .any(|&index| usize::from(u16::from_le_bytes(index)) >= vertices)
    {
        return Err(invalid("index outside its batch"));
    }
    Ok(())
}

fn check_backdrop(backdrop: &Backdrop, binary: &[u8]) -> Result<()> {
    if !(1..=MAX_BACKDROP_EDGE).contains(&backdrop.size) || backdrop.mips.is_empty() {
        return Err(invalid("backdrop size"));
    }
    for (level, mip) in (0_u32..).zip(&backdrop.mips) {
        let edge = backdrop.size.checked_shr(level).unwrap_or(0) as usize;
        // Six faces of 16-byte blocks.
        let length = 6 * edge.div_ceil(4).pow(2) * 16;
        if edge == 0 || mip.length != length {
            return Err(invalid("backdrop level"));
        }
        view(binary, mip.offset, mip.length)?;
    }
    Ok(())
}
