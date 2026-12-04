//! Whether a manifest can be drawn from its binary section: every view inside
//! it, every reference in range and of a kind its slot takes, and each batch lit
//! in exactly the way its material and the scene's lighting call for.
use super::{
    cluster::MAX_SECTIONS,
    format::{
        Alpha, Backdrop, Batch, Encoding, MAX_BATCH_VERTICES, Manifest, Material, Texture,
        Visibility, invalid, view,
    },
    shading::{
        ACTOR_GRID_MAX_CELLS, ACTOR_GRID_MAX_EDGE, Blend, REFLECTION_EDGE, REFLECTION_MAX_PROBES,
        REFLECTION_MAX_SLICES, REFLECTION_MIPS, Slot, reflection_columns,
    },
};
use crate::{
    Result,
    map_render::visibility::{bounds_valid, node_valid, region_fields},
};

/// Larger sky faces are never shipped.
const MAX_BACKDROP_EDGE: u32 = 512;

#[expect(
    clippy::float_cmp,
    reason = "only coincident heights make a fog interval invalid"
)]
pub(super) fn check(manifest: &Manifest, binary: &[u8]) -> Result<()> {
    if let Some(visibility) = &manifest.visibility {
        check_visibility(visibility, binary)?;
    }
    if let Some(offset) = manifest.environment_brdf {
        view(binary, offset, super::format::BRDF_EDGE.pow(2) * 4)?;
    }
    if !manifest.lighting.exposure.valid() {
        return Err(invalid("invalid lighting exposure"));
    }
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
    if manifest
        .lighting
        .sun_shadow
        .is_some_and(|shadow| !(0.0..=179.0).contains(&shadow.angular_diameter))
    {
        return Err(invalid("invalid sun angular diameter"));
    }
    let atmospheres = std::iter::once(&manifest.lighting.fog)
        .chain(manifest.sky.as_ref().and_then(|sky| sky.fog.as_ref()));
    for fog in atmospheres
        .flat_map(|fog| [&fog.gradient, &fog.cubemap])
        .flatten()
    {
        if fog.start < 0.0
            || fog.end < fog.start
            || !(0.0..=1.0).contains(&fog.max_opacity)
            || fog.exponent <= 0.0
            || fog.color.iter().any(|&channel| channel < 0.0)
            || fog
                .height
                .is_some_and(|[start, end, exponent]| start == end || exponent <= 0.0)
        {
            return Err(invalid("invalid fog parameters"));
        }
    }
    if let Some(ibl) = &manifest.lighting.local_ibl {
        if !(1..=REFLECTION_MAX_SLICES).contains(&ibl.slices)
            || !(1..=REFLECTION_MAX_PROBES).contains(&ibl.probes.len())
            || ibl.mips.len() != REFLECTION_MIPS
            || ibl.probes.iter().any(|probe| {
                probe.slice >= ibl.slices
                    || (0..3).any(|i| {
                        probe.maxs[i] <= probe.mins[i]
                            || probe.projection_maxs[i] <= probe.projection_mins[i]
                            || probe.edge_fade[i] < 0.0
                    })
            })
            || ibl
                .probes
                .windows(2)
                .any(|pair| pair[0].priority < pair[1].priority)
        {
            return Err(invalid("invalid local reflections"));
        }
        for (level, &offset) in ibl.mips.iter().enumerate() {
            let edge = (REFLECTION_EDGE >> level) * reflection_columns(ibl.slices);
            view(binary, offset, edge * edge * 4)?;
        }
    }
    for texture in &manifest.textures {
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
    for volume in &manifest.foliage_volumes {
        if volume
            .dimensions
            .iter()
            .any(|edge| !(1..=256).contains(edge))
        {
            return Err(invalid("foliage wind volume dimensions"));
        }
        let cells = volume.dimensions.into_iter().product::<u32>() as usize;
        if cells > 64 * 64 * 256 {
            return Err(invalid("foliage wind volume size"));
        }
        view(binary, volume.offset, cells * 4)?;
    }
    let lightmaps = lightmaps(manifest)?;
    for material in &manifest.materials {
        check_material(material, &manifest.textures, &lightmaps)?;
        if material
            .response
            .effects
            .foliage
            .as_ref()
            .and_then(|foliage| foliage.noise_map)
            .is_some_and(|index| index >= manifest.foliage_volumes.len())
        {
            return Err(invalid("foliage wind volume reference"));
        }
    }
    let lightmapped = !lightmaps.is_empty();
    for batch in &manifest.batches {
        check_batch(manifest, batch, binary, lightmapped, true)?;
    }
    let mut last_entity = None;
    for prop in &manifest.dynamic_props {
        let id = &prop.identity;
        let position = &prop.geometry.position;
        if last_entity.is_some_and(|last| last >= id.entity_index)
            || id.classname.is_empty()
            || id
                .pivot_origin
                .iter()
                .chain(&id.initial_angles)
                .any(|n| !n.is_finite())
            || position.origin.iter().any(|n| !n.is_finite())
            || position.step.iter().any(|n| !n.is_finite() || *n <= 0.0)
        {
            return Err(invalid("dynamic prop identity or coordinates"));
        }
        last_entity = Some(id.entity_index);
        for batch in &prop.geometry.batches {
            check_batch(manifest, batch, binary, lightmapped, false)?;
        }
    }
    if let Some(sky) = &manifest.sky {
        if sky.camera.scale <= 0.0 {
            return Err(invalid("sky camera scale"));
        }
        for &index in sky.effect_textures.values() {
            let encoding = texture(&manifest.textures, index)?.encoding;
            if lightmaps.contains(&index) || !(encoding.is_colour() || encoding == Encoding::R8) {
                return Err(invalid("sky effect texture"));
            }
        }
        for layer in &sky.effects.layers {
            let vertices = layer.positions.len();
            if layer.normals.len() != vertices
                || layer.uvs.len() != vertices
                || layer.tints.len() != vertices
                || layer
                    .triangles
                    .iter()
                    .flatten()
                    .any(|&vertex| vertex as usize >= vertices)
            {
                return Err(invalid("sky effect geometry"));
            }
        }
        for batch in &sky.batches {
            check_batch(manifest, batch, binary, false, false)?;
        }
    }
    for backdrop in [&manifest.backdrop, &manifest.fog_backdrop]
        .into_iter()
        .flatten()
    {
        check_backdrop(backdrop, binary)?;
    }
    if let Some(backdrop) = manifest
        .sky
        .as_ref()
        .and_then(|sky| sky.fog_backdrop.as_ref())
    {
        check_backdrop(backdrop, binary)?;
    }
    Ok(())
}

fn visibility_view(binary: &[u8], offset: usize, count: usize, width: usize) -> Result<&[u8]> {
    let bytes = count
        .checked_mul(width)
        .ok_or_else(|| invalid("visibility view size"))?;
    view(binary, offset, bytes)
}

fn words<const N: usize>(bytes: &[u8; N]) -> impl Iterator<Item = u32> + '_ {
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .copied()
        .map(u32::from_le_bytes)
}

