//! Incendiary particle children emitted from the live inferno footprint.

use std::f32::consts::TAU;

use glam::Vec3;

use super::{
    GroundFireSystem,
    math::{
        FireRng, emission_count, emission_time, fire_curve, fire_step_damping, flame_seed,
        gas_alpha_reference, lerp, smoothstep, srgb_u8_to_linear,
    },
    types::{
        FIRE_MOTION_STEP, FireOrientation, FireParticle, FireShaderKind, FireSheetId, FireSite,
        GOLDEN_STEP, GroundFireInput,
    },
};
use crate::decals_gpu::WorldCollisionBvh;

const MAX_PARENTS: usize = 350;
const MAX_SURFACES: usize = 250;
const MAX_CHILDREN: usize = 450;
const CENTER_LIFETIME: &[(f32, f32, f32)] = &[
    (20.0, 0.6, 0.071_961),
    (26.568_533, 1.072_68, 0.043_333),
    (35.0, 1.25, 0.021_031),
];
const CENTER_FRAMES: &[(f32, f32, f32)] = &[(0.0, 0.0, 1.000_431), (0.999_57, 1.0, -0.011_505)];
const CENTER_END: &[(f32, f32, f32)] = &[
    (7.0, 1.0, -0.594_708),
    (7.109_667, 0.934_78, -0.974_915),
    (7.365_263, 0.643_9, -1.754_35),
    (7.5, 0.25, -0.210_767),
];

// The emitter tapers on collection time. Each new patch only contributes
// while its parent is alive. Up to two generations can overlap.
fn fill_ages(
    birth: f32,
    age: f32,
    end: f32,
    rate: f32,
    phase: f32,
) -> impl Iterator<Item = (i32, f32)> {
    let first = emission_count(birth, rate, 6.0);
    let last = (emission_count(age.min(end), rate, 6.0) - first + phase).floor() as i32;
    ((last - 1).max(1)..=last).map(move |cycle| {
        let born = emission_time(first + cycle as f32, phase, rate, 6.0);
        (cycle, age - born)
    })
}

// The parent launches along the snapshot normal before PlaceOnGround
// overwrites that normal. It preserves the previous-position offset. Use
// horizontal spread from the impact for the live footprint's launch axis.
fn center_position(
    mut pos: Vec3,
    normal: Vec3,
    speed: f32,
    origin: Vec3,
    mut elapsed: f32,
) -> Vec3 {
    let damping = fire_step_damping(0.95);
    let spread = (pos - origin).with_y(0.0).normalize_or_zero();
    let mut velocity = spread * 100.0 + normal * Vec3::new(1.0, 0.2, 1.0) * speed;
    while elapsed > 0.0 {
        let force = (origin - pos).normalize_or_zero() * 30.0 + Vec3::Y * 15.0;
        velocity = (velocity * damping + force * FIRE_MOTION_STEP).clamp_length_max(50.0);
        pos += velocity * elapsed.min(FIRE_MOTION_STEP);
        elapsed -= FIRE_MOTION_STEP;
    }
    pos
}

// The filler replicator loops its normalized-age frame curve twice.
// Its domain ends at 0.5, just after the last spline key.
fn spark_frame(t: f32) -> f32 {
    const FRAMES: &[(f32, f32, f32)] = &[
        (0.0, 0.0, 0.453_074),
        (0.126_576, 0.185_84, 2.205_369),
        (0.381_034, 0.840_32, 2.181_514),
        (0.499_785, 1.0, 0.260_258),
    ];
    fire_curve(FRAMES, t % 0.5)
}

fn spark_color_scale(age: f32) -> Vec3 {
    const FIRST: Vec3 = Vec3::new(251.0, 245.0, 236.0);
    const SECOND: Vec3 = Vec3::new(237.0, 205.0, 167.0);
    const THIRD: Vec3 = Vec3::new(225.0, 180.0, 103.0);
    const LAST: Vec3 = Vec3::new(221.0, 133.0, 122.0);
    let t = (age / 8.0).clamp(0.0, 1.0);
    let color = if t < 0.129_199 {
        FIRST.lerp(SECOND, t / 0.129_199)
    } else if t < 0.312_661 {
        SECOND.lerp(THIRD, (t - 0.129_199) / (0.312_661 - 0.129_199))
    } else {
        THIRD.lerp(LAST, (t - 0.312_661) / (1.0 - 0.312_661))
    };
    color.map(srgb_u8_to_linear)
}

