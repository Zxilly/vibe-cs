//! Charm spring response and per-player inertia impulse reconstruction (ibe_charm_swing).

use std::collections::{HashMap, VecDeque};

use glam::Vec3;

use super::CharmSwingSolver;
// ---------------------------------------------------------------------------
// `vibe_charm_swing` spring physics solver
// ---------------------------------------------------------------------------

pub(super) const CHARM_LIMIT_RAD: f32 = 28.0 * std::f32::consts::PI / 180.0;
pub(super) const CHARM_SPRING_DECAY: f32 = 6.0;
pub(super) const CHARM_SPRING_FREQ: f32 = 18.0;
pub(super) const CHARM_HISTORY_SEC: f32 = 1.4;
pub(super) const CHARM_BOUNDARY_FADE_SEC: f32 = 0.25;
pub(super) const CHARM_PROTECTED_RING_RADIUS: f32 = 0.35;
pub(super) const CHARM_MOUNT_PLANE_MAX_DIST: f32 = 0.75;
pub(super) const CHARM_MOUNT_CLEARANCE_EPS: f32 = 0.005;
pub(super) const CHARM_MIN_GRAVITY_Y: f32 = -0.4;
pub(super) const CHARM_BISECTION_STEPS: usize = 10;

// Exact charm swing inertia constants from `968dc392:viewmodelRenderer.ts::VIEWMODEL_CONFIG.charm`.
pub const CHARM_INERTIA_LATERAL_GAIN: f32 = 0.035;
pub const CHARM_INERTIA_FORWARD_GAIN: f32 = 0.018;
pub const CHARM_INERTIA_MAX_YAW_RATE_DEG_PER_SEC: f32 = 480.0;
pub const CHARM_INERTIA_MAX_PITCH_RATE_DEG_PER_SEC: f32 = 320.0;
pub const CHARM_INERTIA_TELEPORT_SPEED_THRESHOLD: f32 = 900.0;
pub const CHARM_INERTIA_ACCEL_CLAMP: f32 = 350.0;
pub const CHARM_INERTIA_ACCEL_GAIN: f32 = 0.004;
pub const CHARM_INERTIA_RECOIL_GAIN: f32 = 0.48;
pub const CHARM_INERTIA_MAX_DT_SECONDS: f32 = 0.25;
pub const CHARM_INERTIA_HISTORY_SECONDS: f32 = CHARM_HISTORY_SEC;

/// Underdamped spring impulse response matching CS2 charm pendulum physics.
#[must_use]
pub fn charm_spring_response(age_sec: f32) -> f32 {
    if age_sec <= 0.0 || age_sec >= CHARM_HISTORY_SEC {
        return 0.0;
    }
    (-CHARM_SPRING_DECAY * age_sec).exp()
        * (CHARM_SPRING_FREQ * age_sec).sin()
        * ((CHARM_HISTORY_SEC - age_sec) / CHARM_BOUNDARY_FADE_SEC).min(1.0)
}

/// One weapon charm inertia impulse sample recorded over recent replay frames.
#[derive(Debug, Clone, Copy)]
pub struct CharmImpulseSample {
    pub age_sec: f32,
    /// Acceleration/recoil vector in renderer Y-up world space.
    pub impulse: Vec3,
}

/// One replay player motion observation used to reconstruct charm swing impulses.
#[derive(Debug, Clone, Copy)]
pub struct CharmMotionSample {
    pub tick: f64,
    pub alive: bool,
    /// Player feet position in Source Z-up coordinates.
    pub position: [f32; 3],
    /// Aim yaw in Source degrees.
    pub yaw: f32,
    /// Aim pitch in Source degrees.
    pub pitch: f32,
    /// Active weapon item definition index (used to reset inertia on weapon switch).
    pub weapon_item: Option<u32>,
}

/// One weapon-fire recoil event contributing to charm swing inertia.
#[derive(Debug, Clone, Copy)]
pub struct CharmFireSample {
    pub tick: f64,
    pub weapon_item: Option<u32>,
    /// Shooter aim yaw in Source degrees at the fire tick.
    pub yaw: f32,
}

