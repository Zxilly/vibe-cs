use glam::Vec3;

use super::{
    GroundFireSystem,
    math::{
        FireRng, fire_curve, fire_movement, fire_step_damping, gas_alpha_reference, hash01, lerp,
        smoothstep, srgb_u8_to_linear,
    },
    types::{
        FIRE_MOTION_STEP, FireOrientation, FireParticle, FireShaderKind, FireSheetId, GOLDEN_STEP,
        GroundFireInput, IGNITION_BURST_FRAMES, IGNITION_SPRAY_FRAMES, MOLOTOV_GAS_FRAMES,
        MOLOTOV_ORIGIN_FRAMES,
    },
};
use crate::decals_gpu::WorldCollisionBvh;

// The burst travels away from the contact along the reflected trajectory.
// Flattening the incoming vector makes the fireball run down the stairs.
fn impact_axes(velocity: Option<[f32; 3]>, normal: Vec3, seed: f32) -> (Vec3, Vec3, Vec3) {
    let tangent = normal.any_orthonormal_vector();
    let (sin, cos) = (seed * std::f32::consts::TAU).sin_cos();
    let fallback = tangent * cos + normal.cross(tangent) * sin;
    let forward = velocity
        .map(crate::camera::source_to_world)
        .and_then(|v| (v - 2.0 * v.dot(normal).min(0.0) * normal).try_normalize())
        .unwrap_or(fallback);
    let side = normal.cross(forward).try_normalize().unwrap_or(fallback);
    (forward, side, forward.cross(side))
}

fn sphere_offset(rng: &mut FireRng) -> Vec3 {
    let height = 2.0 * rng.next() - 1.0;
    let (sin, cos) = (std::f32::consts::TAU * rng.next()).sin_cos();
    let radial = (1.0 - height * height).sqrt();
    Vec3::new(radial * cos, height, -radial * sin) * rng.next().cbrt()
}

// CreateWithinSphereTransform uses the impact basis for speed. Its
// InitialVelocityNoise operator, on the other hand, has no local transform.
fn burst_initial(rng: &mut FireRng, forward: Vec3, up: Vec3) -> (Vec3, Vec3) {
    let offset = sphere_offset(rng) * 0.5;
    let speed = forward * lerp(50.0, 250.0, rng.next()) + up * (60.0 * rng.next());
    (offset, speed)
}

#[cfg(test)]
#[test]
fn burst_spawn_volume_and_launch_velocity_follow_the_impact() {
    let mut rng = FireRng::new(0.37);
    let (forward, _, up) = impact_axes(Some([4.0, 3.0, -2.0]), Vec3::Y, 0.0);
    assert!(forward.y > 0.0);
    for _ in 0..64 {
        let (offset, speed) = burst_initial(&mut rng, forward, up);
        assert!(offset.length() <= 0.5);
        assert!((50.0..=250.0).contains(&speed.dot(forward)));
        assert!((0.0..=60.0).contains(&speed.dot(up)));
        assert!((0.0..=1.0).contains(&rng.biased(-0.19)));
    }
}

#[derive(Clone, Copy)]
struct Spray {
    life: f32,
    initial_age: f32,
}

impl Spray {
    // InterpolateRadius acts on the particle. Only RenderSprites applies
    // the additional 3x card scale, while WorldTraceConstraint uses 2x.
    fn radius(self, age: f32) -> f32 {
        let t = self.initial_age + age / self.life;
        8.0 * (1.0 + 0.16 * (self.life - 0.75)) * (1.0 + 4.0 * t)
    }
}

enum ImpactMotion {
    Burst,
    Spray(Spray),
    Debris(FireRng),
}