#[test]
fn spark_frames_repeat_while_the_collection_changes_color() {
    assert_eq!(spark_frame(0.25), spark_frame(0.75));
    assert_eq!(spark_frame(0.5), 0.0);
    assert_eq!(spark_frame(0.499_9), 1.0);
    assert_eq!(spark_color_scale(0.0).z, srgb_u8_to_linear(236.0));
    assert_eq!(spark_color_scale(8.0).z, srgb_u8_to_linear(122.0));
}

#[cfg(test)]
#[test]
fn late_fire_cells_can_overlap_without_emitting_after_the_taper() {
    assert_eq!(fire_curve(CENTER_LIFETIME, 10.0), 0.6);
    assert_eq!(fire_curve(CENTER_LIFETIME, 44.0), 1.25);
    assert!(fire_curve(CENTER_FRAMES, 0.5) > 0.6);
    let both = fill_ages(1.0, 2.6, 8.0, 0.7, 0.95).collect::<Vec<_>>();
    assert_eq!(both.len(), 2);
    assert!(both[0].1 > 1.4 && both[0].1 < 1.875);
    assert!(both[1].1 > 0.0 && both[1].1 < 0.2);
    assert_eq!(fill_ages(7.0, 7.9, 8.0, 0.7, 0.95).count(), 0);
    let launch = center_position(Vec3::Y * 4.0, Vec3::Y, -80.0, Vec3::X * 50.0, 0.1);
    assert!(launch.y < 4.0 && launch.x < 0.0);
    assert!((launch - Vec3::Y * 4.0).length() <= 5.0);
}

#[derive(Clone, Copy)]
struct Parent {
    pos: Vec3,
    normal: Vec3,
    seed: f32,
    radius: f32,
    coverage: f32,
    strength: f32,
    age: f32,
}

// The authored snapshot is an example patch of fire. Its points cluster
// around individual cells, with opacity falling linearly over one radius.
// Use its radial distribution and scratch radii for the actual demo cells.
fn place_parent(
    site: &FireSite,
    offset: Vec3,
    sites: &[FireSite],
    bvh: Option<&WorldCollisionBvh>,
) -> Option<(Vec3, Vec3)> {
    let candidate = site.pos + offset;
    let (pos, normal) = if let Some(world) = bvh {
        let hit = world.ground_below(candidate, 40.0, 35.0)?;
        let point = hit.point + Vec3::Y * 0.5;
        // A stair riser is passable, a wall between two floors is not.
        let lift = Vec3::Y * 10.0;
        if world.segment_cast(site.pos + lift, point + lift).is_some() {
            return None;
        }
        (point, hit.normal)
    } else {
        (candidate, Vec3::Y)
    };
    // Intersecting footprints share one set of emitters.
    let distance = pos.distance_squared(site.pos);
    if sites
        .iter()
        .any(|other| other.pos != site.pos && other.pos.distance_squared(pos) < distance)
    {
        return None;
    }
    Some((pos, normal))
}

