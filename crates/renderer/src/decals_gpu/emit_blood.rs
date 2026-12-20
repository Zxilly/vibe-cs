use glam::Vec3;

use super::{
    WorldDecalSystem,
    bvh::WorldCollisionBvh,
    clip_and_probes::{clip_decal_to_bvh, hash_f32, smoothstep},
    emit_impacts::{content_seed, push_ring, quantize},
    types::{
        BLOOD_TRACE_DISTANCE, ClippedDecalEntry, DECAL_NORMAL_OFFSET, MAX_BLOOD_DECALS,
        ProjectedDecal, SurfaceHit, SurfaceMaterialKind, WALL_NORMAL_Y_THRESHOLD,
    },
};

// Row-major order in native_sprites' paired BC7 blood atlases.
#[derive(Clone, Copy)]
enum BloodTile {
    Drops,
    Spray,
    Fan,
    Streak,
}

// An upward shot can clear a lintel while the heavier spray still hits
// its front. Approximate the outer droplets of the visible spray (250
// forward plus 50 radial, 450 gravity) when the straight trace missed.
// Only the landing position is needed. A 1/12 s chord is within 0.4 u
// of the parabola and checks the first surface, including obstructions.
pub(super) fn falling_spray_hit(
    bvh: &WorldCollisionBvh,
    origin: Vec3,
    dir: Vec3,
) -> Option<SurfaceHit> {
    let mut prev = origin;
    for i in 1..=8 {
        let t = i as f32 / 12.;
        let next = origin + dir * (300. * t) - Vec3::Y * (225. * t * t);
        if let Some(hit) = bvh.segment_cast(prev, next) {
            return (hit.point.distance_squared(origin) <= BLOOD_TRACE_DISTANCE.powi(2)
                && hit.material != SurfaceMaterialKind::Water)
                .then_some(hit);
        }
        prev = next;
    }
    None
}

impl WorldDecalSystem {
    /// Projects directional triangle-clipped normal-mapped blood splatters onto walls behind
    /// the hit target (or floor pools underneath when no wall is struck), matching
    /// `968dc392:worldDecals.ts::bloodMarks`.
    #[allow(clippy::too_many_arguments)]
    pub fn add_blood_splatter(
        &mut self,
        bvh: &WorldCollisionBvh,
        hit_pos_world: Vec3,
        shot_dir_world: Vec3,
        damage: f32,
        headshot: bool,
        lethal: bool,
        seed: u32,
    ) -> usize {
        let birth = self.decal_time_sec.unwrap_or(0.0);
        self.add_blood_splatter_at_time(
            bvh,
            hit_pos_world,
            shot_dir_world,
            damage,
            headshot,
            lethal,
            birth,
            seed,
        )
    }

    /// Projects directional triangle-clipped blood splatters stamped with an explicit `birth_sec`
    /// for exact CS2 spread/drying animation and deterministic round rebuilds on replay seek.
    #[allow(clippy::too_many_arguments)]
    pub fn add_blood_splatter_at_time(
        &mut self,
        bvh: &WorldCollisionBvh,
        hit_pos_world: Vec3,
        shot_dir_world: Vec3,
        damage: f32,
        headshot: bool,
        lethal: bool,
        birth_sec: f32,
        seed: u32,
    ) -> usize {
        self.add_blood_splatter_for_victim(
            bvh,
            None,
            hit_pos_world,
            shot_dir_world,
            damage,
            headshot,
            lethal,
            birth_sec,
            seed,
        )
    }

