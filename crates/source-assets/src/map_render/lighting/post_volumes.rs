//! Every enabled `post_processing_volume` and the screen effects of its VPOST.
//!
//! Shipped maps place one master volume each. Non-master volumes are brush
//! entities: their `model` (`maps/<map>/entities/*.vmdl`) compiles with no
//! render meshes and a single physics hull whose `m_Bounds` is the brush's
//! local box (`ar_pool_day` ships three). Those bounds, carried through the
//! entity's `scales`, `angles` and `origin`, give the world box the volume
//! blends over the master by camera position. Vignette and local-contrast keys
//! match shipped VPOSTs; grain and chromatic-aberration keys appear in none of
//! them, so those effects stay zero on shipped content.
use super::{AssetSource, Entity, basis};
use crate::{
    Kv3Value, Resource, decode_kv3,
    map_scene::{NativePostEffects, NativePostVolume},
};

/// A box as `[mins, maxs]`.
pub(super) type Bounds = [[f32; 3]; 2];

pub(super) fn post_volumes(
    source: &mut impl AssetSource,
    entities: &[Entity],
) -> Vec<NativePostVolume> {
    entities
        .iter()
        .filter(|entity| {
            entity.class() == "post_processing_volume" && !entity.flag("startdisabled")
        })
        .filter_map(|entity| {
            let data = source.data(&entity.path("postprocessing")).ok()??;
            let master = entity.flag("master");
            let bounds = if master {
                None
            } else {
                brush_bounds(source, entity)
            };
            // A local volume without bounds would override the master map-wide.
            (master || bounds.is_some()).then(|| volume(entity, &data, bounds))
        })
        .collect()
}

/// The world box of a brush volume, `None` when its model or hull is absent.
fn brush_bounds(source: &mut impl AssetSource, entity: &Entity) -> Option<Bounds> {
    let model = entity.path("model");
    if model.is_empty() {
        return None;
    }
    let bytes = source.compiled(&model).ok()??;
    let resource = Resource::parse(&bytes).ok()?;
    let physics = decode_kv3(resource.unique(*b"PHYS").ok()??.data).ok()?;
    Some(world_bounds(
        hull_bounds(&physics)?,
        entity.vector("origin").unwrap_or_default(),
        entity.vector("angles").unwrap_or_default(),
        entity.vector("scales").unwrap_or([1.0; 3]),
    ))
}

/// The union of `m_parts[].m_rnShape.m_hulls[].m_Hull.m_Bounds` of a `PHYS`
/// block, in model space.
pub(super) fn hull_bounds(physics: &Kv3Value) -> Option<Bounds> {
    let Kv3Value::Array(parts) = physics.get("m_parts")? else {
        return None;
    };
    let mut union: Option<Bounds> = None;
    for part in parts {
        let Some(Kv3Value::Array(hulls)) =
            part.get("m_rnShape").and_then(|shape| shape.get("m_hulls"))
        else {
            continue;
        };
        for hull in hulls {
            let Some(bounds) = hull.get("m_Hull").and_then(|hull| hull.get("m_Bounds")) else {
                continue;
            };
            let (Some(low), Some(high)) = (
                vector(bounds.get("m_vMinBounds")),
                vector(bounds.get("m_vMaxBounds")),
            ) else {
                continue;
            };
            if (0..3).any(|axis| high[axis] < low[axis]) {
                continue;
            }
            union = Some(union.map_or([low, high], |[min, max]| {
                [
                    std::array::from_fn(|axis| min[axis].min(low[axis])),
                    std::array::from_fn(|axis| max[axis].max(high[axis])),
                ]
            }));
        }
    }
    union
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "physics bounds are stored in single precision"
)]
fn vector(value: Option<&Kv3Value>) -> Option<[f32; 3]> {
    let Kv3Value::Array(items) = value? else {
        return None;
    };
    let [x, y, z] = items.as_slice() else {
        return None;
    };
    let mut out = [0.0; 3];
    for (slot, item) in out.iter_mut().zip([x, y, z]) {
        *slot = item.float().ok()? as f32;
        if !slot.is_finite() {
            return None;
        }
    }
    Some(out)
}

