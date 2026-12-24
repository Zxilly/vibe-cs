use glam::Vec3;
use vibe_cs_source_assets::{MuzzleLayer, ParticleProfile};

use super::{
    CombatFxSystem,
    geometry::{
        biased_range, hash_bits, hash01, ortho_basis, particle_curve, profile_drag,
        profile_gravity_y, profile_rgb, profile_size_pair, range_sample, sprite_color, vpcf_drag,
        vpcf_rgb_to_linear,
    },
    tracers::{is_pistol_item, is_smg_item, is_sniper_item, is_suppressed_shot},
    types::{
        ActiveParticle, DynamicPointLight, FireEvent, FlashExposure, ImpactEvent, MuzzleTrail,
        SheetId, TrailTime,
    },
};
use crate::decals_gpu::SurfaceMaterialKind;

mod sparks;

// Startup particles with a position lock that starts after expiry travel
// from the firing pose. Other flashes are rebuilt at the live socket.
fn leaves_muzzle(profile: &ParticleProfile) -> bool {
    profile
        .position_lock_start
        .zip(profile.life)
        .is_some_and(|(start, life)| start >= life[1])
}

fn detached_burst(profile: &ParticleProfile) -> bool {
    profile.initial_particles.is_some() && leaves_muzzle(profile)
}

/// Weapon emitters are created on the first frame that presents a shot. A
/// replay seek must recover that same clock without a previous render. The
/// small relative tolerance covers rounding at integral frame boundaries.
pub(crate) fn weapon_frame_start(age_sec: f32, frame_sec: f32) -> f32 {
    if frame_sec == 0. {
        return age_sec;
    }
    let frames = age_sec / frame_sec;
    (frames + frames * (2. * f32::EPSILON)).floor() * frame_sec
}

/// Only advance the first simulation step of the presented frame. The
/// viewmodel can be captured more slowly than a VPCF allows a step to run.
fn muzzle_step(profile: &ParticleProfile, frame_sec: f32) -> f32 {
    profile.max_sim_time.map_or(0., |step| step.min(frame_sec))
}

// A minimum-frame muzzle system advances by its short opening step between
// the first two images. Later steps run at capture cadence. Without this
// hold, 30 Hz playback skips the visible half of the SMG fire sheet.
fn opening_hold(profile: &ParticleProfile, frame_sec: f32) -> f32 {
    profile
        .min_sim_time
        .map_or(0., |first| (frame_sec - first).max(0.))
}

/// Initial particles are present before the first update. The detached
/// primary flash has m_nMinimumFrames = 1, so its maximum simulation time
/// can shorten the first two updates. Later frames take the full interval.
/// Return the elapsed simulation time and time still withheld on a live step.
fn burst_clock(graph: &ParticleProfile, start: f32, frame_sec: f32) -> (f32, f32) {
    let Some(limit) = graph.max_sim_time else {
        return (start, 0.);
    };
    let step = |age: f32| {
        if age + frame_sec > limit {
            (limit - age).max(graph.min_sim_time.unwrap_or(0.))
        } else {
            frame_sec
        }
    };
    let first = step(0.);
    let hold = (frame_sec - step(first)).max(0.);
    (first + start - start.min(hold), (hold - start).max(0.))
}

fn manual_frame(
    profile: &ParticleProfile,
    fraction: f32,
    seed: u32,
    frame_rate: f32,
) -> Option<[f32; 2]> {
    let frame = if let Some([start, end]) = profile.frame_remap {
        // Remap graphs use the random initializer as the input coordinate.
        // The alternate pistol and all beam cards retain this two-stage
        // mapping from the authored VPCF.
        let x = if let Some([min, max]) = profile.frame_random {
            // The uniform provider draws a 12-bit fraction. Its value is
            // already normalized, even on steam with a 0..5 input range.
            let random = (hash01(seed ^ 0x38) * 4096.).floor() / 4096.;
            min + random * (max - min)
        } else {
            fraction
        };
        start + x * (end - start)
    } else if let Some([min, max]) = profile.frame_random {
        // Glock's primary card has no remap stage. Keep its random draw as
        // the actual atlas start rather than squeezing it through an
        // unrelated 0.5..0.7 interval.
        let x = (hash01(seed ^ 0x38) * 4096.).floor() / 4096.;
        min + x * (max - min)
    } else {
        return None;
    };
    Some([frame, frame_rate])
}

fn pistol_card_color(profile: &ParticleProfile, seed: u32) -> [f32; 3] {
    let [lo, hi] = profile
        .color
        .unwrap_or([[255.; 3]; 2])
        .map(Vec3::from_array);
    let tint = Vec3::from_array(profile.render_tint.unwrap_or([255.; 3])) / 255.;
    // RandomColor and the renderer tint each round to a packed byte.
    let rgb = (lo.lerp(hi, hash01(seed)).round() * tint).round();
    (sprite_color(rgb) * profile.overbright.unwrap_or(1.)).to_array()
}

// The two renderers share the particle's alpha and alpha2, but each applies
// its own renderer scale and overbright to the submitted sprite.
fn bloom_ratio(profile: &ParticleProfile) -> f32 {
    let base = profile.overbright.unwrap_or(1.) * profile.alpha_scale.unwrap_or(1.);
    if base > 0. {
        profile.bloom_overbright.unwrap_or(0.) * profile.bloom_alpha_scale.unwrap_or(1.) / base
    } else {
        0.
    }
}

// Group 2 of uweapon_muzzleflash_subm keeps two of beam, spark and AUG beam.
// Use a different digit of the shot seed than the primary flash selector.
fn omitted_child(seed: u32) -> u32 {
    (seed / 3) % 3
}

// The Deagle and R8 have their own parents despite sharing pistol tracers.
fn uses_pistol_children(item: Option<u32>) -> bool {
    item.is_some_and(|id| is_pistol_item(id) && !matches!(id, 1 | 64))
}

fn pistol_alternate(seed: u32) -> bool {
    !seed.is_multiple_of(2)
}

// C_INIT_RandomSequence writes particle attribute 9. Draw it independently:
// reducing the particle ID modulo the atlas length would cycle through all
// four sheets in the same order on every burst.
fn muzzle_sequence(seed: u32) -> u32 {
    hash_bits(seed ^ 9)
}

/// Beam particles move back along the barrel, leaving a tapered trail ahead
/// of it. An unattached beam keeps its firing pose even before the delayed
/// emitter turns on, which can take multiple high-frame-rate samples.
fn append_muzzle_beam(
    out: &mut Vec<ActiveParticle>,
    ev: &FireEvent,
    graph: &ParticleProfile,
    frame_sec: f32,
) {
    let (Some(trail), Some([min, max])) = (&graph.trail, graph.velocity) else {
        return;
    };
    let start = weapon_frame_start(ev.age_sec, frame_sec);
    let hold = opening_hold(graph, frame_sec);
    // A detached beam is integrated from a single spawn, including its
    // negative pre-birth age. A locked beam is sampled at the current socket.
    let advance = start
        - if leaves_muzzle(graph) {
            hold
        } else {
            hold.min(start)
        };
    let age =
        advance + muzzle_step(graph, frame_sec) - graph.birth_times.first().copied().unwrap_or(0.);
    let Some(lifetime) = graph.life.filter(|life| age < life[1]) else {
        return;
    };
    if age < 0. && !leaves_muzzle(graph) {
        return;
    }
    let center = ev.pov.map_or(ev.muzzle_pos_world, |p| p.position);
    let axis = ev.pov.map_or(ev.muzzle_forward, |p| p.axis);
    let projection = ev.pov.map_or(1., |p| p.radius_scale);
    let radius_scale = ev.pov.map_or(1., |_| graph.pov_radius_scale.unwrap_or(1.));
    let trail_scale = ev.pov.map_or(1., |_| trail.pov_time_scale);
    let offset = graph.local_offset.map_or(0., |v| v[0][0]);
    let project = |local: Vec3| {
        axis * local.x + (ev.muzzle_up * local.z - ev.muzzle_right * local.y) * projection
    };
    let tint =
        |rgb| (sprite_color(Vec3::from_array(rgb)) * graph.overbright.unwrap_or(1.)).to_array();
    let [r, g, b] = tint(trail.head_color);
    let tail = tint(trail.tail_color);
    let [start, end, bias] = graph.growth.unwrap_or([1., 1., 0.5]);
    for i in 0..trail.count {
        let seed = ev.seed.wrapping_add(113 + i * 97);
        let life = biased_range(lifetime, graph.life_bias, seed);
        if age >= life {
            continue;
        }
        let mut local = Vec3::X * offset;
        let mut velocity = Vec3::X * range_sample(None, [min[0], max[0]], seed ^ 0x82);
        if let Some(ring) = trail.ring {
            // RingWave increments the orbit counter before placing a particle.
            // Positive Source pitch rotates local forward down towards -Z.
            let angle = std::f32::consts::TAU * (i + 1) as f32 / ring.particles_per_orbit;
            let (sin, cos) = angle.sin_cos();
            let (sp, cp) = ring.pitch_degrees.to_radians().sin_cos();
            let outward = Vec3::new(cp * cos, sin, -sp * cos);
            local += outward * ring.initial_radius;
            velocity += outward * range_sample(graph.speed, [0.; 2], seed);
        }
        let vel = project(velocity);
        let speed = velocity.length();
        // C_INIT_InitFloatCollection replaces each SMG beam's trail time
        // with one common draw. The axial AUG and Deagle beams draw separately.
        let time_seed = if trail.shared_time { ev.seed } else { seed };
        let duration = biased_range(
            graph.trail_time.unwrap_or([0.; 2]),
            graph.trail_time_bias,
            time_seed ^ 0x5A,
        ) * trail_scale;
        let radius = biased_range(
            graph.radius.unwrap_or([1.; 2]),
            graph.radius_bias,
            seed ^ 0x39,
        ) * radius_scale
            * projection;
        out.push(ActiveParticle {
            pos: center + project(local) + vel * age,
            vel,
            age,
            life,
            size_start: radius * start,
            size_end: radius * end,
            growth_bias: bias,
            color: [r, g, b, range_sample(graph.alpha, [1.; 2], seed ^ 0x36)],
            sheet: SheetId::MuzzleBeam,
            additive: true,
            seq_seed: muzzle_sequence(seed),
            fade_out_sec: graph.fade_out.map(|range| range_sample(None, range, seed)),
            manual_frame: manual_frame(graph, 0., seed, graph.frame_ramp.unwrap_or(0.)),
            velocity_streak: duration,
            muzzle_trail: Some(MuzzleTrail {
                bloom_layers: Some(trail.bloom_layers.clone()),
                radius_taper: trail.radius_taper,
                tail_color: tail,
                time: TrailTime::Ramp(trail.time_ramp),
                length_fade_in: 0.,
                max_size: None,
                time_limits: [
                    trail.min_length / speed,
                    graph.max_trail_length.unwrap_or(f32::INFINITY) / speed,
                ],
            }),
            pov_overlay: ev.pov.is_some(),
            ..Default::default()
        });
    }
}

