use glam::{EulerRot, Quat, Vec3};
use vibe_cs_source_assets::{NativeParticleEmitter, NativeSpriteSequence, NativeTrail};

use super::super::{
    ambient_particle_styles::{VpcfLayer, VpcfPlayback, VpcfSnapshotPoint, VpcfSpawn},
    ambient_particle_vpcf::{
        Mulberry32, ambient_seed_of, ambient_srgb_to_linear, sample_range, sample_spawn_point,
        sample_vec_range,
    },
};
use crate::camera::source_to_world;

// Replay policy, not a recovered particle-system clock. The previous sample must
// be one simulation step away even on repeated frames and arbitrary seeks.
const HZ: f32 = 64.0;
const DT: f32 = 1.0 / HZ;

pub(super) struct Simulation {
    layer: VpcfLayer,
    origin: Vec3,
    rotation: Quat,
    scale: Vec3,
    tint: Vec3,
    snapshot: Vec<VpcfSnapshotPoint>,
    seed: u32,
    life: [f32; 2],
    tick: Option<u64>,
    particles: Vec<Particle>,
    pub(super) capacity: usize,
}

struct Particle {
    position: Vec3,
    prev_pos: Vec3,
    velocity: Vec3,
    age: f32,
    life: f32,
    duration: Option<f32>,
    radius: f32,
    rgb: Vec3,
    alpha_sample: f32,
    sequence: u32,
    reversed_yaw: bool,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub(super) struct TrailInstance {
    points: [[f32; 4]; 4],
    color: [f32; 4],
    frames: [[f32; 4]; 2],
    // frame weight, blend control, feather distances
    controls: [f32; 4],
    // V scale/offset, tail alpha, address bits
    texture: [f32; 4],
}

impl Simulation {
    pub(super) fn live_count(&self) -> u32 {
        self.particles.len() as u32
    }

    pub(super) fn new(
        emitter: &NativeParticleEmitter,
        playback: &VpcfPlayback,
        index: usize,
    ) -> Option<Self> {
        let layer = &playback.layers[index];
        let trail = layer.trail.as_ref()?;
        let life = layer.life?;
        let rate = trail
            .varying_rate
            .map_or_else(|| layer.rate.unwrap_or(0.0), |r| r[1])
            + layer.noise.as_ref().map_or(0.0, |n| n.output[1]);
        let expected = layer.initial.unwrap_or(0.0) + rate.max(0.0) * life[1];
        let capacity = layer
            .max_particles
            .unwrap_or(expected.ceil())
            .min(expected.ceil()) as usize;
        if capacity == 0 || life[1] <= 0.0 || layer.radius.is_none() {
            return None;
        }
        let cp = playback
            .control_points
            .as_ref()
            .and_then(|points| points.get(&layer.spawn_control_point.unwrap_or(0)));
        let origin = cp.map_or(emitter.position, |p| p.value);
        let [pitch, yaw, roll] = cp
            .and_then(|p| p.angles)
            .unwrap_or(emitter.angles)
            .map(f32::to_radians);
        let key = format!("{}/{origin:?}/{index}", emitter.effect_name);
        Some(Self {
            layer: layer.clone(),
            origin: origin.into(),
            rotation: Quat::from_euler(EulerRot::ZYX, yaw, pitch, roll),
            scale: emitter.scale.into(),
            tint: emitter.tint.into(),
            snapshot: playback.snapshot.clone().unwrap_or_default(),
            seed: (ambient_seed_of(&key) * 4_294_967_296.0) as u32,
            life,
            tick: None,
            particles: Vec::new(),
            capacity,
        })
    }

