//! Whether a manifest can be drawn from its binary section: every view inside
//! it, every reference in range and of a kind its slot takes, and each batch lit
//! in exactly the way its material and the scene's lighting call for.
use super::{
    cluster::MAX_SECTIONS,
    format::{
        Alpha, Backdrop, Batch, Encoding, MAX_BATCH_VERTICES, Manifest, Material, Texture, invalid,
        view,
    },
    shading::{ACTOR_GRID_MAX_CELLS, ACTOR_GRID_MAX_EDGE, Blend, Slot},
};
use crate::Result;

/// Larger sky faces are never shipped.
const MAX_BACKDROP_EDGE: u32 = 512;

pub(super) fn check(manifest: &Manifest, binary: &[u8]) -> Result<()> {
    if manifest
        .lighting
        .bloom
        .as_ref()
        .is_some_and(|bloom| !bloom.valid())
    {
        return Err(invalid("invalid lighting bloom"));
    }
    if let Some(lut) = &manifest.lighting.color_correction {
        let length = super::lut_bytes(lut.size)
            .filter(|&length| length > 0)
            .ok_or_else(|| invalid("invalid color correction volume size"))?;
        view(binary, lut.data, length)?;
    }
    for texture in &manifest.textures {
        if texture.encoding == Encoding::Bc5 {
            return Err(invalid("unsupported map texture encoding"));
        }
        if texture.mips.is_empty() {
            return Err(invalid("texture without levels"));
        }
        for mip in &texture.mips {
            view(binary, mip.offset, mip.length)?;
        }
    }
    if let Some(probes) = &manifest.actor_lighting {
        let cells = probes
            .dimensions
            .into_iter()
            .try_fold(1_u32, u32::checked_mul);
        let Some(cells) = cells.filter(|cells| (1..=ACTOR_GRID_MAX_CELLS).contains(cells)) else {
            return Err(invalid("actor light grid size"));
        };
        if probes
            .dimensions
            .into_iter()
            .any(|size| size > ACTOR_GRID_MAX_EDGE)
            || !probes.step.is_finite()
            || probes.step <= 0.0
            || probes.origin.iter().any(|value| !value.is_finite())
        {
            return Err(invalid("actor light grid coordinates"));
        }
        view(binary, probes.data, cells as usize * 4)?;
    }
    check_sun_probes(&manifest.sun_probes, binary)?;
    let lightmaps = lightmaps(manifest)?;
    for material in &manifest.materials {
        check_material(material, &manifest.textures, &lightmaps)?;
    }
    let lightmapped = !lightmaps.is_empty();
    for batch in &manifest.batches {
        check_batch(manifest, batch, binary, lightmapped, true)?;
    }
    if let Some(sky) = &manifest.sky {
        if sky.camera.scale <= 0.0 {
            return Err(invalid("sky camera scale"));
        }
        for batch in &sky.batches {
            check_batch(manifest, batch, binary, false, false)?;
        }
    }
    if let Some(backdrop) = &manifest.backdrop {
        check_backdrop(backdrop, binary)?;
    }
    Ok(())
}

fn check_sun_probes(probes: &[super::SunProbe<usize>], binary: &[u8]) -> Result<()> {
    if probes.len() > super::SUN_PROBE_MAX_VOLUMES {
        return Err(invalid("sun probe count"));
    }
    let mut remaining = super::SUN_PROBE_MAX_BYTES;
    for probe in probes {
        if probe
            .origin
            .iter()
            .chain(probe.rows.iter().flatten())
            .chain(&probe.mins)
            .chain(&probe.maxs)
            .chain(&probe.scales)
            .any(|v| !v.is_finite())
            || (0..3).any(|i| probe.scales[i] == 0.0 || probe.maxs[i] <= probe.mins[i])
        {
            return Err(invalid("sun probe coordinates"));
        }
        if probe
            .dimensions
            .into_iter()
            .any(|axis| axis == 0 || axis > u32::from(u16::MAX))
        {
            return Err(invalid("sun probe dimensions"));
        }
        let cells = probe
            .dimensions
            .into_iter()
            .try_fold(1_usize, |n, d| n.checked_mul(d as usize))
            .filter(|n| *n <= remaining)
            .ok_or_else(|| invalid("sun probe dimensions"))?;
        view(binary, probe.data, cells)?;
        remaining -= cells;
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
    if !material.surface_layers.is_empty() {
        let count = match &material.blend {
            Some(Blend::Height { layers, .. }) => layers.len(),
            Some(Blend::Mask { .. }) => 2,
            _ => 1,
        };
        if material.unlit
            || material.water.is_some()
            || material.surface_layers.len() != count
            || !material
                .surface_layers
                .iter()
                .any(|layer| layer.normal_roughness.is_some() || layer.occlusion.is_some())
        {
            return Err(invalid("surface material layers"));
        }
        for layer in &material.surface_layers {
            if layer.normal_uv_set > 2
                || layer.occlusion_uv_set > 2
                || !layer
                    .normal_uv
                    .iter()
                    .chain(&layer.occlusion_uv)
                    .all(|x| x.is_finite())
            {
                return Err(invalid("surface material texture coordinates"));
            }
            if let Some(index) = layer.normal_roughness {
                reference(index, Encoding::is_colour)?;
            }
            if let Some(index) = layer.occlusion {
                reference(index, |encoding| {
                    encoding.is_colour() || encoding == Encoding::R8
                })?;
                if textures[index].encoding == Encoding::R8
                    && layer.occlusion_channel != super::OcclusionChannel::R
                {
                    return Err(invalid("single channel material occlusion"));
                }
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

fn check_batch(
    manifest: &Manifest,
    batch: &Batch,
    binary: &[u8],
    lightmapped: bool,
    world: bool,
) -> Result<()> {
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
    let positions = view(binary, batch.positions, vertices * 6)?
        .as_chunks::<6>()
        .0;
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
    let indices = view(binary, batch.indices, batch.index_count * 2)?
        .as_chunks::<2>()
        .0;
    if batch.sections.is_empty() {
        if indices
            .iter()
            .any(|&index| usize::from(u16::from_le_bytes(index)) >= vertices)
        {
            return Err(invalid("index outside its batch"));
        }
        return Ok(());
    }
    if !world
        || batch.overlay
        || material.water.is_some()
        || !matches!(material.alpha, Alpha::Opaque | Alpha::Cutout)
        || !(2..=MAX_SECTIONS).contains(&batch.sections.len())
    {
        return Err(invalid("batch sections"));
    }
    check_sections(batch, positions, indices)
}

fn check_sections(batch: &Batch, positions: &[[u8; 6]], mut indices: &[[u8; 2]]) -> Result<()> {
    for section in &batch.sections {
        if section.index_count == 0
            || !section.index_count.is_multiple_of(3)
            || (0..3).any(|axis| section.min[axis] > section.max[axis])
        {
            return Err(invalid("section range or bounds"));
        }
        let Some((section_indices, rest)) = indices.split_at_checked(section.index_count) else {
            return Err(invalid("section coverage"));
        };
        indices = rest;
        for &index in section_indices {
            let Some(bytes) = positions.get(usize::from(u16::from_le_bytes(index))) else {
                return Err(invalid("index outside its batch"));
            };
            let outside = (0..3).any(|axis| {
                let value = u16::from_le_bytes([bytes[axis * 2], bytes[axis * 2 + 1]]);
                value < section.min[axis] || value > section.max[axis]
            });
            if outside {
                return Err(invalid("section bounds do not contain indexed vertices"));
            }
        }
    }
    if !indices.is_empty() {
        return Err(invalid("section coverage"));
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