/// The axis-aligned world box around all eight corners of a model-space box
/// scaled per axis, rotated by Source `angles` and moved to `origin`.
pub(super) fn world_bounds(
    [low, high]: Bounds,
    origin: [f32; 3],
    angles: [f32; 3],
    scales: [f32; 3],
) -> Bounds {
    // Rows are the model's forward, left and up axes in world space.
    let rows = basis(angles);
    let mut world = [[f32::INFINITY; 3], [f32::NEG_INFINITY; 3]];
    for corner in 0..8 {
        let local: [f32; 3] = std::array::from_fn(|axis| {
            if corner >> axis & 1 == 0 {
                low[axis]
            } else {
                high[axis]
            }
        });
        for axis in 0..3 {
            let offset = (0..3)
                .map(|row| rows[row][axis] * local[row] * scales[row])
                .sum::<f32>();
            world[0][axis] = world[0][axis].min(origin[axis] + offset);
            world[1][axis] = world[1][axis].max(origin[axis] + offset);
        }
    }
    world
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "entity priorities are small authored integers"
)]
pub(super) fn volume(entity: &Entity, data: &Kv3Value, bounds: Option<Bounds>) -> NativePostVolume {
    NativePostVolume {
        master: entity.flag("master"),
        priority: entity.number("priority").map_or(0, |value| value as i32),
        bounds,
        fade_distance: entity.scalar("fadedistance", 0.0).max(0.0),
        effects: effects(data),
    }
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "VPOST stores single precision parameters"
)]
fn scalar(params: Option<&Kv3Value>, key: &str) -> Option<f32> {
    let value = params?.get(key)?.float().ok()? as f32;
    value.is_finite().then_some(value)
}

fn enabled(data: &Kv3Value, key: &str) -> bool {
    data.get(key).and_then(|value| value.boolean().ok()) == Some(true)
}

/// Vignette, local contrast, grain, chromatic aberration and LUT presence.
pub(super) fn effects(data: &Kv3Value) -> NativePostEffects {
    let mut effects = NativePostEffects::default();
    if enabled(data, "m_bHasVignetteParams") {
        let params = data.get("m_vignetteParams");
        let radius = scalar(params, "m_flRadius").unwrap_or(1.0);
        let feather = scalar(params, "m_flFeather").unwrap_or(0.5).clamp(0.0, 1.0);
        effects.vignette_strength = scalar(params, "m_flVignetteStrength")
            .or_else(|| scalar(params, "m_flStrength"))
            .unwrap_or(0.0)
            .max(0.0);
        effects.vignette_start =
            scalar(params, "m_flVignetteStart").unwrap_or(radius * (1.0 - feather));
        effects.vignette_end = scalar(params, "m_flVignetteEnd").unwrap_or(radius);
    }
    if enabled(data, "m_bHasLocalContrastParams") {
        // Valve's schema spells the block `m_localConstrastParams`.
        let params = data
            .get("m_localConstrastParams")
            .or_else(|| data.get("m_localContrastParams"));
        effects.local_contrast = scalar(params, "m_flLocalContrastStrength")
            .unwrap_or(0.0)
            .max(0.0);
    }
    effects.grain_strength = scalar(Some(data), "m_flGrainStrength")
        .unwrap_or(0.0)
        .max(0.0);
    effects.chromatic_aberration = scalar(Some(data), "m_flChromaticAberrationStrength")
        .unwrap_or(0.0)
        .max(0.0);
    let graded = data
        .get("m_bHasColorCorrection")
        .is_none_or(|value| value.boolean().ok() == Some(true))
        && data
            .get("m_nColorCorrectionVolumeDim")
            .and_then(|value| value.integer().ok())
            .is_some_and(|dim| dim > 0);
    effects.color_correction_weight = if graded { 1.0 } else { 0.0 };
    effects
}