// Integrate at the same cadence as fire_movement. A straight line from
// spawn to the final position clips a lob into the first object forever.
fn impact_position(
    world: Option<&WorldCollisionBvh>,
    start: Vec3,
    velocity: Vec3,
    age: f32,
    gravity: f32,
    mut motion: ImpactMotion,
) -> Vec3 {
    let damping = fire_step_damping(match motion {
        ImpactMotion::Burst => 0.95,
        ImpactMotion::Spray(_) => 0.88,
        ImpactMotion::Debris(_) => 0.925,
    });
    let Some(world) = world else {
        return start
            + velocity * fire_movement(age, 1.0, 0.0, damping)
            + Vec3::Y * fire_movement(age, 0.0, gravity, damping);
    };
    let mut pos = start;
    let mut velocity = velocity;
    let mut remaining = age;
    while remaining > 0.0 {
        let dt = remaining.min(FIRE_MOTION_STEP);
        velocity = velocity * damping + Vec3::Y * (gravity * FIRE_MOTION_STEP);
        let movement = velocity * dt;
        let radius = match &motion {
            ImpactMotion::Spray(s) => 2.0 * s.radius(age - remaining + dt),
            _ => 0.0,
        };
        if let Some(hit) = world.raycast(pos, movement, movement.length() + radius) {
            // Stop at contact along the trace. A growing card may already
            // overlap its receiver, so never snap back through the emitter.
            pos += movement.normalize_or_zero() * (hit.t - radius).max(0.0);
            match &mut motion {
                ImpactMotion::Burst => {
                    pos += hit.normal * 0.5;
                    break;
                }
                ImpactMotion::Spray(_) => {
                    let normal = hit.normal * velocity.dot(hit.normal);
                    velocity = (velocity - normal) * 0.1 - normal * 0.5;
                    if velocity.length_squared() < 150.0 * 150.0 {
                        break;
                    }
                }
                ImpactMotion::Debris(rng) => {
                    // Deflect around the reflection without scattering into the wall.
                    pos += hit.normal * 0.01;
                    let reflected = velocity.reflect(hit.normal);
                    let perturbed = reflected.normalize_or_zero() + sphere_offset(rng) * 0.2;
                    let outward = perturbed - hit.normal * perturbed.dot(hit.normal).min(0.0);
                    velocity = outward.normalize_or_zero() * (0.85 * reflected.length());
                }
            }
        } else {
            pos += movement;
        }
        remaining -= dt;
    }
    pos
}

#[cfg(test)]
#[test]
fn spray_hits_the_wall_at_its_particle_radius_and_stays_there() {
    let world = super::tests::floor_and_wall_bvh();
    let spray = Spray {
        life: 1.0,
        initial_age: 0.0,
    };
    assert!((spray.radius(0.25) - 16.64).abs() < 1e-4);
    let sample = |age| {
        impact_position(
            Some(&world),
            Vec3::Y * 20.0,
            Vec3::NEG_Z * 100.0,
            age,
            0.0,
            ImpactMotion::Spray(spray),
        )
    };
    let stopped = sample(0.125);
    assert!(stopped.z < 0.0 && stopped.z >= -22.0 + 2.0 * spray.radius(0.0));
    assert_eq!(stopped, sample(0.375));
}

#[cfg(test)]
#[test]
fn impact_debris_rebounds_and_replays_the_same_scatter_on_seek() {
    let world = super::tests::floor_and_wall_bvh();
    let sample = |age| {
        impact_position(
            Some(&world),
            Vec3::Y * 20.0,
            Vec3::NEG_Z * 400.0,
            age,
            -1250.0,
            ImpactMotion::Debris(FireRng::new(0.3)),
        )
    };
    let later = sample(0.14);
    let after_wall = sample(0.07);
    assert!(after_wall.z > -22.0 && after_wall.z < -12.0);
    assert!(later.z > after_wall.z + 10.0);
    assert!(sample(0.3).y > 0.0);
    assert_eq!(later, sample(0.14));
}

// Both child emitters use 10 - 0.5 * t particles per second. The gas
// emitter also fades in over the first second. Inverting the cumulative
// counts keeps the spawn times independent of the output frame rate.
fn origin_count(t: f32, gas: bool) -> f32 {
    if gas && t < 1.0 {
        return t * t * (5.0 - t / 6.0);
    }
    t * (10.0 - 0.25 * t) - if gas { 59.0 / 12.0 } else { 0.0 }
}

fn origin_birth(cycle: i32, gas: bool) -> f32 {
    let c = cycle as f32;
    if gas && c < origin_count(1.0, true) {
        // Only the first four gas particles are in the cubic part.
        let mut t = (c * 0.2).sqrt();
        for _ in 0..2 {
            t -= (origin_count(t, true) - c) / (t * (10.0 - 0.5 * t));
        }
        return t;
    }
    let count = c + if gas { 59.0 / 12.0 } else { 0.0 };
    2.0 * count / (10.0 + (100.0 - count).sqrt())
}

#[cfg(test)]
#[test]
fn independent_flame_and_gas_births_survive_a_seek() {
    assert_eq!(origin_count(1.0, false).floor(), 9.);
    assert_eq!(origin_count(1.0, true).floor(), 4.);
    for gas in [false, true] {
        let mut previous = 0.0;
        for cycle in 1..=65 {
            let time = origin_birth(cycle, gas);
            assert!(time > previous);
            assert!((origin_count(time, gas) - cycle as f32).abs() < 1e-5);
            previous = time;
        }
    }
}

