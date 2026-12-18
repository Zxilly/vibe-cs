//! CPU-side motion and local geometry of scene props.

use glam::Vec3;
use vibe_cs_source_assets::NativeBatch;

use crate::camera::source_to_world;

/// Source angles after spinning for `elapsed_sec`; Source integrates
/// `func_rotating` angles linearly, wrapped to one turn.
pub(crate) fn spin_angles(initial: [f32; 3], velocity: [f32; 3], elapsed_sec: f32) -> [f32; 3] {
    std::array::from_fn(|i| (initial[i] + velocity[i] * elapsed_sec).rem_euclid(360.0))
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
    use super::spin_angles;

    #[test]
    fn rotating_props_spin_with_the_clock() {
        assert_eq!(
            spin_angles([0.0, 10.0, 0.0], [0.0, 90.0, 0.0], 0.0),
            [0.0, 10.0, 0.0]
        );
        assert_eq!(
            spin_angles([0.0, 10.0, 0.0], [0.0, 90.0, 0.0], 2.0),
            [0.0, 190.0, 0.0]
        );
        let wrapped = spin_angles([0.0; 3], [0.0, -45.0, 0.0], 3.0);
        assert!((wrapped[1] - 225.0).abs() < 1e-4);
    }
}
