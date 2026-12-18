use std::collections::HashMap;

use super::super::shading::{LocalIbl, REFLECTION_EDGE, reflection_columns};
use super::lighting_types::{
    NativeBrdfLut, NativeIblLookupGrid, NativeIblMip, NativeLightCookie, NativeLocalIbl,
    NativeLocalLight, NativeLocalLightKind, NativeLocalLightShape, NativeReflectionProbe,
};
use crate::map_render::lighting::{BakedLocalLight, BakedLocalLightKind, BakedLocalLightShape};
pub(super) fn convert_local_ibl(
    ibl: LocalIbl<Vec<u8>>,
    environment_brdf: Option<NativeBrdfLut>,
) -> NativeLocalIbl {
    let columns = reflection_columns(ibl.slices);
    #[allow(
        clippy::cast_possible_truncation,
        reason = "reflection atlas dimensions are at most 1024"
    )]
    let mips = ibl
        .mips
        .into_iter()
        .enumerate()
        .map(|(level, data)| {
            let tile_edge = (REFLECTION_EDGE >> level).max(1) as u32;
            let edge = (columns as u32) * tile_edge;
            NativeIblMip {
                width: edge,
                height: edge,
                tile_edge,
                data,
            }
        })
        .collect();
    let probes: Vec<NativeReflectionProbe> = ibl
        .probes
        .into_iter()
        .map(|p| NativeReflectionProbe {
            slice: p.slice,
            origin: p.origin,
            rows: p.rows,
            mins: p.mins,
            maxs: p.maxs,
            projection_mins: p.projection_mins,
            projection_maxs: p.projection_maxs,
            edge_fade: p.edge_fade,
            priority: p.priority,
            normalization: p.normalization,
        })
        .collect();
    let lookup_grid = build_ibl_lookup_grid(&probes);
    #[allow(
        clippy::cast_possible_truncation,
        reason = "reflection columns and tile edge are small constants"
    )]
    NativeLocalIbl {
        slices: ibl.slices,
        columns: columns as u32,
        tile_edge: REFLECTION_EDGE as u32,
        mips,
        probes,
        lookup_grid,
        environment_brdf,
    }
}

/// Builds a uniform 3D spatial lookup grid over the sorted reflection probe OBBs.
pub(super) fn build_ibl_lookup_grid(probes: &[NativeReflectionProbe]) -> NativeIblLookupGrid {
    const MIN_CELL_SIZE: f32 = 128.0;
    const AXIS_CELL_TARGET: f32 = 128.0;
    const MAX_GRID_CELLS: usize = 65_536;

    if probes.is_empty() {
        return NativeIblLookupGrid {
            origin: [0.0; 3],
            cell_size: MIN_CELL_SIZE,
            dimensions: [1, 1, 1],
            cells: vec![[0, 0]],
            probe_indices: Vec::new(),
        };
    }

    let probe_aabb = |p: &NativeReflectionProbe| -> ([f32; 3], [f32; 3]) {
        let mut low = p.origin;
        let mut high = p.origin;
        for axis in 0..3 {
            for (i, row) in p.rows.iter().enumerate() {
                let a = row[axis] * p.mins[i];
                let b = row[axis] * p.maxs[i];
                low[axis] += a.min(b);
                high[axis] += a.max(b);
            }
        }
        (low, high)
    };

    let boxes: Vec<([f32; 3], [f32; 3])> = probes.iter().map(probe_aabb).collect();
    let mut origin = [f32::INFINITY; 3];
    let mut max_bound = [f32::NEG_INFINITY; 3];
    for &(low, high) in &boxes {
        for axis in 0..3 {
            origin[axis] = origin[axis].min(low[axis]);
            max_bound[axis] = max_bound[axis].max(high[axis]);
        }
    }
    let extent: [f32; 3] = std::array::from_fn(|axis| (max_bound[axis] - origin[axis]).max(0.0));
    let max_extent = extent[0].max(extent[1]).max(extent[2]);
    let mut cell_size = MIN_CELL_SIZE.max(max_extent / AXIS_CELL_TARGET);
    let compute_dims = |size: f32| -> [u32; 3] {
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "clamped positive dimension"
        )]
        std::array::from_fn(|axis| ((extent[axis] / size).ceil().max(1.0)) as u32)
    };
    let mut dimensions = compute_dims(cell_size);
    while (dimensions[0] as usize)
        .saturating_mul(dimensions[1] as usize)
        .saturating_mul(dimensions[2] as usize)
        > MAX_GRID_CELLS
    {
        cell_size *= 2.0;
        dimensions = compute_dims(cell_size);
    }

    let [dx, dy, dz] = dimensions.map(|d| d as usize);
    let mut buckets: Vec<Vec<u16>> = vec![Vec::new(); dx * dy * dz];
    let to_cell = |pos: [f32; 3]| -> [usize; 3] {
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            clippy::cast_precision_loss,
            reason = "clamped to grid bounds"
        )]
        std::array::from_fn(|axis| {
            let max_i = (dimensions[axis] - 1) as f32;
            ((pos[axis] - origin[axis]) / cell_size)
                .floor()
                .clamp(0.0, max_i) as usize
        })
    };

    for (idx, &(low, high)) in boxes.iter().enumerate() {
        let Ok(probe_idx) = u16::try_from(idx) else {
            break;
        };
        let min_c = to_cell(low);
        let max_c = to_cell(high);
        for z in min_c[2]..=max_c[2] {
            for y in min_c[1]..=max_c[1] {
                for x in min_c[0]..=max_c[0] {
                    buckets[x + dx * (y + dy * z)].push(probe_idx);
                }
            }
        }
    }

    let mut dedup: HashMap<Vec<u16>, u32> = HashMap::new();
    let mut probe_indices = Vec::new();
    let mut cells = Vec::with_capacity(buckets.len());
    for list in buckets {
        if list.is_empty() {
            cells.push([0, 0]);
            continue;
        }
        #[allow(clippy::cast_possible_truncation, reason = "probe count <= 1024")]
        let count = list.len() as u32;
        if let Some(&offset) = dedup.get(&list) {
            cells.push([offset, count]);
        } else {
            #[allow(
                clippy::cast_possible_truncation,
                reason = "grid index buffer fits u32"
            )]
            let offset = probe_indices.len() as u32;
            probe_indices.extend_from_slice(&list);
            dedup.insert(list, offset);
            cells.push([offset, count]);
        }
    }

    NativeIblLookupGrid {
        origin,
        cell_size,
        dimensions,
        cells,
        probe_indices,
    }
}