fn spark_tint(age: f32) -> Vec3 {
    const STOPS: [(f32, Vec3); 5] = [
        (0.0, Vec3::new(251.0, 245.0, 236.0)),
        (0.258_398, Vec3::new(228.0, 171.0, 163.0)),
        (0.622_739, Vec3::new(237.0, 203.0, 140.0)),
        (0.829_457, Vec3::new(237.0, 205.0, 167.0)),
        (1.0, Vec3::new(226.0, 161.0, 161.0)),
    ];
    let t = (age / 8.0).clamp(0.0, 1.0);
    let i = STOPS.partition_point(|&(a, _)| a < t).max(1);
    let (a, lo) = STOPS[i - 1];
    let (b, hi) = STOPS[i];
    lo.lerp(hi, (t - a) / (b - a)).map(srgb_u8_to_linear)
}

impl GroundFireSystem {
    /// Impact particles start before the ground field has built up.
    pub(super) fn emit_incendiary_impact(
        &mut self,
        fire: &GroundFireInput,
        origin: Vec3,
        bvh: Option<&WorldCollisionBvh>,
    ) {
        let age = fire.age_sec;
        let seed = hash01(fire.id as u32 ^ 0xC710);
        let strength = fire.alpha.clamp(0.0, 1.0);
        let normal = bvh
            .and_then(|mesh| mesh.ground_below(origin, 2.0, 8.0))
            .map_or(Vec3::Y, |hit| hit.normal);
        let (forward, side, up) = impact_axes(fire.impact_velocity, normal, seed);
        // molotov_explosion_child_fireball2 grows six cards from radii
        // of 2..4 by a factor of 21 with a radius bias of 0.8.
        let bursts = &self.seq_pool.ct_ignition_burst;
        if !bursts.is_empty() {
            for i in 0..6 {
                let mut rng = FireRng::new((seed + i as f32 * GOLDEN_STEP).fract());
                let (offset, launch) = burst_initial(&mut rng, forward, up);
                let seq = &bursts[(rng.next() * bursts.len() as f32) as usize % bursts.len()];
                let life = lerp(0.5, 1.5, rng.biased(-0.19));
                let t = age / life;
                if t >= 1.0 {
                    continue;
                }
                let noise = crate::camera::source_to_world([
                    lerp(20.0, 80.0, rng.next()),
                    lerp(-100.0, 100.0, rng.next()),
                    100.0 * rng.next(),
                ]);
                let size =
                    lerp(2.0, 4.0, rng.biased(-0.105_263)) * (1.0 + 20.0 * t / (0.25 + 0.75 * t));
                let alpha = strength * ((life - age) / lerp(0.3, 0.4, rng.next())).min(1.0);
                self.particles.push(FireParticle {
                    pos_world: impact_position(
                        bvh,
                        origin + normal * 0.5 + offset,
                        launch + noise,
                        age,
                        15.0,
                        ImpactMotion::Burst,
                    ),
                    width: size,
                    height: size,
                    roll_rad: 0.0,
                    color: [1.0, 1.0, 1.0, alpha],
                    sheet: FireSheetId::CtIgnitionBurst,
                    shader_kind: FireShaderKind::CtIgnitionBurst,
                    frame: seq.sample(fire_curve(IGNITION_BURST_FRAMES, t)),
                    orientation: FireOrientation::Billboard,
                    extra: 0.0,
                    angular_radius: size,
                });
            }
        }

        // incen_explosion_child_sprays advances the initial age up to
        // a quarter-cycle, then shifts from blue-green to amber at 350 ms.
        let gas = &self.seq_pool.incendiary_gas;
        if !gas.is_empty() {
            for i in 0..10 {
                let mut rng = FireRng::new((seed + 0.31 + i as f32 * GOLDEN_STEP).fract());
                // CreateWithinSphereTransform, PositionOffset and PositionWarp
                // act on the whole initial path before the normal impulse.
                let (sin, cos) = (rng.next() * std::f32::consts::TAU).sin_cos();
                let radial = (side.cross(normal) * cos + side * sin) * rng.next().sqrt();
                let launch = forward * (500.0 * rng.next())
                    + side * lerp(-250.0, 250.0, rng.next())
                    + up * (350.0 * rng.next());
                let start = origin
                    + radial
                    + side.cross(normal) * lerp(-10.0, 10.0, rng.next())
                    + side * lerp(-10.0, 10.0, rng.next())
                    + normal * lerp(2.0, 5.0, rng.next());
                let roll_rad = lerp(-45.0, 45.0, rng.next()).to_radians();
                let count = gas.len().min(4);
                let seq = &gas[(rng.next() * count as f32) as usize % count];
                let life = lerp(0.75, 1.5, rng.biased(-0.210_526));
                // NormalOffset adds world +Z to the default +Z particle
                // normal without normalizing it before VelocityFromNormal.
                let velocity = launch + Vec3::Y * (2.0 * lerp(50.0, 100.0, rng.next()));
                let spray = Spray {
                    life,
                    initial_age: 0.25 * rng.next(),
                };
                let t = age / life + spray.initial_age;
                if t >= 1.0 {
                    continue;
                }
                let frame = fire_curve(IGNITION_SPRAY_FRAMES, t) * lerp(0.75, 1.25, rng.next());
                let gravity = -450.0 + lerp(-250.0, 250.0, rng.next());
                let radius = 3.0 * spray.radius(age);
                let alpha = strength
                    * smoothstep(0.0, 0.1, t)
                    * smoothstep(0.0, 0.2, t)
                    * (1.0 - smoothstep(0.5, 1.0, t))
                    * (1.0 - smoothstep(0.65, 1.0, t));
                // The second REPLACE lookup uses collection age. Carry both
                // weights so the billboard's angular fade scales them equally.
                let warmth = ((age - 0.35) / 0.25).clamp(0.0, 1.0);
                let reference = fire_curve(
                    &[
                        (0.0, 0.202, 1.237_935),
                        (0.267_607, 0.533_28, 0.687_673),
                        (1.0, 0.420_16, -2.008_89),
                    ],
                    t,
                );
                self.particles.push(FireParticle {
                    pos_world: impact_position(
                        bvh,
                        start,
                        velocity,
                        age,
                        gravity,
                        ImpactMotion::Spray(spray),
                    ),
                    width: radius,
                    height: radius,
                    roll_rad,
                    color: [warmth, 0.0, 1.0 - warmth, alpha],
                    sheet: FireSheetId::IncendiaryGas,
                    shader_kind: FireShaderKind::CtIgnitionSpray,
                    frame: seq.sample(frame.min(1.0)),
                    orientation: FireOrientation::Billboard,
                    extra: 1.0 - reference,
                    angular_radius: radius,
                });
            }
        }
        self.emit_impact_sparks(origin, age, seed, strength);
        self.emit_impact_debris(fire, origin, [forward, side, up], bvh);
    }