impl CombatFxSystem {
    fn muzzle_profile_id(&self, item: Option<u32>, pov: bool, seed: u32) -> Option<&'static str> {
        // Demo packets omit the cosmetic RNG. Pick from the authored child
        // groups with the same stable seed on every redraw of a shot.
        Some(if item == Some(1) && pov {
            "muzzleDeaglePov"
        } else if item.is_some_and(is_smg_item) {
            // uweapon_muzzleflash_subm group 1 selects one of three systems.
            match seed % 3 {
                0 => return None,
                1 => "muzzleSmg",
                _ => "muzzleSmgAlternate",
            }
        } else if item.is_some_and(is_sniper_item) {
            "muzzleSniper"
        } else if item.is_some_and(is_pistol_item) {
            "muzzlePistol"
        } else if item == Some(7)
            && !seed.is_multiple_of(3)
            && self.profiles.get("muzzleAlternate").is_some()
        {
            "muzzleAlternate"
        } else {
            "muzzleRifle"
        })
    }

    /// Sample the socket on the same clock as its particle system. Detached
    /// bursts retain the firing pose. Locked pistol and SMG effects follow the
    /// weapon, including their short opening step before recoil.
    pub(crate) fn muzzle_pose_age(
        &self,
        item: Option<u32>,
        seed: u32,
        age_sec: f32,
        frame_sec: f32,
    ) -> Option<f32> {
        let start = weapon_frame_start(age_sec, frame_sec);
        // Group 1 may select the empty graph, but group 2 still emits beams.
        let smg = item.is_some_and(is_smg_item);
        let id = self
            .muzzle_profile_id(item, true, seed)
            .or_else(|| smg.then_some("muzzleAugBeam"))?;
        let profile = self.profiles.get(id)?;
        let life = profile.life?[1];
        if detached_burst(profile) {
            return (burst_clock(profile, start, frame_sec).0 < life).then_some(0.);
        }
        // A longer-lived child may still be attached after the primary
        // pistol cards expire. The beam has a delayed first particle.
        if uses_pistol_children(item) && start >= life {
            if pistol_alternate(seed)
                && let Some(alt) = self.profiles.get("muzzlePistolAlternate")
                && start < alt.life?[1]
            {
                let hold = opening_hold(alt, frame_sec);
                return (hold > 0.).then_some((start - hold).max(0.));
            }
            let beam = self.profiles.get("muzzlePistolBeam")?;
            let hold = opening_hold(beam, frame_sec);
            let age = (start - hold).max(0.);
            let born = beam.birth_times.first().copied()?;
            return (hold > 0. && age + muzzle_step(beam, frame_sec) - born < beam.life?[1])
                .then_some(age);
        }
        let hold = opening_hold(profile, frame_sec);
        let age = (start - hold).max(0.);
        let locked = smg && age < life || id == "muzzlePistol" && start < life;
        (locked && hold > 0.).then_some(age)
    }

    fn spawn_flash_cards(&mut self, ev: &FireEvent, capture_frame_sec: f32, id: &str) {
        let item = ev.weapon_item_def;
        let ak = item == Some(7);
        let smg = item.is_some_and(is_smg_item);
        let profile = self.profiles.get(id);
        let pistol = matches!(id, "muzzlePistol" | "muzzlePistolAlternate");
        let frame_start = weapon_frame_start(ev.age_sec, capture_frame_sec);
        // The extra pistol graph draws its own collection length and six
        // sequences, independent of those on the permanent primary graph.
        let shot_seed = if id == "muzzlePistolAlternate" {
            hash_bits(ev.seed)
        } else {
            ev.seed
        };
        let life = profile.and_then(|p| p.life).unwrap_or([0.05; 2]);
        let fwd = ev.muzzle_forward.normalize_or_zero();
        let origin = ev.pov.map_or(ev.muzzle_pos_world, |p| p.position);
        let sprite_axis = ev.pov.map_or(fwd, |p| p.axis);
        let right = ev.muzzle_right.normalize_or_zero();
        let up = ev.muzzle_up.normalize_or_zero();

        let burst = profile.filter(|p| detached_burst(p));
        let authored = profile.filter(|_| burst.is_some() || smg || pistol);
        let (age, visible_start, exposure) = if let Some(graph) = burst {
            let (age, hold) = burst_clock(graph, frame_start, capture_frame_sec);
            (age, age, FlashExposure::Detached { hold })
        } else if let Some(graph) = authored.filter(|p| p.fade_out_absolute) {
            let step = muzzle_step(graph, capture_frame_sec);
            (
                frame_start + step,
                frame_start,
                FlashExposure::Locked {
                    step,
                    hold: opening_hold(graph, capture_frame_sec),
                },
            )
        } else {
            (frame_start, frame_start, FlashExposure::Instant)
        };
        if visible_start < life[1] && (burst.is_none() || ev.newly_emitted) {
            // The primary flash distributes its capped burst along local X.
            // Keep the sequence stable across seeks and paused redraws.
            let count = profile
                .and_then(|p| p.max_particles)
                .unwrap_or(3)
                .clamp(1, 16);
            let count = burst
                .and_then(|p| p.initial_particles)
                .map_or(count, |n| n.min(count));
            let number_curve = authored.and_then(|p| p.collection_curve.as_deref());
            let [start, end, bias] = authored.and_then(|p| p.growth).unwrap_or([1., 1., 0.5]);
            let flashes = if burst.is_some() {
                &mut self.particles
            } else {
                &mut self.muzzle_flashes
            };
            let [near, far] = profile
                .and_then(|p| p.offset)
                .unwrap_or([[1.5, 0., 0.], [7.5, 0., 0.]])
                .map(Vec3::from_array);
            let length = range_sample(
                profile.and_then(|p| p.collection_scale),
                [0.5, 1.0],
                shot_seed ^ 0x21,
            );
            let curve = profile.and_then(|p| p.radius_curve.as_deref());
            let renderer_scale = profile.and_then(|p| p.radius_scale).unwrap_or(1.);
            let projected_scale = ev.pov.map_or(1., |p| {
                p.radius_scale
                    * authored
                        .and_then(|graph| graph.pov_radius_scale)
                        .unwrap_or(1.)
            });
            // uweapon_muzflsh_ak47_fps sets the local scale in CP5.x.
            let scale = if ak && ev.pov.is_some() && curve.is_some() {
                0.35
            } else {
                1.0
            };
            let fade = profile
                .filter(|p| p.fade_out_absolute)
                .and_then(|p| p.fade_out);
            let velocity = profile.and_then(|p| p.velocity).map(|[a, b]| [a[0], b[0]]);
            let drag = profile_drag(profile, 0.);
            let layer = profile.and_then(|p| p.muzzle_layer);
            let muzzle_layer = layer.filter(|layer| match layer {
                MuzzleLayer::Ring(_) => self.pipelines.has_muzzle_ring,
                MuzzleLayer::BloomSteam(_) => self.pipelines.steam_sequence.is_some(),
            });
            // These sprite renderers use the same add-self on the visible
            // and bloom copies. Their overbright and alpha scales differ.
            let gain = 1.
                + profile
                    .filter(|_| muzzle_layer.is_some() || (smg || pistol) && layer.is_none())
                    .and_then(|p| p.add_self)
                    .unwrap_or(0.);
            let alpha2 = ev.pov.map_or(1., |_| {
                authored.and_then(|p| p.pov_alpha2_scale).unwrap_or(1.)
            });
            let travel_time = if drag > 0. {
                -(-drag * age).exp_m1() / drag
            } else {
                age
            };
            for i in 0..count {
                let seed = shot_seed.wrapping_add(i * 97);
                let life = biased_range(
                    life,
                    profile.and_then(|p| p.life_bias),
                    if authored.is_some() { seed } else { shot_seed },
                );
                if visible_start >= life {
                    continue;
                }
                let fraction = length
                    * number_curve.map_or(i as f32 / count as f32, |knots| {
                        particle_curve(knots, i as f32)
                    });
                let speed = range_sample(velocity, [0.; 2], seed ^ 0x81);
                // C_INIT_RemapScalarToVector is in the barrel basis. The SMG
                // alternate has a lateral and vertical offset as well as X.
                let offset = near.lerp(far, fraction);
                let lateral =
                    (up * offset.z - right * offset.y) * ev.pov.map_or(1., |p| p.radius_scale);
                let displacement = sprite_axis * (offset.x + speed * travel_time) + lateral;
                let radius = biased_range(
                    profile.and_then(|p| p.radius).unwrap_or([1.0, 1.5]),
                    profile.and_then(|p| p.radius_bias),
                    seed,
                ) * renderer_scale
                    * curve.map_or(1., |knots| particle_curve(knots, fraction))
                    * scale
                    * projected_scale;
                let color = match profile {
                    Some(p) if pistol => pistol_card_color(p, seed ^ 0x53),
                    _ => profile_rgb(profile, [2.4, 1.8, 0.72], seed ^ 0x53),
                }
                .map(|c| c * gain);
                let alpha = range_sample(profile.and_then(|p| p.alpha), [0.24, 0.59], seed ^ 0x13)
                    * alpha2
                    * authored.and_then(|p| p.alpha_scale).unwrap_or(1.);
                let roll = range_sample(
                    authored.and_then(|p| p.roll_degrees),
                    [0., 360.],
                    seed ^ 0x22,
                );
                flashes.push(ActiveParticle {
                    age,
                    pos: origin + displacement * scale,
                    vel: sprite_axis * speed * scale,
                    life,
                    size_start: radius * start,
                    size_end: radius * end,
                    growth_bias: bias,
                    roll: roll.to_radians(),
                    color: [color[0], color[1], color[2], alpha],
                    sheet: if id == "muzzleAlternate" {
                        SheetId::MuzzleAlternate
                    } else if layer.is_some() || (authored.is_some() || ak) && curve.is_some() {
                        SheetId::MuzzleFire
                    } else if i == 0 {
                        SheetId::MuzzleFlame
                    } else if i % 2 == 1 {
                        SheetId::MuzzleFire
                    } else {
                        SheetId::MuzzleAlternate
                    },
                    additive: true,
                    // The pistol sprite uses the scene depth test and has no
                    // soft-intersection depth texture in its colour pass.
                    soft_depth: if ev.pov.is_some() || pistol { 0. } else { 5. },
                    bloom_ratio: profile.map_or(1., bloom_ratio),
                    bloom_lighten: profile.and_then(|p| p.bloom_lighten) == Some(true),
                    muzzle_layer,
                    seq_seed: muzzle_sequence(seed),
                    fade_out_sec: fade.map(|range| range_sample(Some(range), range, seed)),
                    exposure,
                    // The Glock/pistol primary graph samples one random
                    // starting card directly. Keep that start in the authored
                    // range for the short burst instead of advancing into the
                    // atlas tail. Alternate cards and Deagle keep their
                    // authored ramp.
                    manual_frame: profile.and_then(|p| {
                        // Varying uniform providers issue one scalar for four
                        // particles. Sequence, colour and radius stay per card.
                        let frame_seed = if p.frame_random_varying == Some(true) {
                            shot_seed.wrapping_add((i / 4 * 4) * 97)
                        } else {
                            seed
                        };
                        let frame_rate = if id == "muzzlePistol" {
                            0.
                        } else {
                            p.frame_ramp.unwrap_or(0.)
                        };
                        manual_frame(p, fraction, frame_seed, frame_rate)
                    }),
                    barrel_axis: (i == 0 && curve.is_none() && layer.is_none()).then_some(fwd),
                    pov_overlay: ev.pov.is_some(),
                    ..Default::default()
                });
            }
        }
    }

    pub(super) fn spawn_muzzle_fx(&mut self, ev: &FireEvent, capture_frame_sec: f32) {
        let item = ev.weapon_item_def;
        let smg = item.is_some_and(is_smg_item);
        let suppressed = is_suppressed_shot(item, ev.suppressed);
        let pistol = uses_pistol_children(item);
        let fwd = ev.muzzle_forward.normalize_or_zero();
        let origin = ev.pov.map_or(ev.muzzle_pos_world, |p| p.position);
        let sprite_axis = ev.pov.map_or(fwd, |p| p.axis);
        let right = ev.muzzle_right.normalize_or_zero();
        let up = ev.muzzle_up.normalize_or_zero();

        // The light and the sprite share a socket, but only the sprite
        // needs projection into the world camera's field of view.
        // The captured light grid trails the visible muzzle by one output frame.
        let frame_start = weapon_frame_start(ev.age_sec, capture_frame_sec);
        let light_age = frame_start - capture_frame_sec;
        let light_id = if item == Some(1) {
            "muzzleDeagleLight"
        } else if smg {
            "muzzleSmgLight"
        } else if pistol {
            "muzzlePistolLight"
        } else {
            "muzzleLight"
        };
        if !suppressed
            && let Some(light) = self.profiles.get(light_id)
            && let (Some(rgb), Some(radius), Some(scale), Some(intensity), Some(lifetime)) = (
                light.light_color,
                light.radius,
                light.light_radius_scale,
                light.light_intensity,
                light.life,
            )
            && light_age >= -1e-6
            && light_age + 1e-6 < range_sample(Some(lifetime), lifetime, ev.seed)
        {
            let offset = light.local_offset.map_or(Vec3::ZERO, |[a, b]| {
                Vec3::from_array(a).lerp(Vec3::from_array(b), hash01(ev.seed))
            });
            let center = ev.muzzle_pos_world + fwd * offset.x - right * offset.y + up * offset.z;
            // RenderStandardLight multiplies its tint by the colour of the
            // single emitted particle. Keep that draw stable across frames.
            let tint = vpcf_rgb_to_linear(rgb);
            let particle = profile_rgb(Some(light), [1.; 3], ev.seed ^ 0x53);
            let radius_scale = light.radius_scale.unwrap_or(1.)
                * ev.pov.map_or(1., |_| light.pov_radius_scale.unwrap_or(1.));
            self.point_lights.push(DynamicPointLight {
                inverse_square: true,
                center_world: center,
                color: std::array::from_fn(|c| tint[c] * particle[c]),
                radius: range_sample(Some(radius), radius, ev.seed) * scale * radius_scale,
                intensity,
            });
        }
        if !suppressed {
            if let Some(id) = self.muzzle_profile_id(item, ev.pov.is_some(), ev.seed) {
                self.spawn_flash_cards(ev, capture_frame_sec, id);
            }
            if pistol {
                // Group 1 picks empty or fire_alt in addition to fire.
                // Group 2 enables both beam and spark on every shot.
                if pistol_alternate(ev.seed) && self.profiles.get("muzzlePistolAlternate").is_some()
                {
                    self.spawn_flash_cards(ev, capture_frame_sec, "muzzlePistolAlternate");
                }
                if let Some(graph) = self.profiles.get("muzzlePistolBeam") {
                    append_muzzle_beam(&mut self.muzzle_flashes, ev, graph, capture_frame_sec);
                }
            }
        }

        if smg && !suppressed {
            for (index, key) in [(0, "muzzleSmgBeam"), (2, "muzzleAugBeam")] {
                if omitted_child(ev.seed) != index
                    && let Some(profile) = self.profiles.get(key)
                {
                    append_muzzle_beam(&mut self.muzzle_flashes, ev, profile, capture_frame_sec);
                }
            }
        }
        if !ev.newly_emitted {
            return;
        }
        // The Deagle parent always emits the general beam. Its position lock
        // starts after expiry, just like the FPS primary flash.
        if item == Some(1)
            && !suppressed
            && let Some(profile) = self.profiles.get("muzzleDeagleBeam")
        {
            append_muzzle_beam(&mut self.particles, ev, profile, capture_frame_sec);
        }
        let first = self.particles.len();
        // Muzzle smoke wisp.
        let deagle_pov = item == Some(1) && ev.pov.is_some();
        let smoke_prof = self.profiles.get(if deagle_pov {
            "muzzleDeagleSmokePov"
        } else if smg {
            "muzzleSmgSmoke"
        } else {
            "muzzleSmoke"
        });
        let smoke_count = if deagle_pov {
            smoke_prof.and_then(|p| p.max_particles).unwrap_or(3)
        } else if smg {
            3
        } else {
            2
        };
        for i in 0..smoke_count {
            let s = ev.seed.wrapping_add(i * 31);
            let smoke_life = biased_range(
                smoke_prof.and_then(|p| p.life).unwrap_or([0.35, 0.65]),
                smoke_prof.and_then(|p| p.life_bias),
                s ^ 0x33,
            );
            let smoke_alpha = range_sample(smoke_prof.and_then(|p| p.alpha), [0.15, 0.30], s)
                * smoke_prof
                    .and_then(|p| p.alpha2_curve.as_deref())
                    .map_or(1., |curve| particle_curve(curve, i as f32));
            let rgb = profile_rgb(smoke_prof, [0.40, 0.40, 0.40], s);
            let growth = smoke_prof.and_then(|p| p.growth).unwrap_or([1., 2., 0.5]);
            let (size_start, size_end) = smoke_prof
                .and_then(|p| p.radius_curve.as_deref())
                .map_or_else(
                    || profile_size_pair(smoke_prof, [4., 7.], 2., s),
                    |curve| {
                        let radius = particle_curve(curve, i as f32);
                        (radius * growth[0], radius * growth[1])
                    },
                );
            let speed_range = smoke_prof
                .and_then(|p| p.velocity)
                .map_or([50., 350.], |[a, b]| [a[0], b[0]]);
            let normal_speed = smoke_prof
                .and_then(|p| p.speed.zip(p.collection_curve.as_deref()))
                .map_or(0., |([min, max], curve)| {
                    min + (max - min) * particle_curve(curve, i as f32)
                });
            let speed = (range_sample(None, speed_range, s) + normal_speed).min(
                smoke_prof
                    .and_then(|p| p.max_velocity)
                    .unwrap_or(f32::INFINITY),
            );
            let offset = smoke_prof.and_then(|p| p.local_offset).map_or_else(
                || sprite_axis * (4.0 + i as f32 * 5.0),
                |[a, b]| {
                    let component = |axis: usize| {
                        range_sample(None, [a[axis], b[axis]], s ^ (0xA1 + axis as u32))
                    };
                    sprite_axis * component(0) - right * component(1) + up * component(2)
                },
            );
            self.particles.push(ActiveParticle {
                pos: origin + offset,
                vel: fwd * speed,
                gravity: profile_gravity_y(smoke_prof, -40.0),
                drag: profile_drag(smoke_prof, 10.5),
                life: smoke_life,
                size_start,
                size_end,
                growth_bias: growth[2],
                frame_bias: smoke_prof
                    .and_then(|p| p.frame_bias)
                    .map_or(0.5, |p| f32::midpoint(1., p)),
                roll: hash01(s ^ 0x0D) * std::f32::consts::TAU,
                color: [rgb[0], rgb[1], rgb[2], smoke_alpha],
                // subm uses smokeloop_i_0_sc, the same atlas as impact dust.
                sheet: if smg {
                    SheetId::ImpactDust
                } else {
                    SheetId::MuzzleSmoke
                },
                additive: false,
                lit_factor: 0.85,
                soft_depth: 10.0,
                fade_size: smoke_prof.and_then(|p| p.fade_size),
                fade_out_sec: smoke_prof.and_then(|p| {
                    let time = range_sample(Some(p.fade_out?), [0.; 2], s ^ 0x52);
                    Some(if p.fade_out_absolute {
                        time
                    } else {
                        time * smoke_life
                    })
                }),
                seq_seed: if deagle_pov { s % 2 } else { s },
                ..Default::default()
            });
        }

        if let Some(profile) =
            sparks::profile_id(item, suppressed, ev.seed).and_then(|id| self.profiles.get(id))
        {
            sparks::emit(&mut self.particles, ev, profile);
        }

        for particle in &mut self.particles[first..] {
            particle.advance(ev.age_sec);
        }
    }

    pub(super) fn spawn_impact_fx(&mut self, ev: &ImpactEvent) {
        let n = ev.normal_world.normalize_or_zero();
        let n = if n.length_squared() > 0.5 { n } else { Vec3::Y };
        let (t, b) = ortho_basis(n);

        match ev.material {
            SurfaceMaterialKind::Concrete => {
                // Concrete dust driven by `impact_concrete_child_base.vpcf_c` (`impactConcreteBase`):
                // count/life/alpha/colour/drag/normal velocity, with lateral spread + gravity from the
                // sibling `impact_concrete_child_smoke.vpcf_c` (`impactConcrete`).
                let base = self.profiles.get("impactConcreteBase");
                let smoke = self.profiles.get("impactConcrete");
                let count = base
                    .and_then(|p| p.max_particles)
                    .unwrap_or(concrete_base_vpcf::MAX_PARTICLES);
                let [vmin, vmax] = base
                    .and_then(|p| p.velocity)
                    .unwrap_or(concrete_base_vpcf::VELOCITY);
                let [smin, smax] = smoke
                    .and_then(|p| p.velocity)
                    .unwrap_or(concrete_base_vpcf::SMOKE_VELOCITY);
                let dust_r = range_sample(smoke.and_then(|p| p.radius), [5.0, 9.0], ev.seed ^ 0x2B);
                let fallback_rgb = vpcf_rgb_to_linear(concrete_base_vpcf::COLOR[0])
                    .map(|c| c * concrete_base_vpcf::OVERBRIGHT);
                for i in 0..count {
                    let s = ev.seed.wrapping_add(i * 23);
                    let lerp = |a: f32, b: f32, h: f32| a + (b - a) * h;
                    // Source Z (`C_INIT_VelocityRandom`) runs along the impact normal; X/Y span the surface.
                    let along = lerp(vmin[2], vmax[2], hash01(s));
                    let rgb = profile_rgb(base, fallback_rgb, s ^ 0x0F);
                    self.particles.push(ActiveParticle {
                        pos: ev.end_world + n * (2.5 + i as f32 * 1.8),
                        vel: n * along
                            + t * lerp(smin[0], smax[0], hash01(s ^ 3))
                            + b * lerp(smin[1], smax[1], hash01(s ^ 5)),
                        gravity: profile_gravity_y(smoke, -concrete_base_vpcf::SMOKE_GRAVITY_Z),
                        drag: profile_drag(base, vpcf_drag(concrete_base_vpcf::DRAG)),
                        age: 0.0,
                        life: range_sample(
                            base.and_then(|p| p.life),
                            concrete_base_vpcf::LIFE,
                            s ^ 0x19,
                        ),
                        size_start: dust_r,
                        size_end: dust_r * 2.6,
                        roll: hash01(s ^ 9) * std::f32::consts::TAU,
                        spin: (hash01(s ^ 0x0B) - 0.5) * 3.0,
                        color: [
                            rgb[0],
                            rgb[1],
                            rgb[2],
                            range_sample(
                                base.and_then(|p| p.alpha),
                                concrete_base_vpcf::ALPHA,
                                s ^ 0x21,
                            ),
                        ],
                        sheet: SheetId::ImpactDust,
                        additive: false,
                        mode: 0.0,
                        lit_factor: 0.9,
                        soft_depth: 10.0,
                        seq_seed: s,
                        ..Default::default()
                    });
                }
                self.spawn_sparks(ev.end_world, n, t, b, 8, [2.5, 1.60, 0.52], ev.seed ^ 0x55);
            }
            SurfaceMaterialKind::Metal => {
                self.spawn_sparks(ev.end_world, n, t, b, 8, [3.2, 2.1, 0.9], ev.seed);
                self.particles.push(ActiveParticle {
                    pos: ev.end_world + n * 1.5,
                    life: 0.07,
                    size_start: 6.0,
                    size_end: 1.8,
                    color: [3.5, 2.4, 1.1, 0.9],
                    sheet: SheetId::HeFlare,
                    additive: true,
                    soft_depth: 4.0,
                    ..Default::default()
                });
            }
            SurfaceMaterialKind::Wood => {
                // Wood splinters + warm tan sawdust.
                for i in 0..5u32 {
                    let s = ev.seed.wrapping_add(i * 29);
                    let dir =
                        (n + t * ((hash01(s) - 0.5) * 1.2) + b * ((hash01(s ^ 3) - 0.5) * 1.2))
                            .normalize();
                    self.particles.push(ActiveParticle {
                        pos: ev.end_world + n * 1.5,
                        vel: dir * (70.0 + hash01(s ^ 5) * 80.0),
                        gravity: 280.0,
                        drag: 1.2,
                        life: 0.35 + hash01(s ^ 7) * 0.22,
                        size_start: 2.8,
                        size_end: 1.8,
                        roll: hash01(s ^ 9) * std::f32::consts::TAU,
                        spin: (hash01(s ^ 0x0B) - 0.5) * 14.0,
                        color: [0.62, 0.44, 0.26, 0.92],
                        sheet: SheetId::ImpactDust,
                        lit_factor: 0.9,
                        soft_depth: 4.0,
                        seq_seed: s,
                        ..Default::default()
                    });
                }
            }
            SurfaceMaterialKind::Glass => {
                // Sparkling glass shards + crisp white glint. Motion/lifetime follow
                // `particles/impact_fx/impact_glass_child_bits.vpcf_c` (`C_OP_BasicMovement`
                // `m_Gravity` z=-400 / `m_fDrag` 0.05, `C_INIT_InitFloat` life 0.5 s).
                let glass = self.profiles.get("impactGlassBits");
                let glass_gravity = profile_gravity_y(glass, 400.0);
                let glass_drag = profile_drag(glass, vpcf_drag(0.05));
                for i in 0..6u32 {
                    let s = ev.seed.wrapping_add(i * 37);
                    let dir =
                        (n + t * ((hash01(s) - 0.5) * 1.4) + b * ((hash01(s ^ 3) - 0.5) * 1.4))
                            .normalize();
                    self.particles.push(ActiveParticle {
                        pos: ev.end_world + n * 1.5,
                        vel: dir * (80.0 + hash01(s ^ 5) * 110.0),
                        gravity: glass_gravity,
                        drag: glass_drag,
                        life: range_sample(glass.and_then(|p| p.life), [0.5, 0.5], s ^ 7),
                        size_start: 3.4,
                        size_end: 2.2,
                        roll: hash01(s ^ 9) * std::f32::consts::TAU,
                        spin: (hash01(s ^ 0x0B) - 0.5) * 16.0,
                        color: [1.6, 1.8, 2.0, 0.82],
                        sheet: SheetId::ImpactSpark,
                        additive: true,
                        soft_depth: 4.0,
                        seq_seed: s,
                        ..Default::default()
                    });
                }
            }
            SurfaceMaterialKind::Dirt => {
                for i in 0..4u32 {
                    let s = ev.seed.wrapping_add(i * 41);
                    let dir =
                        (n + t * ((hash01(s) - 0.5) * 0.9) + b * ((hash01(s ^ 3) - 0.5) * 0.9))
                            .normalize();
                    self.particles.push(ActiveParticle {
                        pos: ev.end_world + n * 2.0,
                        vel: dir * (45.0 + hash01(s ^ 5) * 55.0),
                        gravity: 240.0,
                        drag: 1.8,
                        life: 0.45 + hash01(s ^ 7) * 0.25,
                        size_start: 4.5,
                        size_end: 15.0,
                        roll: hash01(s ^ 9) * std::f32::consts::TAU,
                        spin: (hash01(s ^ 0x0B) - 0.5) * 4.0,
                        color: [0.46, 0.36, 0.24, 0.78],
                        sheet: SheetId::ImpactDust,
                        lit_factor: 0.9,
                        soft_depth: 8.0,
                        seq_seed: s,
                        ..Default::default()
                    });
                }
            }
            SurfaceMaterialKind::Water => {
                // Vertical water splash droplets + expanding horizontal ripple ring!
                for i in 0..5u32 {
                    let s = ev.seed.wrapping_add(i * 43);
                    self.particles.push(ActiveParticle {
                        pos: ev.end_world + Vec3::Y * 2.0,
                        vel: Vec3::new(
                            (hash01(s) - 0.5) * 45.0,
                            85.0 + hash01(s ^ 3) * 70.0,
                            (hash01(s ^ 5) - 0.5) * 45.0,
                        ),
                        gravity: 340.0,
                        drag: 0.8,
                        life: 0.42 + hash01(s ^ 7) * 0.18,
                        size_start: 4.0,
                        size_end: 9.0,
                        roll: hash01(s ^ 9) * std::f32::consts::TAU,
                        color: [0.82, 0.92, 1.0, 0.72],
                        sheet: SheetId::ImpactDust,
                        lit_factor: 0.85,
                        soft_depth: 6.0,
                        seq_seed: s,
                        ..Default::default()
                    });
                }
                self.particles.push(ActiveParticle {
                    pos: ev.end_world + Vec3::Y * 0.6,
                    life: 0.45,
                    size_start: 4.0,
                    size_end: 24.0,
                    color: [0.85, 0.95, 1.0, 0.45],
                    sheet: SheetId::ImpactDust,
                    additive: false,
                    lit_factor: 0.85,
                    ground_aligned: true,
                    seq_seed: ev.seed ^ 0x77,
                    ..Default::default()
                });
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn spawn_sparks(
        &mut self,
        origin: Vec3,
        n: Vec3,
        t: Vec3,
        b: Vec3,
        count: u32,
        rgb: [f32; 3],
        seed: u32,
    ) {
        for i in 0..count {
            let s = seed.wrapping_add(i * 17);
            let dir =
                (n + t * ((hash01(s) - 0.5) * 1.5) + b * ((hash01(s ^ 3) - 0.5) * 1.5)).normalize();
            self.particles.push(ActiveParticle {
                pos: origin + n * 1.2,
                vel: dir * (120.0 + hash01(s ^ 5) * 165.0),
                gravity: 300.0,
                drag: 1.4,
                life: 0.11 + hash01(s ^ 7) * 0.10,
                size_start: 0.54,
                size_end: 0.22,
                color: [rgb[0], rgb[1], rgb[2], 0.92],
                sheet: SheetId::Tracer,
                additive: true,
                velocity_streak: 0.020,
                ..Default::default()
            });
        }
    }
}

/// VPK-measured `particles/impact_fx/impact_concrete_child_base.vpcf_c` defaults (plus the sibling
/// `impact_concrete_child_smoke.vpcf_c` spread/gravity) used when no `NativeUtilitySprites` are loaded.
pub(super) mod concrete_base_vpcf {
    /// `m_nMaxParticles`.
    pub(crate) const MAX_PARTICLES: u32 = 2;
    /// `C_INIT_InitFloat` lifetime.
    pub(crate) const LIFE: [f32; 2] = [0.5, 1.0];
    /// `C_INIT_InitFloat` alpha (48/255 .. 64/255).
    pub(crate) const ALPHA: [f32; 2] = [0.188_235, 0.250_98];
    /// `C_INIT_RandomColor` min/max (sRGB 0..255).
    pub(crate) const COLOR: [[f32; 3]; 2] = [[169.0, 177.0, 182.0], [236.0, 240.0, 245.0]];
    /// `m_flOverbrightFactor`.
    pub(crate) const OVERBRIGHT: f32 = 1.5;
    /// `C_OP_BasicMovement::m_fDrag`.
    pub(crate) const DRAG: f32 = 0.2;
    /// `C_INIT_VelocityRandom` min/max (Source Z = along the impact normal).
    pub(crate) const VELOCITY: [[f32; 3]; 2] = [[0.0, 0.0, 100.0], [0.0, 0.0, 140.0]];
    /// `impact_concrete_child_smoke` `C_INIT_VelocityRandom` (X/Y lateral spread).
    pub(crate) const SMOKE_VELOCITY: [[f32; 3]; 2] = [[-65.0, -65.0, 50.0], [65.0, 65.0, 125.0]];
    /// `impact_concrete_child_smoke` `C_OP_BasicMovement::m_Gravity.z`.
    pub(crate) const SMOKE_GRAVITY_Z: f32 = -60.0;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        fx_gpu::{CombatFrameInput, ProjectedMuzzle},
        gpu::GpuContext,
    };

    #[test]
    fn muzzle_sequences_are_stable_without_cycling_through_the_atlas() {
        let draws = |seed: u32| {
            std::array::from_fn::<_, 64, _>(|i| {
                muzzle_sequence(seed.wrapping_add(i as u32 * 97)) % 4
            })
        };
        let first = draws(42);
        assert_eq!(first, draws(42));
        assert_ne!(first, draws(43));
        assert!((0..4).all(|i| first.contains(&i)));
        assert!(first.windows(2).any(|pair| pair[0] == pair[1]));
    }

    #[test]
    fn muzzle_clock_starts_on_the_first_visible_frame_at_each_capture_rate() {
        assert_eq!(weapon_frame_start(0.012, 0.), 0.012);
        for fps in [24., 30., 60., 120., 144., 240.] {
            let interval = 1. / fps;
            for frame in 0..20 {
                let start = frame as f32 / fps;
                for phase in [0., 0.05, 0.5, 0.999] {
                    let age = start + phase * interval;
                    assert!((weapon_frame_start(age, interval) - start).abs() < 1e-6);
                }
            }
        }
    }

    #[test]
    fn detached_flash_updates_motion_radius_and_fade_on_the_same_clock() {
        let graph: ParticleProfile = serde_json::from_value(serde_json::json!({
            "birth_times": [], "min_sim_time": 0.0075, "max_sim_time": 0.0167,
            "fade_out_absolute": true
        }))
        .unwrap();
        for (fps, first, second) in [
            (15., 0.0167, 0.0075),
            (30., 0.0167, 0.0075),
            (60., 1. / 60., 0.0075),
            (90., 1. / 90., 0.0075),
            (120., 1. / 120., 1. / 120.),
            (240., 1. / 240., 1. / 240.),
        ] {
            let dt = 1. / fps;
            let (age, hold) = burst_clock(&graph, 0., dt);
            let mut flash = ActiveParticle {
                sheet: SheetId::MuzzleFire,
                age,
                exposure: FlashExposure::Detached { hold },
                vel: Vec3::X * 60.,
                pos: Vec3::X * 60. * age,
                life: 0.065,
                fade_out_sec: Some(0.015),
                size_start: 6.,
                size_end: 9.,
                ..Default::default()
            };
            for n in 0..5 {
                let expected = if n == 0 {
                    first
                } else {
                    first + second + (n - 1) as f32 * dt
                };
                assert!((flash.animation_age() - expected).abs() < 1e-6);
                assert!((flash.pos.x - 60. * expected).abs() < 1e-5);
                let seek = burst_clock(&graph, n as f32 * dt, dt);
                assert!((seek.0 - flash.age).abs() < 1e-6);
                assert_eq!(flash.exposure, FlashExposure::Detached { hold: seek.1 });
                if fps == 30. {
                    let fraction = flash.animation_age() / flash.life;
                    match n {
                        0 | 1 => assert!(flash.fade_at(fraction) > 0.95),
                        2 => {
                            assert!((flash.radius_at(fraction) - 8.655).abs() < 0.01);
                            // 57.53 ms into a 65 ms flash is halfway down its
                            // 15 ms fade, even when the next frame is dark.
                            assert!((flash.fade_at(fraction) - 0.497).abs() < 0.005);
                        }
                        _ => assert_eq!(flash.fade_at(fraction), 0.),
                    }
                }
                flash.advance(0.);
                assert!((flash.age - expected).abs() < 1e-6);
                flash.advance(dt);
            }
        }
    }

    #[test]
    fn smg_trail_starts_after_delay_and_follows_the_socket() {
        let mut graph: ParticleProfile = serde_json::from_value(serde_json::json!({
            "birth_times": [0.0075], "life": [0.05, 0.05], "radius": [2., 2.],
            "min_sim_time": 0.0075, "max_sim_time": 0.0075,
            "fade_out_absolute": true, "fade_out": [0.015, 0.015],
            "velocity": [[-100., 0., 0.], [-100., 0., 0.]],
            "pov_radius_scale": 0.75, "trail_time": [0.2, 0.2], "max_trail_length": 30.,
            "trail": {
                "count": 3, "head_color": [65., 65., 65.], "tail_color": [255., 165., 0.],
                "radius_taper": 3., "time_ramp": 4., "pov_time_scale": 0.3, "min_length": 5.,
                "bloom_layers": []
            }
        }))
        .unwrap();
        let mut ev = FireEvent {
            age_sec: 0.006,
            newly_emitted: false,
            weapon_item_def: Some(33),
            muzzle_pos_world: Vec3::ZERO,
            pov: Some(ProjectedMuzzle {
                position: Vec3::NEG_Z * 20.,
                axis: Vec3::NEG_Z,
                radius_scale: 1.5,
            }),
            muzzle_forward: Vec3::NEG_Z,
            muzzle_up: Vec3::Y,
            muzzle_right: Vec3::X,
            suppressed: false,
            seed: 9,
            eject: None,
        };
        let mut beams = vec![];
        append_muzzle_beam(&mut beams, &ev, &graph, 0.);
        assert!(beams.is_empty());
        ev.age_sec = 0.0175;
        append_muzzle_beam(&mut beams, &ev, &graph, 0.);
        assert_eq!(beams.len(), 3);
        let head = beams[0].pos;
        let tail = head - beams[0].vel * beams[0].streak_at(beams[0].age);
        assert!((head.z + 19.).abs() < 1e-5);
        assert!((tail.z + 29.).abs() < 1e-5);
        assert_eq!(beams[0].size_start, 2.25);
        assert_eq!(beams[0].sheet, SheetId::MuzzleBeam);
        // Trail colours are authored as sRGB bytes and decoded to linear
        // vertex tint before the spritecard blend.
        let head_color = sprite_color(Vec3::splat(65.));
        assert_eq!(
            beams[0].color,
            [head_color.x, head_color.y, head_color.z, 1.]
        );
        let tail_color = sprite_color(Vec3::new(255., 165., 0.));
        assert_eq!(
            beams[0].muzzle_trail.as_ref().unwrap().tail_color,
            tail_color.to_array()
        );
        ev.pov.as_mut().unwrap().position.y += 4.;
        beams.clear();
        append_muzzle_beam(&mut beams, &ev, &graph, 0.);
        assert_eq!(beams[0].pos, head + Vec3::Y * 4.);
        ev.age_sec = 0.06;
        beams.clear();
        append_muzzle_beam(&mut beams, &ev, &graph, 0.);
        assert!(beams.is_empty());
        // At 144 Hz a full frame is shorter than the emitter delay.
        ev.age_sec = 0.003;
        append_muzzle_beam(&mut beams, &ev, &graph, 1. / 144.);
        assert!(beams.is_empty());
        ev.age_sec += 1. / 144.;
        append_muzzle_beam(&mut beams, &ev, &graph, 1. / 144.);
        assert_eq!(beams.len(), 3);
        // At 30 Hz the delayed emitter has a narrow first streak and a
        // wider second one. Both must also be present on a cold seek.
        for (n, expected) in [0., 0.0075, 0.0075 + 1. / 30.].into_iter().enumerate() {
            ev.age_sec = (n as f32 + 0.8) / 30.;
            beams.clear();
            append_muzzle_beam(&mut beams, &ev, &graph, 1. / 30.);
            assert_eq!(beams.len(), 3);
            assert!((beams[0].age - expected).abs() < 1e-6);
        }

        // Four of five slots on the pitched SMG ring leave the bottom
        // slot empty. Negative speed carries the heads through the socket
        // while their tails point back towards their spawning quadrant.
        graph.speed = Some([-45.; 2]);
        graph.trail_time = Some([0.2, 0.45]);
        let trail = graph.trail.as_mut().unwrap();
        trail.count = 4;
        trail.shared_time = true;
        trail.ring = Some(vibe_cs_source_assets::TrailRing {
            particles_per_orbit: 5.,
            initial_radius: 0.1,
            pitch_degrees: 90.,
        });
        ev.age_sec = 0.0075;
        beams.clear();
        append_muzzle_beam(&mut beams, &ev, &graph, 0.);
        let socket = ev.pov.unwrap();
        assert_eq!(beams.len(), 4);
        assert!(
            beams
                .iter()
                .all(|beam| beam.velocity_streak == beams[0].velocity_streak)
        );
        for (beam, [x, y]) in beams.iter().zip([
            [-0.951_057, -0.309_017],
            [-0.587_785, 0.809_017],
            [0.587_785, 0.809_017],
            [0.951_057, -0.309_017],
        ]) {
            let radial = Vec3::new(x, y, 0.) * socket.radius_scale;
            assert!(beam.pos.abs_diff_eq(socket.position + radial * 0.1, 1e-5));
            assert!(
                beam.vel
                    .abs_diff_eq(socket.axis * -100. - radial * 45., 1e-4)
            );
        }
    }

    #[test]
    fn detached_beams_keep_their_firing_pose_during_the_delay_and_radius_ramp() {
        let graph: ParticleProfile = serde_json::from_value(serde_json::json!({
            "birth_times": [0.0075], "life": [0.055, 0.055], "radius": [1., 1.],
            "min_sim_time": 0.0075, "max_sim_time": 0.0075, "position_lock_start": 0.25,
            "fade_out_absolute": true, "fade_out": [0.015, 0.015],
            "velocity": [[-90., 0., 0.], [-90., 0., 0.]], "growth": [0., 1., 0.8],
            "trail_time": [0.1, 0.1], "frame_remap": [0.2, 0.8], "frame_random": [0.13, 0.17],
            "trail": {
                "count": 3, "head_color": [65., 65., 65.], "tail_color": [255., 165., 0.],
                "radius_taper": 2., "time_ramp": 2., "pov_time_scale": 1., "min_length": 0.,
                "bloom_layers": []
            }
        }))
        .unwrap();
        let mut shot = FireEvent {
            age_sec: 0.,
            newly_emitted: true,
            weapon_item_def: Some(1),
            muzzle_pos_world: Vec3::NEG_Z * 20.,
            pov: None,
            muzzle_forward: Vec3::NEG_Z,
            muzzle_up: Vec3::Y,
            muzzle_right: Vec3::X,
            suppressed: false,
            seed: 42,
            eject: None,
        };
        for fps in [30., 60., 144., 240.] {
            shot.age_sec = 0.;
            let interval = 1. / fps;
            let mut beams = Vec::new();
            append_muzzle_beam(&mut beams, &shot, &graph, interval);
            assert_eq!(beams.len(), 3);
            let beam = &mut beams[0];
            assert!(beam.age < 0.);
            assert!((0.278..=0.3021).contains(&beam.manual_frame.unwrap()[0]));
            let frames = (fps / 30_f32).floor();
            shot.age_sec = interval * frames;
            beam.advance(shot.age_sec);
            let mut seek = Vec::new();
            append_muzzle_beam(&mut seek, &shot, &graph, interval);
            assert!(beam.pos.abs_diff_eq(seek[0].pos, 1e-5));
            assert!((beam.age - seek[0].age).abs() < 1e-6);
            let radius = beam.radius_at(beam.age / beam.life);
            // Direct bias 0.8 gives four times the linear odds of growth.
            let expected = 4. * beam.age / (beam.life + 3. * beam.age);
            assert!((radius - expected).abs() < 1e-6);
            let tail = beam.pos - beam.vel * beam.streak_at(beam.age);
            assert!(tail.z < shot.muzzle_pos_world.z && beam.pos.z > shot.muzzle_pos_world.z);
        }
    }

    #[test]
    fn pistol_cards_track_the_live_socket_through_the_short_opening_step() {
        let gpu = GpuContext::new(None).expect("headless GPU");
        let mut fx = CombatFxSystem::new_procedural(&gpu, 1);
        fx.profiles.0.insert(
            "muzzlePistol".into(),
            serde_json::from_value(serde_json::json!({
                "birth_times": [0.], "max_particles": 6, "min_sim_time": 0.01, "max_sim_time": 0.01,
                "life": [0.05, 0.05], "fade_out": [0.015, 0.015], "fade_out_absolute": true,
                "radius": [1., 1.], "radius_scale": 0.5, "pov_radius_scale": 1.5,
                "growth": [1., 2., 0.5], "add_self": 1.,
                "radius_curve": [[0., 4., 0., 0.], [1., 4., 0., 0.]],
                "color": [[255., 255., 255.], [255., 255., 255.]], "alpha": [0.3, 0.3],
                "overbright": 4., "bloom_overbright": 2.,
                "offset": [[0., 0., 0.], [10., 0., 0.]], "collection_scale": [1., 1.],
                "frame_random": [0.25, 0.8], "frame_random_varying": true,
                "frame_ramp": 10.
            }))
            .unwrap(),
        );
        let dt = 1. / 30.;
        let mut shot = FireEvent {
            age_sec: 0.031,
            newly_emitted: false,
            weapon_item_def: Some(4),
            muzzle_pos_world: Vec3::X,
            pov: None,
            muzzle_forward: Vec3::NEG_Z,
            muzzle_right: Vec3::X,
            muzzle_up: Vec3::Y,
            suppressed: false,
            seed: 12,
            eject: None,
        };
        for age in [0.005, 0.015] {
            fx.muzzle_flashes.clear();
            fx.spawn_muzzle_fx(&shot, dt);
            assert_eq!(fx.muzzle_flashes.len(), 6);
            assert!(
                fx.muzzle_flashes
                    .iter()
                    .all(|p| p.sheet == SheetId::MuzzleFire)
            );
            let first = &fx.muzzle_flashes[0];
            assert_eq!(first.pos, shot.muzzle_pos_world);
            assert_eq!(first.color, [8., 8., 8., 0.3]);
            assert_eq!(first.bloom_ratio, 0.5);
            assert_eq!((first.size_start, first.size_end), (2., 4.));
            assert!((first.animation_age() - age).abs() < 1e-6);
            let [start, rate] = first.manual_frame.unwrap();
            assert!((0.25..=0.8).contains(&start));
            assert_eq!(rate, 0.);
            assert!(
                fx.muzzle_flashes[..4]
                    .iter()
                    .all(|particle| particle.manual_frame.unwrap()[0] == start)
            );
            shot.age_sec += dt;
            shot.muzzle_pos_world.y += 1.;
        }
        fx.muzzle_flashes.clear();
        fx.spawn_muzzle_fx(&shot, dt);
        assert!(fx.muzzle_flashes.is_empty());
        assert_eq!(fx.muzzle_pose_age(Some(4), 12, shot.age_sec, dt), None);
        shot.age_sec = dt;
        shot.pov = Some(ProjectedMuzzle {
            position: Vec3::Y,
            axis: Vec3::NEG_Z,
            radius_scale: 1.5,
        });
        fx.spawn_muzzle_fx(&shot, dt);
        assert_eq!(fx.muzzle_flashes[0].pos, Vec3::Y);
        assert_eq!(fx.muzzle_flashes[0].size_start, 4.5);
        let pose_age = fx.muzzle_pose_age(Some(4), 12, dt, dt).unwrap();
        assert!((pose_age - 0.01).abs() < 1e-6);

        let mut alt = fx.profiles.get("muzzlePistol").unwrap().clone();
        alt.life = Some([0.075; 2]);
        alt.min_sim_time = Some(0.0075);
        alt.max_sim_time = Some(0.0075);
        alt.radius_scale = Some(1.);
        alt.frame_random = None;
        alt.frame_remap = Some([0.35, 0.85]);
        alt.bloom_overbright = Some(4.);
        fx.profiles.0.insert("muzzlePistolAlternate".into(), alt);
        fx.profiles.0.insert(
            "muzzlePistolBeam".into(),
            serde_json::from_value(serde_json::json!({
                "birth_times": [0.0075], "life": [0.055, 0.055], "radius": [1., 1.],
                "min_sim_time": 0.0075, "max_sim_time": 0.0075,
                "fade_out_absolute": true, "fade_out": [0.015, 0.015],
                "velocity": [[-60., 0., 0.], [-90., 0., 0.]],
                "trail_time": [0.1, 0.15], "max_trail_length": 60.,
                "trail": {
                    "count": 1, "head_color": [65., 65., 65.], "tail_color": [255., 165., 0.],
                    "radius_taper": 3., "time_ramp": 4., "pov_time_scale": 1., "min_length": 0.,
                    "bloom_layers": []
                }
            }))
            .unwrap(),
        );
        for (seed, count) in [(12, 7), (13, 13), (12, 7)] {
            shot.seed = seed;
            fx.muzzle_flashes.clear();
            fx.spawn_muzzle_fx(&shot, dt);
            assert_eq!(fx.muzzle_flashes.len(), count);
            let beam = fx.muzzle_flashes.last().unwrap();
            assert_eq!(beam.sheet, SheetId::MuzzleBeam);
            assert!((beam.age - 0.0075).abs() < 1e-6);
            if count == 13 {
                let alt = &fx.muzzle_flashes[6];
                assert_eq!(alt.sheet, SheetId::MuzzleFire);
                assert_ne!(alt.seq_seed, fx.muzzle_flashes[0].seq_seed);
                assert_eq!(alt.size_start, 9.);
                assert_eq!(alt.bloom_ratio, 1.);
                assert_eq!(alt.manual_frame, Some([0.35, 10.]));
                assert!((alt.animation_age() - 0.01125).abs() < 1e-6);
            }
            let final_pose = fx.muzzle_pose_age(Some(4), seed, dt * 2., dt).unwrap();
            assert!((final_pose - dt - 0.0075).abs() < 1e-6);
            assert_eq!(fx.muzzle_pose_age(Some(4), seed, dt * 3., dt), None);
        }
        for item in [1, 64] {
            shot.weapon_item_def = Some(item);
            shot.pov = None;
            shot.seed = 13;
            fx.muzzle_flashes.clear();
            fx.spawn_muzzle_fx(&shot, dt);
            assert_eq!(fx.muzzle_flashes.len(), 6);
        }
    }

    #[test]
    fn deagle_pov_flash_leaves_the_socket_and_advances_once() {
        let gpu = GpuContext::new(None).expect("headless GPU");
        let mut fx = CombatFxSystem::new_procedural(&gpu, 1);
        fx.profiles.0.insert(
            "muzzleDeaglePov".into(),
            serde_json::from_value(serde_json::json!({
                "birth_times": [], "initial_particles": 8, "max_particles": 9,
                "position_lock_start": 0.25, "min_sim_time": 0.0075, "max_sim_time": 0.0167,
                "life": [0.075, 0.075], "fade_out": [0.015, 0.015], "fade_out_absolute": true,
                "radius": [1., 1.], "radius_scale": 0.75, "growth": [1., 1.5, 0.5],
                "alpha": [0.72, 0.72], "alpha_scale": 0.25,
                "overbright": 4., "bloom_overbright": 4., "bloom_alpha_scale": 0.25,
                "offset": [[15., 0., 0.], [40., 0., 0.]],
                "velocity": [[60., 0., 0.], [60., 0., 0.]],
                "collection_scale": [0.5, 0.5],
                "collection_curve": [[0., 0., 0.2, 0.2], [5., 1., 0.2, 0.2]],
                "radius_curve": [[0., 8., 0., 0.], [1., 4., 0., 0.]],
                "frame_remap": [0.5, 0.7], "frame_ramp": 2.
            }))
            .unwrap(),
        );
        assert_eq!(fx.muzzle_pose_age(Some(1), 42, 0.05, 0.), Some(0.));
        assert_eq!(fx.muzzle_pose_age(Some(1), 42, 0.08, 0.), None);
        assert_eq!(fx.muzzle_pose_age(Some(33), 42, 0., 0.), None);
        assert_eq!(
            fx.muzzle_profile_id(Some(1), false, 42),
            Some("muzzlePistol")
        );
        assert_eq!(fx.muzzle_profile_id(Some(33), true, 42), None);
        fx.profiles.0.insert(
            "muzzleDeagleSmokePov".into(),
            serde_json::from_value(serde_json::json!({
                "birth_times": [0.], "max_particles": 3,
                "life": [0.2, 0.2], "fade_out": [0.8, 0.8], "fade_out_absolute": false,
                "alpha": [0.5, 0.5], "growth": [0., 4., 0.85],
                "local_offset": [[1., 0., 0.], [1., 0., 0.]],
                "velocity": [[10., 0., 0.], [10., 0., 0.]],
                "speed": [200., 1000.], "max_velocity": 400.,
                "collection_curve": [[0., 0., 0.5, 0.5], [2., 1., 0.5, 0.5]],
                "alpha2_curve": [[0., 0.1, 0.2, 0.2], [2., 0.5, 0.2, 0.2]],
                "radius_curve": [[0., 4., 2., 2.], [2., 8., 2., 2.]],
                "frame_bias": 0.705
            }))
            .unwrap(),
        );
        let muzzle = ProjectedMuzzle {
            position: Vec3::new(0., 62., -24.),
            axis: Vec3::NEG_Z,
            radius_scale: 1.5,
        };
        let mut frame = CombatFrameInput {
            round_index: 1,
            tick: 100.,
            tick_rate: 64.,
            fire_events: vec![FireEvent {
                age_sec: 0.0,
                newly_emitted: true,
                weapon_item_def: Some(1),
                muzzle_pos_world: muzzle.position,
                pov: Some(muzzle),
                muzzle_forward: Vec3::NEG_Z,
                muzzle_right: Vec3::X,
                muzzle_up: Vec3::Y,
                suppressed: false,
                seed: 42,
                eject: None,
            }],
            ..Default::default()
        };
        fx.step(&frame, None);
        let first = &fx.particles[0];
        assert_eq!(fx.particles.iter().filter(|p| p.pov_overlay).count(), 8);
        assert!(fx.muzzle_flashes.is_empty());
        assert_eq!(first.sheet, SheetId::MuzzleFire);
        assert_eq!(first.bloom_ratio, 1.);
        assert_eq!((first.size_start, first.size_end), (9., 13.5));
        assert!((first.color[3] - 0.18).abs() < 1e-6);
        assert_eq!(first.manual_frame, Some([0.5, 2.]));
        assert_eq!(first.pos, muzzle.position + Vec3::NEG_Z * 15.);
        assert_eq!(fx.particles[5].pos, muzzle.position + Vec3::NEG_Z * 27.5);
        let smoke: Vec<_> = fx
            .particles
            .iter()
            .filter(|p| p.sheet == SheetId::MuzzleSmoke)
            .collect();
        assert_eq!(smoke.len(), 3);
        assert_eq!(smoke[0].pos, muzzle.position + Vec3::NEG_Z);
        assert_eq!(smoke[0].vel, Vec3::NEG_Z * 210.);
        assert_eq!(smoke[1].vel, Vec3::NEG_Z * 400.);
        assert_eq!(smoke[0].color[3], 0.05);
        assert_eq!(smoke[2].color[3], 0.25);
        assert_eq!(smoke[0].life, 0.2);
        assert!((smoke[0].fade_out_sec.unwrap() - 0.16).abs() < 1e-6);
        assert!((smoke[0].radius_at(0.5) - 16. * 0.85).abs() < 1e-5);
        assert!((smoke[0].radius_at(0.25) - 16. * 17. / 26.).abs() < 1e-5);
        assert!((smoke[0].frame_bias - 0.8525).abs() < 1e-6);

        // Recoil lifts the socket while the emitted flash travels straight.
        frame.tick += 2.;
        frame.fire_events[0].newly_emitted = false;
        frame.fire_events[0].pov.as_mut().unwrap().position.y += 4.;
        frame.fire_events[0].age_sec = 2. / 64.;
        fx.step(&frame, None);
        let at_two_ticks = fx.particles[0].pos;
        assert_eq!(
            at_two_ticks,
            muzzle.position + Vec3::NEG_Z * (15. + 60. * 2. / 64.)
        );
        fx.step(&frame, None);
        assert_eq!(fx.particles[0].pos, at_two_ticks);
        assert_eq!(fx.particles.iter().filter(|p| p.pov_overlay).count(), 8);

        // A seek supplies the original firing socket and sub-frame event age.
        fx.reset();
        frame.fire_events[0].pov = Some(muzzle);
        frame.fire_events[0].newly_emitted = true;
        fx.step(&frame, None);
        assert_eq!(fx.particles[0].pos, at_two_ticks);
        frame.tick += 3.;
        frame.fire_events[0].age_sec = 5. / 64.;
        frame.fire_events[0].newly_emitted = false;
        fx.step(&frame, None);
        assert!(!fx.particles.iter().any(|p| p.pov_overlay));
        // A cold seek and continuous playback take the same opening steps,
        // even when the event preceded its first frame by almost 1/fps.
        for (fps, first, second) in [
            (30., 0.0167, 0.0075),
            (60., 1. / 60., 0.0075),
            (120., 1. / 120., 1. / 120.),
        ] {
            let interval = 1. / fps;
            frame.capture_frame_sec = interval;
            for phase in [0.01, 0.97] {
                fx.reset();
                let last = ((0.075_f32 - first - second) / interval).ceil() as u32;
                for n in 0..=last + 1 {
                    let age = (n as f32 + phase) * interval;
                    frame.tick = 100. + f64::from(age) * frame.tick_rate;
                    frame.fire_events[0].newly_emitted = n == 0;
                    frame.fire_events[0].age_sec = age;
                    fx.step(&frame, None);
                    let flash = fx.particles.iter().find(|p| p.pov_overlay);
                    if n <= 1 {
                        let expected = first + n as f32 * second;
                        assert!((flash.unwrap().animation_age() - expected).abs() < 1e-6);
                    }
                    assert_eq!(flash.is_some(), n <= last, "fps {fps} phase {phase} n {n}");
                    assert_eq!(
                        fx.muzzle_pose_age(Some(1), 42, age, interval),
                        (n <= last).then_some(0.)
                    );
                    if n == last {
                        let flash = flash.unwrap();
                        assert_eq!(flash.exposure, FlashExposure::Detached { hold: 0. });
                        let expected = (flash.age, flash.pos);
                        fx.reset();
                        frame.fire_events[0].newly_emitted = true;
                        fx.step(&frame, None);
                        let seek = fx.particles.iter().find(|p| p.pov_overlay).unwrap();
                        assert!((seek.age - expected.0).abs() < 1e-6);
                        assert!(seek.pos.abs_diff_eq(expected.1, 1e-5));
                    }
                }
            }
        }
    }
}