    fn births(&self, tick: u64, rng: &mut Mulberry32) -> usize {
        let layer = &self.layer;
        let trail = layer.trail.as_ref().unwrap();
        let time = tick as f32 * DT;
        let mut rate = layer.rate.unwrap_or(0.0);
        if !trail.bursts.is_empty() {
            rate = trail
                .bursts
                .iter()
                .map(|&[period, width, peak]| peak * ((width - time % period) * HZ).clamp(0.0, 1.0))
                .sum();
        } else if let Some(range) = trail.varying_rate {
            rate = sample_range(range, rng.next_f32()).max(0.0);
        }
        if let Some(noise) = &layer.noise {
            let x = (time
                + noise.offset
                + self.seed as f32 / 4_294_967_296.0
                    * super::super::ambient_particle_styles::AMBIENT_NOISE_SEED_STRIDE)
                * noise.scale;
            let hash = |v: f32| {
                let h = (v * 127.1).sin() * 43758.547;
                h - h.floor()
            };
            let t = x - x.floor();
            let w = t * t * t * (t * (t * 6.0 - 15.0) + 10.0);
            rate += sample_range(
                noise.output,
                sample_range([hash(x.floor()), hash(x.floor() + 1.0)], w),
            );
        }
        let initial = if tick == 0 {
            layer.initial.unwrap_or(0.0) as usize
        } else {
            0
        };
        let count =
            if layer.noise.is_some() || trail.varying_rate.is_some() || !trail.bursts.is_empty() {
                (rate.max(0.0) * DT + rng.next_f32()) as usize
            } else {
                let per_tick = f64::from(rate * DT);
                (((tick + 1) as f64 * per_tick).floor() - (tick as f64 * per_tick).floor()) as usize
            };
        count.saturating_add(initial).min(self.capacity)
    }

    fn spawn(&self, rng: &mut Mulberry32) -> Particle {
        let layer = &self.layer;
        let trail = layer.trail.as_ref().unwrap();
        let mut random = || rng.next_f32();
        let point = if matches!(layer.spawn, Some(VpcfSpawn::Snapshot)) {
            self.snapshot
                .get((random() * self.snapshot.len() as f32) as usize)
        } else {
            None
        };
        let mut local = point.map_or_else(
            || sample_spawn_point(layer.spawn.as_ref(), [0.0; 3], &mut random),
            |p| p.position.into(),
        );
        let offset = layer
            .offset
            .map_or(Vec3::ZERO, |[lo, hi]| sample_vec_range(lo, hi, &mut random));
        if layer.local_offset {
            local += offset;
        }
        let mut pos = self.origin + self.rotation * (local * self.scale);
        if !layer.local_offset {
            pos += offset;
        }
        let position = source_to_world(pos.to_array());
        let speed = layer
            .velocity
            .map_or(Vec3::ZERO, |[lo, hi]| sample_vec_range(lo, hi, &mut random));
        let velocity = source_to_world((self.rotation * speed).to_array());
        let radius = point.filter(|p| p.radius > 0.0).map_or_else(
            || sample_range(layer.radius.unwrap(), random()),
            |p| p.radius,
        );
        let [lo, hi] = layer.color.unwrap_or([[1.0; 4]; 2]);
        let mix = random();
        let rgb = Vec3::from_array(std::array::from_fn(|i| sample_range([lo[i], hi[i]], mix)))
            * self.tint
            * point.map_or(Vec3::ONE, |p| p.color.into());
        // Share the random draws, not the first renderer's modulation, with bloom.
        let alpha_sample = random();
        let [min, max] = trail.sequence.map(u32::from);
        Particle {
            position,
            prev_pos: position,
            velocity,
            age: 0.0,
            life: sample_range(self.life, random()),
            duration: trail.duration.map(|r| sample_range(r, random())),
            radius: radius * self.scale.abs().max_element(),
            rgb,
            alpha_sample,
            sequence: min + (random() * (max.max(min) - min + 1) as f32) as u32,
            reversed_yaw: trail
                .yaw
                .is_some_and(|r| sample_range(r, random()).to_radians().cos() < 0.0),
        }
    }