pub(super) fn convert_local_light(light: BakedLocalLight) -> NativeLocalLight {
    let kind = match light.kind {
        BakedLocalLightKind::Barn => NativeLocalLightKind::Barn,
        BakedLocalLightKind::Omni => NativeLocalLightKind::Omni,
        BakedLocalLightKind::Rect => NativeLocalLightKind::Rect,
        BakedLocalLightKind::Spot => NativeLocalLightKind::Spot,
    };
    let s: BakedLocalLightShape = light.shape_size;
    let (cookie, cookie_texture) = match light.cookie {
        Some(raw) => {
            if let Some((path, hex)) = raw.split_once("#rgb32=") {
                let decoded = decode_rgb32_cookie(hex);
                (Some(path.to_owned()), decoded)
            } else {
                (Some(raw), None)
            }
        }
        None => (None, None),
    };
    NativeLocalLight {
        kind,
        position: light.position,
        direction: light.direction,
        right: light.right,
        up: light.up,
        color: light.color,
        lumens: light.lumens,
        range: light.range,
        falloff: light.falloff,
        shape_size: NativeLocalLightShape {
            width: s.width,
            height: s.height,
            inverse_near: s.inverse_near,
            shear: s.shear,
            soft_x: s.soft_x,
            soft_y: s.soft_y,
            skirt: s.skirt,
            skirt_near: s.skirt_near,
            roundness: s.roundness,
            inner_angle: s.inner_angle,
            outer_angle: s.outer_angle,
            angle_segment_half_length: s.angle_segment_half_length,
        },
        baked_shadow_index: light.baked_shadow_index,
        min_roughness: light.min_roughness,
        distance_fade: light.distance_fade,
        priority: light.priority,
        dynamic_shadows: light.dynamic_shadows,
        shadow_map_size: light.shadow_map_size,
        render_diffuse: light.render_diffuse,
        render_specular: light.render_specular,
        illumination: light.illumination,
        cookie,
        cookie_texture,
    }
}

pub(super) fn decode_rgb32_cookie(hex: &str) -> Option<NativeLightCookie> {
    const EDGE: u32 = 32;
    const PIXELS: usize = (EDGE * EDGE) as usize;
    let bytes = hex.as_bytes();
    if bytes.len() != PIXELS * 6 {
        return None;
    }
    let nibble = |b: u8| -> Option<u8> {
        match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            b'A'..=b'F' => Some(b - b'A' + 10),
            _ => None,
        }
    };
    let mut rgba8 = Vec::with_capacity(PIXELS * 4);
    for chunk in bytes.as_chunks::<6>().0 {
        let r = (nibble(chunk[0])? << 4) | nibble(chunk[1])?;
        let g = (nibble(chunk[2])? << 4) | nibble(chunk[3])?;
        let b = (nibble(chunk[4])? << 4) | nibble(chunk[5])?;
        rgba8.extend_from_slice(&[r, g, b, 255]);
    }
    Some(NativeLightCookie {
        width: EDGE,
        height: EDGE,
        rgba8,
    })
}