fn check_visibility(visibility: &Visibility, binary: &[u8]) -> Result<()> {
    let v = visibility;
    if !bounds_valid(v.min, v.max, v.grid_size)
        || !(3..=0x8000).contains(&v.cluster_count)
        || v.row_bytes < v.cluster_count.div_ceil(8)
        || v.row_count < v.cluster_count
        || v.sky_cluster >= v.row_count
        || v.sun_cluster >= v.row_count
        || v.node_count == 0
    {
        return Err(invalid("visibility header"));
    }
    let nodes = visibility_view(binary, v.nodes, v.node_count, 8)?;
    let regions = visibility_view(binary, v.regions, v.region_count, 8)?;
    visibility_view(binary, v.masks, v.mask_count, 8)?;
    visibility_view(binary, v.rows, v.row_count, v.row_bytes)?;
    let members = visibility_view(binary, v.memberships, v.membership_count, 2)?;
    for (at, node) in nodes.as_chunks::<8>().0.iter().enumerate() {
        let mut data = words(node);
        if !node_valid(
            at,
            [data.next().unwrap(), data.next().unwrap()],
            v.node_count,
            v.region_count,
        ) {
            return Err(invalid("visibility octree node"));
        }
    }
    for region in regions.as_chunks::<8>().0 {
        let mut data = words(region);
        let (cluster, mask) = region_fields([data.next().unwrap(), data.next().unwrap()]);
        if usize::from(cluster) >= v.cluster_count || mask >= v.mask_count {
            return Err(invalid("visibility octree region"));
        }
    }
    if members
        .as_chunks::<2>()
        .0
        .iter()
        .any(|&cluster| usize::from(u16::from_le_bytes(cluster)) >= v.cluster_count)
    {
        return Err(invalid("visibility draw membership"));
    }
    Ok(())
}