/// Reconstructs charm swing impulse samples from a player's recent motion and weapon-fire history,
/// faithfully matching `968dc392:viewmodelRenderer.ts::charmInertia()`.
pub fn compute_charm_impulses(
    motion_history: &[CharmMotionSample],
    fire_history: &[CharmFireSample],
    tick: f64,
    tick_rate: f64,
    out: &mut Vec<CharmImpulseSample>,
) {
    out.clear();
    let safe_rate = tick_rate.max(1.0);
    let oldest = tick - f64::from(CHARM_INERTIA_HISTORY_SECONDS) * safe_rate;

    // Locate latest motion sample at or before `tick`.
    let Some(last) = motion_history.iter().rposition(|s| s.tick <= tick) else {
        return;
    };
    let latest = motion_history[last];
    if !latest.alive {
        return;
    }
    let equipped = |s: &CharmMotionSample| -> bool {
        s.alive && s.weapon_item == latest.weapon_item
    };

    let mut first = last;
    let mut idx = last;
    while idx > 0 {
        let cur = motion_history[idx];
        let prev = motion_history[idx - 1];
        let age = ((tick - cur.tick) / safe_rate) as f32;
        let dt = ((cur.tick - prev.tick) / safe_rate) as f32;
        if cur.tick <= oldest
            || dt <= 0.0
            || dt > CHARM_INERTIA_MAX_DT_SECONDS
            || !equipped(&prev)
            || !equipped(&cur)
        {
            break;
        }
        first = idx - 1;

        let yaw = cur.yaw.to_radians();
        let turn = (cur.yaw - prev.yaw + 180.0).rem_euclid(360.0) - 180.0;
        let lateral = turn.clamp(
            -CHARM_INERTIA_MAX_YAW_RATE_DEG_PER_SEC * dt,
            CHARM_INERTIA_MAX_YAW_RATE_DEG_PER_SEC * dt,
        ) * CHARM_INERTIA_LATERAL_GAIN;
        let forward = (cur.pitch - prev.pitch).clamp(
            -CHARM_INERTIA_MAX_PITCH_RATE_DEG_PER_SEC * dt,
            CHARM_INERTIA_MAX_PITCH_RATE_DEG_PER_SEC * dt,
        ) * CHARM_INERTIA_FORWARD_GAIN;

        let mut impulse = Vec3::new(
            lateral * yaw.sin() + forward * yaw.cos(),
            0.0,
            lateral * yaw.cos() - forward * yaw.sin(),
        );

        if idx >= 2 {
            let before_sample = motion_history[idx - 2];
            let prev_dt = ((prev.tick - before_sample.tick) / safe_rate) as f32;
            if equipped(&before_sample)
                && prev_dt > 0.0
                && prev_dt <= CHARM_INERTIA_MAX_DT_SECONDS
            {
                let accel_axis = |axis: usize| -> f32 {
                    let vel = (cur.position[axis] - prev.position[axis]) / dt;
                    let before_vel = (prev.position[axis] - before_sample.position[axis]) / prev_dt;
                    if vel.abs().max(before_vel.abs()) > CHARM_INERTIA_TELEPORT_SPEED_THRESHOLD {
                        return 0.0;
                    }
                    (vel - before_vel).clamp(-CHARM_INERTIA_ACCEL_CLAMP, CHARM_INERTIA_ACCEL_CLAMP)
                        * CHARM_INERTIA_ACCEL_GAIN
                };
                // Map Source Z-up (x, y, z) to renderer Y-up (x, z, -y) with inertial sign.
                impulse.x -= accel_axis(0);
                impulse.y -= accel_axis(2);
                impulse.z += accel_axis(1);
            }
        }

        out.push(CharmImpulseSample {
            age_sec: age,
            impulse,
        });
        idx -= 1;
    }

    let since = oldest.max(motion_history[first].tick);
    for shot in fire_history.iter().rev() {
        if shot.tick > tick {
            continue;
        }
        if shot.tick < since {
            break;
        }
        if shot.weapon_item.is_some()
            && latest.weapon_item.is_some()
            && shot.weapon_item != latest.weapon_item
        {
            continue;
        }
        let age = ((tick - shot.tick) / safe_rate) as f32;
        let yaw = shot.yaw.to_radians();
        out.push(CharmImpulseSample {
            age_sec: age,
            impulse: Vec3::new(
                CHARM_INERTIA_RECOIL_GAIN * yaw.cos(),
                0.0,
                -CHARM_INERTIA_RECOIL_GAIN * yaw.sin(),
            ),
        });
    }
}

#[derive(Debug, Default)]
struct PlayerCharmHistory {
    motion: VecDeque<CharmMotionSample>,
    fires: VecDeque<CharmFireSample>,
    motion_scratch: Vec<CharmMotionSample>,
    fire_scratch: Vec<CharmFireSample>,
    impulses: Vec<CharmImpulseSample>,
}