    /// Projects directional triangle-clipped blood splatters with CS2's per-victim repeat-burst
    /// arterial upgrade (`burstSeconds = 0.45`, `burstRadiusSq = 64^2`, `08e0becc:worldDecals.ts`).
    #[allow(clippy::too_many_arguments)]
    pub fn add_blood_splatter_for_victim(
        &mut self,
        bvh: &WorldCollisionBvh,
        victim_id: Option<&str>,
        hit_pos_world: Vec3,
        shot_dir_world: Vec3,
        damage: f32,
        headshot: bool,
        lethal: bool,
        birth_sec: f32,
        _seed: u32,
    ) -> usize {
        let dir = shot_dir_world.normalize_or_zero();
        let seed = content_seed(
            &[
                quantize(hit_pos_world, 1.0),
                quantize(dir, 64.0),
                [damage.to_bits(), u32::from(headshot), u32::from(lethal)],
            ]
            .concat(),
        );
        let count = if lethal {
            (if headshot { 3 } else { 2 }) + usize::from(hash_f32(seed) >= 0.5)
        } else if headshot || damage >= 35.0 {
            2
        } else {
            1
        };

        let (cone_right, cone_up) = if dir.length_squared() > 0.5 {
            let mut r = dir.cross(Vec3::Y);
            if r.length_squared() < 1e-3 {
                r = Vec3::X;
            }
            let r = r.normalize();
            let u = r.cross(dir).normalize();
            (r, u)
        } else {
            (Vec3::X, Vec3::Z)
        };

        let azimuth_base = hash_f32(seed ^ 0x1A2B_3C4D);
        let mut hits: Vec<Option<SurfaceHit>> = Vec::with_capacity(count);
        for index in 0..count {
            let angle = (azimuth_base + index as f32 / count as f32) * std::f32::consts::TAU;
            let spread_deg = 4.0
                + 6.0 * hash_f32(seed.wrapping_add((index as u32 + 1).wrapping_mul(0x9E37_79B9)));
            let spread = spread_deg.to_radians().tan();
            let ray = if dir.length_squared() <= 0.5 {
                Vec3::NEG_Y
            } else if index == 0 {
                dir
            } else {
                (dir + cone_right * (angle.cos() * spread) + cone_up * (angle.sin() * spread))
                    .normalize()
            };
            let hit = if dir.length_squared() > 0.5 {
                bvh.raycast(hit_pos_world, ray, BLOOD_TRACE_DISTANCE)
                    .or_else(|| falling_spray_hit(bvh, hit_pos_world, ray))
                    .filter(|h| h.material != SurfaceMaterialKind::Water)
            } else {
                None
            };
            hits.push(hit);
        }

        let wall = hits
            .iter()
            .flatten()
            .copied()
            .find(|h| h.normal.y.abs() < WALL_NORMAL_Y_THRESHOLD);
        let floor = if wall.is_none() {
            hits.iter()
                .flatten()
                .copied()
                .find(|h| h.normal.y >= WALL_NORMAL_Y_THRESHOLD)
                .or_else(|| {
                    bvh.ground_below(hit_pos_world, 8.0, BLOOD_TRACE_DISTANCE)
                        .filter(|h| h.material != SurfaceMaterialKind::Water)
                })
        } else {
            None
        };

        let repeated = if let (Some(vid), Some(w)) = (victim_id, wall) {
            let is_repeat =
                self.prev_blood_wall_hits
                    .get(vid)
                    .is_some_and(|&(prev_sec, prev_pos)| {
                        birth_sec >= prev_sec
                            && (birth_sec - prev_sec) <= 0.45
                            && w.point.distance_squared(prev_pos) <= 64.0 * 64.0
                    });
            self.prev_blood_wall_hits
                .insert(vid.to_owned(), (birth_sec, w.point));
            is_repeat
        } else {
            false
        };
        let Some(receive) = wall.or(floor) else {
            return 0;
        };
        let mut added = 0;
        if wall.is_some() && (lethal || repeated) {
            // A broad fan and a second narrow streak diverge on opposite
            // sides of the hit. Rotate the fan toward the incoming shot,
            // reflecting both marks when the shot crosses the other way.
            let n = receive.normal;
            let right = Vec3::Y.cross(n).normalize();
            let down = right.cross(n);
            let mirror = dir.dot(right) > 0.;
            let side = if mirror { -1. } else { 1. };
            let incidence = dir.dot(n).abs().min(1.).acos();
            let distance = receive.point.distance(hit_pos_world);
            let spread = (distance * 10_f32.to_radians().tan()).min(16.);
            for (tile, size, lateral, vertical, angle, density) in [
                (BloodTile::Fan, 63.6, 0.7, 0.7, -0.5 * incidence, 0.55),
                (
                    BloodTile::Streak,
                    46.4,
                    -0.9,
                    -0.7,
                    -std::f32::consts::FRAC_PI_2,
                    1.,
                ),
            ] {
                // DecalWorldWidth/Height and DecalSizeVariance from the
                // blood_decals_15_14 and blood_decals_10_31 materials.
                let radius = size * 0.5 + (hash_f32(seed ^ tile as u32) - 0.5) * 2.;
                let centre = receive.point + (right * (lateral * side) + down * vertical) * spread;
                added += usize::from(self.push_clipped_blood(
                    bvh,
                    centre,
                    n,
                    right,
                    angle * side,
                    radius,
                    radius,
                    tile,
                    mirror,
                    0.96,
                    density,
                    birth_sec,
                ));
            }
        } else {
            let spray = wall.is_some() && (headshot || damage >= 35.);
            let s = hash_f32(seed);
            let size = if spray {
                58. + (s - 0.5) * 8.
            } else if lethal {
                let travel = smoothstep(24., 100., receive.point.distance(hit_pos_world));
                36. + 28. * (0.25 * s + 0.75 * travel)
            } else {
                20. + 16. * (damage / 65.).clamp(0., 1.) * s
            };
            let radius = 0.5 * size;
            added += usize::from(self.push_clipped_blood(
                bvh,
                receive.point,
                receive.normal,
                dir,
                (s - 0.5) * 0.8 - std::f32::consts::FRAC_PI_2,
                radius * if floor.is_some() { 0.62 } else { 1. },
                radius * if floor.is_some() { 0.76 } else { 1. },
                if spray {
                    BloodTile::Spray
                } else {
                    BloodTile::Drops
                },
                hash_f32(seed ^ 0x5A5A) >= 0.5,
                if lethal { 0.96 } else { 0.76 },
                if spray { 0.55 } else { 0. },
                birth_sec,
            ));
        }

        if added > 0 && !self.rebuilding {
            self.dirty = true;
        }
        added
    }