    fn emit_impact_debris(
        &mut self,
        fire: &GroundFireInput,
        origin: Vec3,
        [forward, side, up]: [Vec3; 3],
        bvh: Option<&WorldCollisionBvh>,
    ) {
        // explosion_molotov_ground_debris uses a separate instantaneous
        // emitter. Its random strength is shared by the entire burst.
        let age = fire.age_sec;
        let flecks = &self.seq_pool.impact_flecks;
        if age >= 1.0 || flecks.is_empty() {
            return;
        }
        let seed = hash01(fire.id as u32 ^ 0xC711);
        let count = (8.0 * lerp(0.25, 1.0, seed)).round() as usize;
        for i in 0..count {
            let mut rng = FireRng::new((seed + i as f32 * GOLDEN_STEP).fract());
            let start = origin + sphere_offset(&mut rng);
            let launch = forward * lerp(300.0, 500.0, rng.next())
                + side * lerp(-300.0, 300.0, rng.next())
                + up * 150.0;
            let t = age / lerp(0.5, 1.0, rng.next());
            if t >= 1.0 {
                continue;
            }
            // InterpolateRadius starts only halfway through the flight.
            let u = (2.0 * t - 1.0).max(0.0);
            let shrink = u / (1.0 + (1.0 / 0.3 - 2.0) * (1.0 - u));
            let radius = 2.0 * lerp(0.5, 1.0, rng.biased(-0.052_632)) * (1.0 - shrink);
            let angle = std::f32::consts::TAU * rng.next();
            let seq = &flecks[(rng.next() * flecks.len() as f32) as usize % flecks.len()];
            let spin = lerp(-30.0, 30.0, rng.next());
            let green = srgb_u8_to_linear(lerp(160.0, 96.0, rng.next())) * srgb_u8_to_linear(128.0);
            let gravity = lerp(-1000.0, -1500.0, rng.next());
            self.particles.push(FireParticle {
                pos_world: impact_position(
                    bvh,
                    start,
                    launch,
                    age,
                    gravity,
                    ImpactMotion::Debris(rng),
                ),
                width: radius,
                height: radius,
                roll_rad: angle + age * spin,
                color: [0.0, green, 0.0, fire.alpha.clamp(0.0, 1.0)],
                sheet: FireSheetId::ImpactFlecks,
                shader_kind: FireShaderKind::ImpactDebris,
                frame: seq.single(t),
                orientation: FireOrientation::Billboard,
                extra: 0.0,
                angular_radius: 0.0,
            });
        }
    }