/// Scrub-safe per-player tracker that buffers recent motion & weapon fire events and produces
/// `CharmImpulseSample` slices for both first-person viewmodel and third-person world charms.
#[derive(Debug, Default)]
pub struct CharmInertiaTracker {
    round_id: Option<u32>,
    last_tick: Option<f64>,
    players: HashMap<String, PlayerCharmHistory>,
}

impl CharmInertiaTracker {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.players.clear();
        self.round_id = None;
        self.last_tick = None;
    }

    /// Resets buffered histories on round change or backward seek so scrubbing stays deterministic.
    pub fn sync_timeline(&mut self, tick: f64, round_id: Option<u32>) {
        if round_id.is_some() && self.round_id.is_some() && round_id != self.round_id {
            self.players.clear();
        }
        self.round_id = round_id;
        if let Some(prev) = self.last_tick
            && tick < prev - 1e-4
        {
            self.players.clear();
        }
        self.last_tick = Some(tick);
    }

    /// Appends a player motion sample and refreshes that player's cached impulse slice at `sample.tick`.
    pub fn record_sample(
        &mut self,
        player_id: &str,
        sample: CharmMotionSample,
        tick_rate: f64,
    ) {
        let safe_rate = tick_rate.max(1.0);
        self.last_tick = Some(self.last_tick.map_or(sample.tick, |prev| prev.max(sample.tick)));
        let cutoff = sample.tick - f64::from(CHARM_INERTIA_HISTORY_SECONDS) * 2.0 * safe_rate;
        let hist = self.players.entry(player_id.to_owned()).or_default();

        if let Some(back) = hist.motion.back_mut() {
            if (back.tick - sample.tick).abs() < 1e-4 {
                *back = sample;
            } else if sample.tick > back.tick {
                hist.motion.push_back(sample);
            } else {
                hist.motion.clear();
                hist.fires.clear();
                hist.motion.push_back(sample);
            }
        } else {
            hist.motion.push_back(sample);
        }
        while hist.motion.front().is_some_and(|s| s.tick < cutoff) {
            hist.motion.pop_front();
        }
        while hist.fires.front().is_some_and(|s| s.tick < cutoff) {
            hist.fires.pop_front();
        }

        hist.motion_scratch.clear();
        hist.motion_scratch.extend(hist.motion.iter().copied());
        hist.fire_scratch.clear();
        hist.fire_scratch.extend(hist.fires.iter().copied());
        compute_charm_impulses(
            &hist.motion_scratch,
            &hist.fire_scratch,
            sample.tick,
            safe_rate,
            &mut hist.impulses,
        );
    }

    /// Records a weapon-fire recoil event for `player_id` and updates cached impulses if motion exists.
    pub fn record_fire(&mut self, player_id: &str, fire: CharmFireSample, tick_rate: f64) {
        let safe_rate = tick_rate.max(1.0);
        let cutoff = fire.tick - f64::from(CHARM_INERTIA_HISTORY_SECONDS) * 2.0 * safe_rate;
        let hist = self.players.entry(player_id.to_owned()).or_default();
        if hist
            .fires
            .iter()
            .any(|f| (f.tick - fire.tick).abs() < 1e-4 && f.weapon_item == fire.weapon_item)
        {
            return;
        }
        hist.fires.push_back(fire);
        while hist.fires.front().is_some_and(|s| s.tick < cutoff) {
            hist.fires.pop_front();
        }
        if let Some(latest_tick) = hist.motion.back().map(|m| m.tick) {
            hist.motion_scratch.clear();
            hist.motion_scratch.extend(hist.motion.iter().copied());
            hist.fire_scratch.clear();
            hist.fire_scratch.extend(hist.fires.iter().copied());
            compute_charm_impulses(
                &hist.motion_scratch,
                &hist.fire_scratch,
                latest_tick,
                safe_rate,
                &mut hist.impulses,
            );
        }
    }

    /// Returns the most recently computed impulse samples for `player_id` (suitable for viewmodels).
    #[must_use]
    pub fn impulses_for_player(&self, player_id: &str) -> &[CharmImpulseSample] {
        self.players
            .get(player_id)
            .map_or(&[], |h| h.impulses.as_slice())
    }

    /// Returns the accumulated world-space inertial acceleration vector for `player_id`
    /// (suitable for third-person world weapon `CharmSwingSolver::evaluate_delta`).
    #[must_use]
    pub fn accumulated_impulse(&self, player_id: &str) -> Vec3 {
        CharmSwingSolver::accumulate_inertia(self.impulses_for_player(player_id))
    }
}