    pub(super) fn advance(&mut self, time: f32) {
        let target = (time * HZ) as u64;
        let window = (self.life[1] * HZ).ceil() as u64;
        let start = match self.tick {
            Some(last) if last <= target && target - last <= window => last,
            _ => {
                self.particles.clear();
                target.saturating_sub(window)
            }
        };
        let gravity = source_to_world(self.layer.gravity.unwrap_or_default());
        let damping = (-self.layer.drag.unwrap_or_default() * DT).exp();
        for tick in start..target {
            let seed = self.seed ^ (tick as u32).wrapping_mul(0x9e37_79b9);
            let mut rng = Mulberry32::from_seed(f64::from(seed) / 4_294_967_296.0);
            let count = self.births(tick, &mut rng);
            for _ in 0..count {
                let particle = self.spawn(&mut rng);
                self.particles.push(particle);
            }
            self.particles.retain_mut(|p| {
                p.age += DT;
                p.prev_pos = p.position;
                p.position += (p.velocity + gravity * (0.5 * DT)) * DT;
                p.velocity = (p.velocity + gravity * DT) * damping;
                p.age < p.life
            });
            if self.particles.len() > self.capacity {
                self.particles.drain(..self.particles.len() - self.capacity);
            }
        }
        self.tick = Some(target);
    }