    fn emit_impact_sparks(&mut self, origin: Vec3, age: f32, seed: f32, strength: f32) {
        // explosion_incen_ground_splash07a emits twice, 100 ms apart.
        const FRAMES: &[(f32, f32, f32)] = &[
            (0.0, 0.0, 2.809),
            (0.152_453, 0.42824, 1.399_744),
            (0.594_566, 0.83224, 0.674_605),
            (1.0, 1.0, 0.413_779),
        ];
        let sparks = &self.seq_pool.incendiary_sparks;
        if sparks.is_empty() {
            return;
        }
        for i in 0..8 {
            let elapsed = age - if i < 4 { 0.0 } else { 0.1 };
            let mut rng = FireRng::new((seed + 0.52 + i as f32 * GOLDEN_STEP).fract());
            let t = elapsed / lerp(0.8, 1.0, rng.next());
            if !(0.0..1.0).contains(&t) {
                continue;
            }
            let count = sparks.len().min(3);
            let seq = &sparks[(rng.next() * count as f32) as usize % count];
            let angle = rng.next() * std::f32::consts::TAU;
            let speed = lerp(30.0, 200.0, rng.next());
            let z = rng.next();
            let sideways = speed * (1.0 - z * z).sqrt();
            let damping = fire_step_damping(0.95);
            let reach = fire_movement(elapsed, sideways, 0.0, damping);
            let rise = fire_movement(
                elapsed,
                speed * z + lerp(60.0, 150.0, rng.next()),
                -400.0,
                damping,
            );
            let size = lerp(48.0, 56.0, rng.next()) * (0.5 + t) * 1.3;
            let tint = rng.next();
            let alpha = lerp(0.454_902, 0.517_647, rng.next())
                * strength
                * smoothstep(0.0, 0.1, t)
                * (1.0 - smoothstep(lerp(0.25, 0.5, rng.next()), 1.0, t));
            let warm = srgb_u8_to_linear(lerp(153.0, 165.0, tint));
            self.particles.push(FireParticle {
                pos_world: origin
                    + Vec3::new(angle.cos() * reach, rise - 10.0, angle.sin() * reach),
                width: size,
                height: size,
                roll_rad: angle,
                color: [
                    warm,
                    warm,
                    srgb_u8_to_linear(lerp(103.0, 135.0, tint)),
                    alpha,
                ],
                sheet: FireSheetId::IncendiarySparks,
                shader_kind: FireShaderKind::CtIgnitionSparks,
                // explosion_incen_ground_splash07a disables frame blending
                // and its motion vector input in both sprite passes.
                frame: seq.single(fire_curve(FRAMES, t)),
                orientation: FireOrientation::Billboard,
                extra: 0.0,
                angular_radius: size,
            });
        }
    }

