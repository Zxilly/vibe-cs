//! Every enabled `post_processing_volume` and the screen effects of its VPOST.
//!
//! Shipped maps place one master volume each. Non-master volumes blend over
//! it by camera position and are kept only when they carry `mins`/`maxs`
//! (brush-model bounds are not resolved). Vignette and local-contrast keys
//! match shipped VPOSTs; grain and chromatic-aberration keys appear in none
//! of them, so those effects stay zero on shipped content.
use super::{AssetSource, Entity};
use crate::{
    Kv3Value,
    map_scene::{NativePostEffects, NativePostVolume},
};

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
            let volume = volume(entity, &data);
            // A local volume without bounds would override the master map-wide.
            (volume.master || volume.bounds.is_some()).then_some(volume)
        })
        .collect()
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "entity priorities are small authored integers"
)]
pub(super) fn volume(entity: &Entity, data: &Kv3Value) -> NativePostVolume {
    let bounds = match (entity.vector::<3>("mins"), entity.vector::<3>("maxs")) {
        (Some(mins), Some(maxs)) => {
            let origin = entity.vector::<3>("origin").unwrap_or_default();
            let world = |local: [f32; 3]| std::array::from_fn(|axis| origin[axis] + local[axis]);
            Some([world(mins), world(maxs)])
        }
        _ => None,
    };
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