    #[allow(clippy::too_many_arguments)]
    fn push_clipped_blood(
        &mut self,
        bvh: &WorldCollisionBvh,
        centre: Vec3,
        normal: Vec3,
        direction: Vec3,
        angle: f32,
        half_width: f32,
        half_height: f32,
        tile: BloodTile,
        mirror: bool,
        opacity: f32,
        density: f32,
        birth_sec: f32,
    ) -> bool {
        let tangent = blood_surface_tangent(normal, direction, angle);
        let bitangent = normal.cross(tangent).normalize_or_zero();
        if tangent.length_squared() < 0.25 || bitangent.length_squared() < 0.25 {
            return false;
        }
        let width = (half_width * 2.0).max(1e-3);
        let height = (half_height * 2.0).max(1e-3);
        let mirror_sign = if mirror { -1.0 } else { 1.0 };
        let proj_base = [
            -tangent.y / width,
            bitangent.y / height,
            0.5,
            mirror_sign * (1. + tile as u32 as f32),
        ];

        let (vertices, indices) = clip_decal_to_bvh(
            bvh,
            centre,
            normal,
            tangent,
            half_width,
            half_height,
            mirror,
            [5.0, opacity, birth_sec, density],
            proj_base,
            self.actor_probes.as_deref(),
        );
        if indices.is_empty() {
            return false;
        }
        let decal = ProjectedDecal {
            center: centre + normal * DECAL_NORMAL_OFFSET,
            normal,
            tangent,
            half_width,
            half_height,
            slot: 5.0,
            opacity,
            variant: density,
        };
        push_ring(
            &mut self.blood_ring,
            MAX_BLOOD_DECALS,
            ClippedDecalEntry {
                decal,
                vertices,
                indices,
            },
        );
        true
    }
}

/// Evaluates the reference blood coverage and drying curves with the density response
/// used by `shaders/decals.wgsl`.
#[must_use]
pub fn eval_blood_coverage(
    alpha: f32,
    age_sec: f32,
    opacity: f32,
    radial_uv_dist: f32,
    density: f32,
) -> f32 {
    let a = alpha.clamp(0.0, 1.0);
    if a < 1.0 / 255.0 {
        return 0.0;
    }
    let a = a.powf(1.0 - 0.2 * density.clamp(0.0, 1.0));
    let age = age_sec.max(0.0);
    let aging = age < 10.0 || opacity < 0.98;
    if !aging {
        let steady = ((a - 0.86) * 6.25).clamp(0.0, 1.0);
        return steady * steady;
    }
    let spread =
        (age * (25.0 / 3.0) + (a.powf(0.2) - 1.0) * 24.0 - radial_uv_dist * 2.0).clamp(0.0, 1.0);
    let dry_t = ((age - 2.0) * 0.125 - a + 1.0).clamp(0.0, 1.0);
    let dry_val = smoothstep(0.0, 1.0, dry_t) * (1.0 + (1.0 - opacity.clamp(0.0, 1.0)) * 0.2);
    let wet_lo = ((a - 1.0 + spread) / (spread + 0.01)).clamp(0.0, 1.0);
    let wet = wet_lo + (a - wet_lo) * spread;
    let cov_base = ((wet - (dry_val * 0.86).clamp(0.0, 1.0))
        / (1.01 - (dry_val * 0.85).clamp(0.0, 1.0)))
    .clamp(0.0, 1.0);
    cov_base * cov_base
}

fn blood_surface_tangent(normal: Vec3, direction: Vec3, angle: f32) -> Vec3 {
    let n = normal.normalize_or_zero();
    let mut t = direction - n * direction.dot(n);
    if t.length_squared() < 0.01 {
        t = Vec3::NEG_Y - n * Vec3::NEG_Y.dot(n);
    }
    if t.length_squared() < 0.01 {
        t = Vec3::X - n * Vec3::X.dot(n);
    }
    let t = t.normalize_or_zero();
    let b = n.cross(t).normalize_or_zero();
    (t * angle.cos() + b * angle.sin()).normalize_or_zero()
}