    pub(super) fn emit_incendiary_origin(
        &mut self,
        fire: &GroundFireInput,
        origin_world: Vec3,
        age: f32,
        life: f32,
        atten: f32,
        bvh: Option<&WorldCollisionBvh>,
    ) {
        let damping = fire_step_damping(0.8);
        let end = age.min(life * 0.9).min(10.0);
        let sparks = &self.seq_pool.incendiary_sparks;
        let spark_color = spark_tint(age);
        for gas in [false, true] {
            let seqs = if gas {
                &self.seq_pool.incendiary_gas
            } else {
                &self.seq_pool.incendiary_fire
            };
            if seqs.is_empty() {
                continue;
            }
            let seed = hash01(fire.id as u32 ^ if gas { 0xC703 } else { 0xC701 });
            let latest = origin_count(end, gas).floor() as i32;
            for cycle in (1..=latest).rev() {
                let born = origin_birth(cycle, gas);
                let elapsed = age - born;
                if elapsed >= 1.5 {
                    break;
                }
                let mut rng = FireRng::new((seed + cycle as f32 * GOLDEN_STEP).fract());
                let life_sec = if gas {
                    lerp(0.75, 1.5, born.min(1.0))
                } else {
                    lerp(0.75, 1.35, rng.next().powf(1.0 / (1.0 - 0.052_632)))
                };
                let t = elapsed / life_sec;
                if !(0.0..1.0).contains(&t) {
                    continue;
                }

                let azimuth = rng.next() * std::f32::consts::TAU;
                let dist =
                    lerp(5.0, 40.0, ((born - 2.0) / 6.0).clamp(0.0, 1.0)) * rng.next().sqrt();
                let sample = origin_world + Vec3::new(azimuth.cos(), 0.0, -azimuth.sin()) * dist;
                let floor = if let Some(world) = bvh {
                    let Some(hit) = world.ground_below(sample, 30.0, 34.0) else {
                        continue;
                    };
                    hit.point
                } else {
                    sample
                };
                let size_curve = [
                    (if gas { 0.193_858 } else { 0.199_674 }, 1.0, -4.509_1),
                    (0.492_225, 0.288_64, -0.577_116),
                    (0.903_327, 0.0, 0.036_77),
                ];
                let initial = if gas {
                    lerp(24.0, 55.0, (born / 0.65).min(1.0))
                } else {
                    lerp(28.0, 45.0, rng.next())
                } * lerp(0.35, 1.0, fire_curve(&size_curve, born / life));
                let bias = if gas { 0.75 } else { 0.8 };
                let eased = t / (1.0 + (1.0 / bias - 2.0) * (1.0 - t));
                let radius = initial
                    * if gas {
                        lerp(0.8, 1.2, eased)
                    } else {
                        lerp(0.9, 1.25, eased)
                    };
                // Both children use float-component gravity (all zero);
                // the unused literal vector contains a stale Z of 150.
                let rise = fire_movement(elapsed, rng.next() * 20.0, 0.0, damping);
                let offset = if gas { 16.0 } else { 5.0 };
                let pos = floor + Vec3::Y * (offset + 0.1 * initial + rise);
                let roll = lerp(-24.0, 24.0, born.min(1.0)).to_radians();
                let alpha = if gas {
                    lerp(0.784_314, 0.980_392, rng.next())
                } else {
                    lerp(0.470_588, 0.588_235, rng.next())
                };
                let fade = if gas {
                    smoothstep(0.0, 0.25, t) * (1.0 - smoothstep(0.75, 1.0, t))
                } else {
                    1.0 - smoothstep(0.75, 1.0, t)
                };
                let opacity = atten * alpha * fade;
                let upper = if gas {
                    Vec3::new(231.0, 215.0, 202.0)
                } else {
                    Vec3::new(235.0, 172.0, 95.0)
                };
                let tint = Vec3::new(244.0, 237.0, 208.0)
                    .lerp(upper, rng.next())
                    .map(srgb_u8_to_linear);
                let scale = if gas {
                    Vec3::new(255.0, 238.0, 199.0).map(srgb_u8_to_linear)
                } else {
                    Vec3::ONE
                };
                let index = (rng.next() * seqs.len() as f32) as usize % seqs.len();
                let curve = if gas {
                    MOLOTOV_GAS_FRAMES
                } else {
                    MOLOTOV_ORIGIN_FRAMES
                };
                let progress = fire_curve(curve, t);
                let particle = FireParticle {
                    pos_world: pos,
                    width: radius,
                    height: radius,
                    roll_rad: roll,
                    color: (tint * scale).extend(opacity).to_array(),
                    sheet: if gas {
                        FireSheetId::IncendiaryGas
                    } else {
                        FireSheetId::IncendiaryOutline
                    },
                    shader_kind: if gas {
                        FireShaderKind::IncendiaryGas
                    } else {
                        FireShaderKind::IncendiaryFlame
                    },
                    frame: seqs[index].sample(progress),
                    orientation: FireOrientation::Billboard,
                    extra: gas_alpha_reference(age),
                    angular_radius: radius,
                };
                // flame01a has a second renderer on the same particle.
                if !gas && !sparks.is_empty() {
                    self.particles.push(FireParticle {
                        color: (tint * spark_color).extend(opacity).to_array(),
                        sheet: FireSheetId::IncendiarySparks,
                        shader_kind: FireShaderKind::IncendiaryFlameSparks,
                        frame: sparks[index % sparks.len()].sample(progress),
                        ..particle.clone()
                    });
                }
                self.particles.push(particle);
            }
        }
    }
}
