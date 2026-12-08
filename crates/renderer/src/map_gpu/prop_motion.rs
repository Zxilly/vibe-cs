//! CPU-side motion of map dynamic props: `func_rotating` spin and the shard
//! burst of a breakable the replay hides.
use std::collections::HashSet;

use glam::Vec3;
use vibe_cs_source_assets::{DynamicPropKind, NativeBatch};

use crate::{camera::source_to_world, decals_gpu::SurfaceMaterialKind, fx_gpu::BreakableEvent};

/// Source angles after spinning for `elapsed_sec`; Source integrates
/// `func_rotating` angles linearly, wrapped to one turn.
pub(crate) fn spin_angles(initial: [f32; 3], velocity: [f32; 3], elapsed_sec: f32) -> [f32; 3] {
    std::array::from_fn(|i| (initial[i] + velocity[i] * elapsed_sec).rem_euclid(360.0))
}

/// The shards of a breakable that just went from shown to hidden.
pub(crate) fn shatter_burst(
    kind: DynamicPropKind,
    was_visible: bool,
    now_visible: bool,
    prop_id: usize,
    center_world: Vec3,
    half_extents: Vec3,
) -> Option<BreakableEvent> {
    (kind == DynamicPropKind::Breakable && was_visible && !now_visible).then(|| BreakableEvent {
        prop_id,
        position_world: center_world,
        half_extents: half_extents.max(Vec3::ONE),
        material: SurfaceMaterialKind::Glass,
        seed: u32::try_from(prop_id).unwrap_or(u32::MAX),
    })
}

/// Adds the bursts of hidden breakables, at most once per prop until
/// `shattered` is cleared. Replay shatter events mark their prop too.
pub(crate) fn merge_shatter_bursts(
    events: &mut Vec<BreakableEvent>,
    bursts: Vec<BreakableEvent>,
    shattered: &mut HashSet<usize>,
) {
    shattered.extend(events.iter().map(|event| event.prop_id));
    for burst in bursts {
        if shattered.insert(burst.prop_id) {
            events.push(burst);
        }
    }
}

/// Centre and half extents of the prop geometry in Y-up model space.
pub(crate) fn local_bounds(batches: &[NativeBatch]) -> (Vec3, Vec3) {
    let mut min = Vec3::splat(f32::INFINITY);
    let mut max = Vec3::splat(f32::NEG_INFINITY);
    for position in batches.iter().flat_map(|batch| batch.positions.iter()) {
        let p = source_to_world(*position);
        min = min.min(p);
        max = max.max(p);
    }
    if min.cmpgt(max).any() {
        return (Vec3::ZERO, Vec3::splat(20.0));
    }
    ((min + max) * 0.5, (max - min) * 0.5)
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use glam::Vec3;
    use vibe_cs_source_assets::DynamicPropKind;

    use super::{merge_shatter_bursts, shatter_burst, spin_angles};

    #[test]
    fn rotating_props_spin_with_the_clock() {
        assert_eq!(spin_angles([0.0, 10.0, 0.0], [0.0, 90.0, 0.0], 0.0), [0.0, 10.0, 0.0]);
        assert_eq!(spin_angles([0.0, 10.0, 0.0], [0.0, 90.0, 0.0], 2.0), [0.0, 190.0, 0.0]);
        let wrapped = spin_angles([0.0; 3], [0.0, -45.0, 0.0], 3.0);
        assert!((wrapped[1] - 225.0).abs() < 1e-4);
    }

    #[test]
    fn breakables_burst_only_when_hidden() {
        let center = Vec3::new(1.0, 2.0, 3.0);
        let half = Vec3::new(8.0, 16.0, 0.5);
        let kind = DynamicPropKind::Breakable;
        let burst = shatter_burst(kind, true, false, 7, center, half).expect("shown -> hidden");
        assert_eq!(burst.prop_id, 7);
        assert_eq!(burst.position_world, center);
        assert_eq!(burst.half_extents, Vec3::new(8.0, 16.0, 1.0));
        assert!(shatter_burst(kind, false, false, 7, center, half).is_none());
        assert!(shatter_burst(kind, true, true, 7, center, half).is_none());
        let door = DynamicPropKind::RotatingDoor;
        assert!(shatter_burst(door, true, false, 7, center, half).is_none());
    }

    #[test]
    fn replay_shatter_events_are_not_doubled() {
        let kind = DynamicPropKind::Breakable;
        let burst = |id| shatter_burst(kind, true, false, id, Vec3::ZERO, Vec3::ONE).unwrap();
        let mut shattered = HashSet::new();
        let mut events = vec![burst(3)];
        merge_shatter_bursts(&mut events, vec![burst(3), burst(4)], &mut shattered);
        let ids: Vec<usize> = events.iter().map(|event| event.prop_id).collect();
        assert_eq!(ids, vec![3, 4]);
        // A later frame that hides the same props again does not burst twice.
        let mut later = Vec::new();
        merge_shatter_bursts(&mut later, vec![burst(4)], &mut shattered);
        assert!(later.is_empty());
    }
}