impl GroundFireSystem {
    pub(super) fn emit_incendiary_fill(
        &mut self,
        fire: &GroundFireInput,
        sites: &[FireSite],
        origin: Vec3,
        bvh: Option<&WorldCollisionBvh>,
    ) {
        let mut parents = 0;
        let mut surfaces = 0;
        let mut sparks = 0;
        let mut centers = 0;
        // Interleave sites so the cap doesn't drop a whole side of the fire.
        for layer in 0..60 {
            for site in sites {
                if parents >= MAX_PARENTS {
                    return;
                }
                let age = fire.age_sec - site.birth;
                if age <= 0.0 {
                    continue;
                }
                let seed = flame_seed(site.pos, fire.id, 0xC700 + layer);
                let mut rng = FireRng::new(seed);
                let (reach, coverage, radius) = if let Some(t) = self
                    .filler_template
                    .as_ref()
                    .filter(|t| !t.positions.is_empty())
                {
                    let j = (rng.next() * t.positions.len() as f32) as usize % t.positions.len();
                    let coverage = t.opacity.as_ref().map_or_else(|| rng.next(), |o| o[j]);
                    let radius = t
                        .scratch
                        .as_ref()
                        .map_or((30.0 * coverage).max(10.0), |s| s[j]);
                    (t.radii[j], coverage, radius)
                } else {
                    let coverage = rng.next();
                    (60.0, coverage, (30.0 * coverage).max(10.0))
                };
                let azimuth = rng.next() * TAU;
                let offset =
                    Vec3::new(azimuth.cos(), 0.0, -azimuth.sin()) * (reach * (1.0 - coverage));
                let Some((pos, normal)) = place_parent(site, offset, sites, bvh) else {
                    continue;
                };
                parents += 1;
                let p = Parent {
                    pos,
                    normal,
                    seed,
                    radius,
                    coverage,
                    strength: site.strength,
                    age,
                };
                if surfaces < MAX_SURFACES && age > surfaces as f32 / 300.0 {
                    self.emit_fill_surface(p);
                    surfaces += 1;
                }
                // Continuous emitters have independent phases. A new site must
                // not spawn every child simultaneously on its first frame.
                let spark_phase = rng.next();
                let center_phase = rng.next();
                // InheritFromParentParticles uses separate random draws for
                // position and radius. Reusing the position's own scratch
                // value leaves only the smallest cards around the rim.
                let mut inherited_radius = || {
                    self.filler_template
                        .as_ref()
                        .and_then(|template| template.scratch.as_deref())
                        .and_then(|sizes| sizes.get((rng.next() * sizes.len() as f32) as usize))
                        .copied()
                        .unwrap_or(radius)
                };
                let spark = Parent {
                    radius: inherited_radius(),
                    ..p
                };
                let center = Parent {
                    radius: inherited_radius(),
                    ..p
                };
                for (cycle, elapsed) in fill_ages(
                    site.birth,
                    fire.age_sec,
                    fire.duration_sec * 0.95,
                    0.75,
                    spark_phase,
                ) {
                    if sparks == MAX_CHILDREN {
                        break;
                    }
                    let mut particle = FireRng::new((seed + cycle as f32 * GOLDEN_STEP).fract());
                    sparks += usize::from(self.emit_fill_spark(
                        spark,
                        elapsed,
                        fire.age_sec,
                        origin,
                        &mut particle,
                    ));
                }
                for (cycle, elapsed) in fill_ages(
                    site.birth,
                    fire.age_sec,
                    fire.duration_sec,
                    0.7,
                    center_phase,
                ) {
                    if centers == MAX_CHILDREN {
                        break;
                    }
                    let mut particle =
                        FireRng::new((seed + cycle as f32 * GOLDEN_STEP + 0.5).fract());
                    centers += usize::from(self.emit_fill_center(
                        center,
                        elapsed,
                        fire.age_sec,
                        origin,
                        &mut particle,
                    ));
                }
            }
        }
    }

    fn emit_fill_surface(&mut self, p: Parent) {
        let seqs = &self.seq_pool.incendiary_surface;
        if seqs.is_empty() {
            return;
        }
        let mut rng = FireRng::new(p.seed);
        let seq = &seqs[(rng.next() * seqs.len() as f32) as usize % seqs.len()];
        let t = (p.age / lerp(0.25, 1.5, rng.next())).fract();
        let size = p.radius.max(25.0) * 0.85;
        let tint = rng.next();
        let red = srgb_u8_to_linear(lerp(255.0, 85.0, tint));
        let green_blue = srgb_u8_to_linear(lerp(255.0, 80.0, tint));
        self.particles.push(FireParticle {
            pos_world: p.pos + p.normal * 3.0,
            width: size,
            height: size,
            roll_rad: std::f32::consts::FRAC_PI_2 + lerp(-0.26, 0.26, rng.next()),
            color: [red, green_blue, green_blue, p.strength * p.coverage],
            sheet: FireSheetId::IncendiarySurface,
            shader_kind: FireShaderKind::IncendiarySurface,
            frame: seq.single((0.5 * rng.next() + t).fract()),
            orientation: FireOrientation::Surface { normal: p.normal },
            extra: 0.0,
            angular_radius: size,
        });
    }