fn check_visibility_runs(
    batch: &Batch,
    manifest: &Manifest,
    binary: &[u8],
    world: bool,
) -> Result<()> {
    let Some([offset, count]) = batch.visibility_runs else {
        return Ok(());
    };
    let visibility = manifest
        .visibility
        .as_ref()
        .filter(|_| world)
        .ok_or_else(|| invalid("visibility runs outside the main world"))?;
    let runs = visibility_view(binary, offset, count, 12)?;
    let mut previous = 0;
    for run in runs.as_chunks::<12>().0 {
        let mut data = words(run).map(|word| word as usize);
        let end = data.next().unwrap();
        let start = data.next().unwrap();
        let length = data.next().unwrap();
        if end <= previous || end % 3 != 0 || start + length > visibility.membership_count {
            return Err(invalid("visibility draw range"));
        }
        previous = end;
    }
    if previous != batch.index_count {
        return Err(invalid("visibility runs do not cover the batch"));
    }
    Ok(())
}

fn texture(textures: &[Texture], index: usize) -> Result<&Texture> {
    textures
        .get(index)
        .ok_or_else(|| invalid("texture reference"))
}

/// The lightmap textures, if there are any. They clamp where every material
/// texture repeats, so no material may share them.
fn lightmaps(manifest: &Manifest) -> Result<Vec<usize>> {
    let Some(lightmap) = &manifest.lighting.lightmap else {
        return Ok(Vec::new());
    };
    for (index, encodings) in [
        (lightmap.irradiance, &[Encoding::Bc6h][..]),
        (
            lightmap.shadow,
            &[Encoding::Bc4, Encoding::Bc5, Encoding::Bc7][..],
        ),
    ] {
        let texture = texture(&manifest.textures, index)?;
        if !encodings.contains(&texture.encoding) || texture.mips.len() != 1 {
            return Err(invalid("lightmap texture"));
        }
    }
    let mut indices = vec![lightmap.irradiance, lightmap.shadow];
    if let Some(index) = lightmap.directional {
        let directional = texture(&manifest.textures, index)?;
        let irradiance = &manifest.textures[lightmap.irradiance].mips[0];
        if directional.encoding != Encoding::Bc1
            || directional.mips.len() != 1
            || (directional.mips[0].width, directional.mips[0].height)
                != (irradiance.width, irradiance.height)
        {
            return Err(invalid("directional lightmap texture"));
        }
        indices.push(index);
    }
    Ok(indices)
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
    let effects = &material.response.effects;
    if let Some(index) = effects
        .self_illum
        .as_ref()
        .and_then(|effect| effect.mask_texture)
    {
        slot(&index, Slot::ColourOrMask)?;
    }
    if let Some(index) = effects
        .foliage
        .as_ref()
        .and_then(|effect| effect.transmissive_texture)
    {
        slot(&index, Slot::Colour)?;
    }
    if let Some(water) = &effects.water_foam_caustics {
        if material.water.is_none() {
            return Err(invalid("water effects on a non-water material"));
        }
        for index in [water.foam_texture, water.debris_normal_texture]
            .into_iter()
            .flatten()
        {
            slot(&index, Slot::Colour)?;
        }
    }
    if let Some(index) = material.texture {
        reference(index, Encoding::is_colour)?;
    }
    if !material.alpha_cutoffs.is_empty()
        && (material.alpha != Alpha::Cutout
            || !(2..=16).contains(&material.alpha_cutoffs.len())
            || material
                .texture
                .is_none_or(|index| textures[index].mips.len() != material.alpha_cutoffs.len())
            || material.alpha_cutoffs[0].to_bits() != material.alpha_cutoff.to_bits()
            || material
                .alpha_cutoffs
                .iter()
                .any(|&value| value <= 0.0 || value > 1.0))
    {
        return Err(invalid("invalid alpha coverage thresholds"));
    }
    if let Some(index) = material.tint_mask {
        reference(index, |encoding| encoding == Encoding::R8)?;
    }
    if let Some(wetness) = &material.wetness {
        slot(&wetness.waves, Slot::Colour)?;
        if let Some(height) = &wetness.height {
            if height.uv_set > 1 || matches!(material.blend, Some(Blend::Height { .. })) {
                return Err(invalid("invalid wetness height coordinates"));
            }
            slot(&height.texture, Slot::Colour)?;
        }
        if material.unlit || material.water.is_some() {
            return Err(invalid("wetness requires a lit environment surface"));
        }
    }
    let response = &material.response;
    if !(0.0..=1.0).contains(&response.metalness)
        || response
            .reflectance
            .is_some_and(|f0| !(0.0..=1.0).contains(&f0))
        || response
            .water_refraction_limit
            .is_some_and(|limit| material.water.is_none() || limit < 0.0)
        || response.glass.as_ref().is_some_and(|glass| {
            material.alpha != Alpha::Blend
                || !(0.0..=1.0).contains(&glass.roughness)
                || glass
                    .opacity_range
                    .iter()
                    .any(|value| !(0.0..=1.0).contains(value))
        })
        || response
            .parallax
            .as_ref()
            .is_some_and(|parallax| parallax.emissive_fresnel < 0.0)
    {
        return Err(invalid("invalid material response"));
    }
    for (index, kind) in response.textures() {
        slot(index, kind)?;
    }
    if let Some(layer) = &material.two_texture {
        slot(&layer.texture, Slot::Colour)?;
    }
    let mut last_layer = None;
    for detail in &response.detail {
        let layers = match material.blend.as_ref() {
            Some(Blend::Height { layers, .. }) => layers.len(),
            Some(Blend::Mask { .. }) if detail.mode == super::DetailMode::Lightmapped => 2,
            _ => 1,
        };
        if usize::from(detail.layer) >= layers
            || last_layer.is_some_and(|last| last >= detail.layer)
            || detail.uv_set > 2
            || !(1..=2).contains(&detail.mask_uv_set)
            || (detail.color.is_none() && detail.normal.is_none())
            || material.unlit
            || material.water.is_some()
        {
            return Err(invalid("invalid material detail"));
        }
        last_layer = Some(detail.layer);
        for (index, kind) in detail.textures() {
            slot(index, kind)?;
        }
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
            if !(1..=3).contains(&layers.len())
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
        if !(1..=4).contains(&water.params.iterations)
            || !water.params.plane_offset.is_finite()
            || !(0.0..=1.0).contains(&water.params.glossiness)
            || material.blend.is_some()
        {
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
    check_visibility_runs(batch, manifest, binary, world)?;
    let material = manifest
        .materials
        .get(batch.material)
        .ok_or_else(|| invalid("material reference"))?;
    let vertices = batch.vertex_count;
    if let Some([_, _, _, start, end]) = batch.distance_fade
        && (!(0.0..=end).contains(&start) || end <= 0.0)
    {
        return Err(invalid("placement fade distances"));
    }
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
    if let Some(normals) = batch.normals {
        view(binary, normals, vertices * 2)?;
    }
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
