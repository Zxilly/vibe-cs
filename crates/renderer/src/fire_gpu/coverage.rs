//! Official inferno smoke-coverage extinguish law and wide-fire light clustering.
//!
//! CS2 kills a whole inferno once more than one third of its fire cells are covered by an
//! active smoke (server log string, memorin molotov measurements). The exact cell-coverage
//! geometry is unpublished, so "covered" stays an explicit, named density probe threshold.

use std::collections::HashMap;

use glam::Vec3;

use super::types::GroundFireInput;

/// Smoke density (sampled 14u above a fire cell, the same probe that dims flames) at or above
/// which the cell counts as smoke-covered for the `> 1/3` extinguish test.
pub(super) const SMOKE_COVERED_CELL_DENSITY: f32 = 0.08;

/// Horizontal footprint (u) above which a fire is lit by two clustered point lights.
pub(super) const WIDE_FIRE_SPLIT_EXTENT: f32 = 180.0;

/// Maximum flickering orange point lights emitted per inferno.
pub(super) const MAX_LIGHTS_PER_FIRE: usize = 2;

/// `true` when strictly more than one third of the inferno's fire cells are smoke-covered.
#[must_use]
pub(super) const fn inferno_smoke_extinguished(covered: usize, total: usize) -> bool {
    total > 0 && covered * 3 > total
}

/// Per-inferno extinguish latch: once smoke kills an inferno it stays dead even if the smoke
/// later thins. Latches clear when the inferno disappears or its clock runs backward (seek).
#[derive(Debug, Default)]
pub(super) struct ExtinguishLatch {
    extinguished_at: HashMap<u64, f32>,
}

impl ExtinguishLatch {
    pub(super) fn begin_frame(&mut self, fires: &[GroundFireInput]) {
        self.extinguished_at.retain(|id, at| {
            fires
                .iter()
                .any(|f| f.id == *id && f.age_sec + 1e-3 >= *at)
        });
    }

    #[must_use]
    pub(super) fn is_extinguished(&self, id: u64) -> bool {
        self.extinguished_at.contains_key(&id)
    }

    pub(super) fn latch(&mut self, id: u64, age_sec: f32) {
        self.extinguished_at.entry(id).or_insert(age_sec);
    }
}

/// One light cluster: weighted centroid, summed cell strength and cell count.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct FireLightCluster {
    pub(super) centroid: Vec3,
    pub(super) weight: f32,
    pub(super) cells: usize,
}

/// Splits wide fires into up to two clusters along their dominant horizontal axis so the
/// inferno is lit by two flickering orange lights instead of one centroid light.
#[must_use]
pub(super) fn fire_light_clusters(sites: &[(Vec3, f32)]) -> Vec<FireLightCluster> {
    let accumulate = |filter: &dyn Fn(Vec3) -> bool| {
        let mut sum = Vec3::ZERO;
        let mut weight = 0.0_f32;
        let mut cells = 0usize;
        for &(p, w) in sites {
            if filter(p) {
                sum += p * w;
                weight += w;
                cells += 1;
            }
        }
        (weight > 1e-4).then(|| FireLightCluster {
            centroid: sum / weight,
            weight,
            cells,
        })
    };
    let Some(all) = accumulate(&|_| true) else {
        return Vec::new();
    };
    let (mut lo, mut hi) = (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY));
    for &(p, _) in sites {
        lo = lo.min(p);
        hi = hi.max(p);
    }
    let extent = hi - lo;
    if extent.x.max(extent.z) <= WIDE_FIRE_SPLIT_EXTENT {
        return vec![all];
    }
    let split_x = extent.x >= extent.z;
    let pivot = if split_x { all.centroid.x } else { all.centroid.z };
    let axis = move |p: Vec3| if split_x { p.x } else { p.z };
    let clusters: Vec<FireLightCluster> = [
        accumulate(&|p| axis(p) < pivot),
        accumulate(&|p| axis(p) >= pivot),
    ]
    .into_iter()
    .flatten()
    .take(MAX_LIGHTS_PER_FIRE)
    .collect();
    if clusters.is_empty() { vec![all] } else { clusters }
}