    fn emit_fill_spark(
        &mut self,
        p: Parent,
        elapsed: f32,
        age: f32,
        origin: Vec3,
        rng: &mut FireRng,
    ) -> bool {
        let seqs = &self.seq_pool.incendiary_sparks;
        let t = elapsed / lerp(1.0, 2.0, ((p.radius - 20.0) / 10.0).clamp(0.0, 1.0));
        if seqs.is_empty() || !(0.0..1.0).contains(&t) {
            return false;
        }
        let seq = &seqs[(rng.next() * seqs.len() as f32) as usize % seqs.len()];
        let tint = rng.next();
        let bias = t / (1.0 + (1.0 / 0.6 - 2.0) * (1.0 - t));
        let gain = lerp(
            2.0,
            1.0,
            ((p.pos.distance(origin) - 15.0) / 85.0).clamp(0.0, 1.0),
        );
        let size = p.radius * gain * 0.1 * 8.0 * lerp(0.5, 1.2, bias);
        let scale = spark_color_scale(age);
        let alpha = p.strength
            * (1.0 - smoothstep(0.8, 1.0, t))
            * (1.0 - smoothstep(0.9, 1.0, t))
            * (8.0 - age).clamp(0.0, 1.0);
        self.particles.push(FireParticle {
            pos_world: p.pos + p.normal * 4.0,
            width: size,
            height: size,
            roll_rad: 0.0,
            color: [
                srgb_u8_to_linear(lerp(240.0, 169.0, tint)) * scale.x,
                srgb_u8_to_linear(lerp(170.0, 163.0, tint)) * scale.y,
                srgb_u8_to_linear(lerp(124.0, 147.0, tint)) * scale.z,
                alpha,
            ],
            sheet: FireSheetId::IncendiarySparks,
            shader_kind: FireShaderKind::IncendiarySparks,
            frame: seq.sample(spark_frame(t)),
            orientation: FireOrientation::Billboard,
            extra: gas_alpha_reference(age),
            angular_radius: size,
        });
        true
    }

    fn emit_fill_center(
        &mut self,
        p: Parent,
        elapsed: f32,
        age: f32,
        origin: Vec3,
        rng: &mut FireRng,
    ) -> bool {
        let seqs = &self.seq_pool.incendiary_center;
        let distance = p.pos.distance(origin);
        let distance_scale = lerp(1.5, 0.85, ((distance - 60.0) / 90.0).clamp(0.0, 1.0));
        let initial_radius = p.radius * distance_scale;
        let lifetime = lerp(0.75, 1.5, rng.next())
            * fire_curve(CENTER_LIFETIME, initial_radius)
            * lerp(0.75, 1.0, ((distance - 25.0) / 225.0).clamp(0.0, 1.0));
        if seqs.is_empty() || elapsed < 0.0 || elapsed >= lifetime {
            return false;
        }
        let t = elapsed / lifetime;
        let seq = &seqs[(rng.next() * seqs.len() as f32) as usize % seqs.len()];
        let radius = (initial_radius * 0.75 * lerp(0.6, 1.0, smoothstep(0.0, 1.0, t)))
            .clamp(10.0, 55.0)
            * fire_curve(CENTER_END, age)
            * 1.1;
        let intensity = lerp(0.392_157, 0.588_235, rng.next())
            * lerp(0.588_235, 0.8, rng.next())
            * smoothstep(0.0, lerp(0.1, 0.15, rng.next()), t)
            * (1.0 - smoothstep(0.75, 0.95, t))
            * (1.0 - smoothstep(0.75, 1.0, t))
            * p.strength;
        let speed = lerp(-75.0, -100.0, rng.next());
        let start = p.pos + p.normal * 4.0 + Vec3::Y * lerp(-5.0, 2.0, rng.next());
        self.particles.push(FireParticle {
            pos_world: center_position(start, p.normal, speed, origin, elapsed),
            width: radius,
            height: radius,
            roll_rad: lerp(-60.0, 90.0, rng.next()).to_radians(),
            color: [1.0, 1.0, 1.0, intensity],
            sheet: FireSheetId::IncendiaryOutline,
            shader_kind: FireShaderKind::IncendiaryCenter,
            frame: seq.sample(fire_curve(CENTER_FRAMES, t) * lerp(0.9, 1.0, rng.next())),
            orientation: FireOrientation::Billboard,
            extra: 0.0,
            angular_radius: radius,
        });
        true
    }
}