    pub(super) fn pack(
        &self,
        layer: &VpcfLayer,
        sequences: &[NativeSpriteSequence],
        out: &mut Vec<TrailInstance>,
    ) {
        let trail = layer.trail.as_ref().unwrap();
        let tint = Vec3::from_array(layer.color_scale.unwrap_or([1.0; 3]));
        let light = trail.self_illum.unwrap_or(1.0) * trail.overbright.unwrap_or(1.0);
        for p in &self.particles {
            let fraction = p.age / p.life;
            let radius = p.radius * sample_range(layer.radius_scale.unwrap_or([1.0; 2]), fraction);
            let Some(points) = p.points(trail, radius) else {
                continue;
            };
            let [r, g, b] = ambient_srgb_to_linear((p.rgb * tint).to_array());
            let a = layer
                .alpha
                .map_or(1.0, |range| sample_range(range, p.alpha_sample));
            let alpha = a * trail
                .fade_out
                .filter(|d| *d > 0.0)
                .map_or(1.0, |d| ((1.0 - fraction) / d).min(1.0));
            let sequence = sequences
                .iter()
                .find(|s| s.id == p.sequence)
                .or_else(|| sequences.first());
            let (frames, weight) = sequence.map_or(([[0.0, 0.0, 1.0, 1.0]; 2], -1.0), |s| {
                let clock = if trail.fit_lifetime {
                    fraction * s.total_time
                } else {
                    p.age
                };
                sheet_frames(s, clock * trail.animation_rate.unwrap_or(1.0))
            });
            let [scale, offset] = trail.scale_offset_v;
            let (scale, offset) = if trail.flip_uv_based_on_pitch_yaw && p.reversed_yaw {
                (-scale, offset + scale)
            } else {
                (scale, offset)
            };
            let feather = matches!(
                trail.feathering_mode.as_deref(),
                Some(
                    "PARTICLE_DEPTH_FEATHERING_ON_OPTIONAL"
                        | "PARTICLE_DEPTH_FEATHERING_ON_REQUIRED"
                )
            );
            out.push(TrailInstance {
                points,
                color: [r * light, g * light, b * light, alpha],
                frames,
                controls: [
                    weight,
                    f32::from(!layer.additive),
                    trail.feathering_min_dist.unwrap_or_default(),
                    if feather {
                        trail.feathering_max_dist.unwrap_or_default()
                    } else {
                        0.0
                    },
                ],
                texture: [
                    scale,
                    offset,
                    trail.tail_alpha_scale.unwrap_or(1.0),
                    f32::from(trail.clamp_v) + 2.0 * f32::from(trail.clamp_uv),
                ],
            });
        }
    }
}

impl Particle {
    // particles.dll 0x2d4a37 and 0x345fbd..0x3461a6. No field 10 in the
    // edge graphs: retain the measured displacement without a fabricated duration.
    fn points(&self, trail: &NativeTrail, radius: f32) -> Option<[[f32; 4]; 4]> {
        let delta = self.position - self.prev_pos;
        let distance = delta.length().max(f32::EPSILON);
        let fade = if trail.length_fade_in_time > 0.0 {
            (self.age / trail.length_fade_in_time).min(1.0)
        } else {
            1.0
        };
        let time = self.duration.map_or(1.0, |duration| {
            if trail.ignore_dt {
                duration
            } else {
                duration / DT
            }
        });
        let length = (trail.length_scale * time * distance * fade)
            .min(trail.max_length)
            .max(trail.min_length);
        let width = radius.min(length * trail.constrain_radius_to_length_ratio);
        if delta == Vec3::ZERO || width <= 0.0 {
            return None;
        }
        let axis = delta * distance.recip() * length;
        Some(
            [-2.0, -1.0, 0.0, 1.0]
                .map(|offset| (self.position + axis * offset).extend(width).to_array()),
        )
    }
}

fn sheet_frames(sequence: &NativeSpriteSequence, time: f32) -> ([[f32; 4]; 2], f32) {
    let mut remaining = if sequence.clamp {
        time.clamp(0.0, sequence.total_time)
    } else {
        time.rem_euclid(sequence.total_time)
    };
    let frames = &sequence.frames;
    let last = frames.len() - 1;
    for (i, frame) in frames.iter().enumerate() {
        if remaining < frame.duration {
            let next = if i < last {
                i + 1
            } else if sequence.clamp {
                last
            } else {
                0
            };
            return (
                [frame.uncropped, frames[next].uncropped],
                remaining / frame.duration,
            );
        }
        remaining -= frame.duration;
    }
    ([frames[last].uncropped; 2], 0.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use vibe_cs_source_assets::NativeSpriteFrame;

    #[test]
    fn trail_preserves_last_displacement_at_rest_and_across_seeks() {
        let ambient = super::super::tests::trail_ambient();
        let emitter = &ambient.emitters[0];
        let mut playback = super::super::parse_particle_playback(emitter);
        for layer in &mut playback.layers {
            layer.gravity = Some([0.0, 0.0, -HZ]);
            layer.trail.as_mut().unwrap().duration = None;
        }
        let mut sim = Simulation::new(emitter, &playback, 0).unwrap();
        let packed = |sim: &Simulation| {
            let mut instances = Vec::new();
            for layer in &playback.layers {
                sim.pack(layer, &[], &mut instances);
            }
            instances
        };
        sim.advance(DT);
        let previous = sim.particles[0].position;
        sim.advance(2.0 * DT);
        let p = &sim.particles[0];
        assert_eq!(p.velocity, Vec3::ZERO);
        assert_eq!(p.prev_pos, previous);
        let expected = packed(&sim);
        assert_eq!(expected.len(), 2);
        assert_eq!(expected[0].points[1][..3], previous.to_array());
        assert_eq!(expected[0].points[2][..3], p.position.to_array());
        assert_eq!(expected[0].points, expected[1].points);
        assert_eq!(expected[0].texture[..2], [-1.0, 1.0]);
        assert_eq!(expected[1].texture[..2], [1.0, 0.0]);
        sim.advance(2.0 * DT);
        assert_eq!(packed(&sim), expected);
        sim.advance(3.0);
        assert_eq!(sim.live_count(), 0);
        sim.advance(2.0 * DT);
        assert_eq!(packed(&sim), expected);
    }

    #[test]
    fn ambient_sheet_respects_frame_durations_terminal_frame_and_loop() {
        let a = [0.0, 0.0, 0.5, 1.0];
        let b = [0.5, 0.0, 1.0, 1.0];
        let mut seq = NativeSpriteSequence {
            id: 4,
            clamp: false,
            total_time: 3.0,
            frames: [(a, 1.0), (b, 2.0)]
                .map(|(uv, duration)| NativeSpriteFrame {
                    duration,
                    cropped: uv,
                    uncropped: uv,
                })
                .into(),
        };
        assert_eq!(sheet_frames(&seq, 2.0), ([b, a], 0.5));
        assert_eq!(sheet_frames(&seq, 3.25), ([a, b], 0.25));
        seq.clamp = true;
        assert_eq!(sheet_frames(&seq, 4.0), ([b, b], 0.0));
        seq.frames[1].duration = 0.0;
        seq.total_time = 1.0;
        assert_eq!(sheet_frames(&seq, 1.0), ([b, b], 0.0));
    }
}
