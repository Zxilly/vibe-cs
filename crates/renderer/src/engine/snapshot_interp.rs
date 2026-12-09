use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use glam::{Mat4, Vec3};

use crate::{
    camera::{CameraMatrices, CameraMode, CameraRig, source_to_world},
    decals_gpu::WorldCollisionBvh,
    scene::active_pov_player,
};

use super::ViewportSession;

const STALE_AFTER: Duration = Duration::from_millis(120);
const MAX_PREDICTION_AGE: Duration = Duration::from_millis(100);
const MAX_AHEAD_TICKS: f64 = 2.5;
const MAX_SPEED_SCALE: f64 = 4.0;

#[derive(Clone, Copy)]
struct ReceivedTick {
    tick: f64,
    arrived: Instant,
}

#[derive(Default)]
pub(super) struct PresentationClock {
    previous: Option<ReceivedTick>,
    latest: Option<ReceivedTick>,
    estimated_scale: f64,
    last_presented: Option<f64>,
    positions: Vec<[f32; 3]>,
}

struct PresentSample {
    tick: f64,
    camera_dt: f32,
}

impl PresentationClock {
    pub(super) fn ingest(&mut self, tick: f64, rate: f64, arrived: Instant, discontinuity: bool) {
        let current = ReceivedTick { tick, arrived };
        let previous = self.latest.replace(current);
        let observed = previous
            .filter(|last| !discontinuity && tick > last.tick)
            .and_then(|last| {
                let elapsed = arrived.saturating_duration_since(last.arrived);
                (elapsed < STALE_AFTER).then_some(
                    (tick - last.tick) / (elapsed.as_secs_f64().max(0.001) * rate.max(1.0)),
                )
            });
        if let Some(scale) = observed.filter(|scale| *scale <= MAX_SPEED_SCALE * 2.0) {
            let scale = scale.clamp(0.0, MAX_SPEED_SCALE);
            self.estimated_scale = if self.previous.is_some() {
                self.estimated_scale * 0.65 + scale * 0.35
            } else {
                scale
            };
            self.previous = previous;
        } else {
            // Equal incoming ticks (pause), seeks, and stale arrivals establish a new anchor.
            self.estimated_scale = 0.0;
            self.previous = None;
            self.last_presented = None;
        }
    }

    fn sample(&mut self, now: Instant, tick_rate: f64, wall_dt: f32) -> PresentSample {
        let current = self
            .latest
            .expect("a present sample requires an ingested tick");
        let rate = tick_rate.max(1.0);
        let age = now.saturating_duration_since(current.arrived);
        if age >= STALE_AFTER {
            self.estimated_scale = 0.0;
            self.previous = None;
        }
        let active = self.estimated_scale > 0.0;
        let ahead = (age.min(MAX_PREDICTION_AGE).as_secs_f64() * rate * self.estimated_scale)
            .min(MAX_AHEAD_TICKS);
        // Hold the last presented pose until either playback resumes or a snapshot reanchors it.
        let tick = (current.tick + ahead).max(self.last_presented.unwrap_or(current.tick));
        let camera_dt = if active {
            ((tick - self.last_presented.unwrap_or(current.tick)) / rate) as f32
        } else {
            wall_dt
        };
        self.last_presented = Some(tick);
        PresentSample { tick, camera_dt }
    }

    pub(super) fn reset(&mut self) {
        self.latest = None;
        self.previous = None;
        self.estimated_scale = 0.0;
        self.last_presented = None;
    }
}

pub(super) struct FrameProjection {
    pub(super) source_tick: f64,
    pub(super) camera_delta: Vec3,
}

impl ViewportSession {
    pub(super) fn project_snapshot(
        &mut self,
        now: Instant,
        wall_dt: f32,
        collision: Option<&WorldCollisionBvh>,
    ) -> (Option<FrameProjection>, f32) {
        let Some(snapshot) = Arc::get_mut(&mut self.snapshot) else {
            return (None, wall_dt);
        };
        let clock = &mut self.presentation_clock;
        if clock
            .latest
            .is_none_or(|latest| latest.tick != snapshot.tick)
        {
            return (None, wall_dt);
        }
        let sample = clock.sample(now, snapshot.tick_rate, wall_dt);
        if sample.tick <= snapshot.tick {
            return (None, sample.camera_dt);
        }

        let mode = self.camera.mode;
        let watched = if snapshot.deathcam().is_some() {
            None
        } else if mode == CameraMode::Follow {
            self.camera.followed_player_id.as_deref()
        } else {
            active_pov_player(mode, snapshot).map(|player| player.id.as_str())
        };
        let watched_index = watched.and_then(|id| snapshot.players.iter().position(|p| p.id == id));
        let source_tick = snapshot.tick;
        let seconds = ((sample.tick - source_tick) / snapshot.tick_rate.max(1.0)) as f32;
        let mut camera_delta = Vec3::ZERO;
        for (index, player) in snapshot.players.iter_mut().enumerate() {
            clock.positions.push(player.position);
            if player.alive && !self.camera.recorded_deaths.players.contains_key(&player.id) {
                let delta = project_root(&mut player.position, player.velocity, seconds, collision);
                if watched_index == Some(index) {
                    camera_delta = delta;
                }
            }
        }
        snapshot.tick = sample.tick;
        (
            Some(FrameProjection {
                source_tick,
                camera_delta,
            }),
            sample.camera_dt,
        )
    }

    pub(super) fn restore_snapshot(&mut self, source_tick: f64) {
        let snapshot = Arc::get_mut(&mut self.snapshot).expect("projected frame has one owner");
        snapshot.tick = source_tick;
        for (player, position) in snapshot
            .players
            .iter_mut()
            .zip(self.presentation_clock.positions.drain(..))
        {
            player.position = position;
        }
        // Timeline discontinuities are measured between received snapshots, not predicted poses.
        self.last_processed_tick = Some(source_tick);
    }
}

fn project_root(
    position: &mut [f32; 3],
    velocity: [f32; 3],
    seconds: f32,
    collision: Option<&WorldCollisionBvh>,
) -> Vec3 {
    let mut delta = Vec3::from_array(velocity) * seconds;
    if let Some(bvh) = collision
        && delta.length_squared() > 1e-4
    {
        let from = source_to_world(*position) + Vec3::Y * 32.0;
        let end = (Vec3::from_array(*position) + delta).to_array();
        let to = source_to_world(end) + Vec3::Y * 32.0;
        if let Some(hit) = bvh.segment_cast(from, to) {
            delta *= ((hit.t - 1.0) / delta.length()).clamp(0.0, 1.0);
        }
    }
    *position = (Vec3::from_array(*position) + delta).to_array();
    source_to_world(delta.to_array())
}

pub(super) fn presentation_camera(rig: &CameraRig, aspect: f32, offset: Vec3) -> CameraMatrices {
    let mut camera = rig.matrices(aspect);
    if offset != Vec3::ZERO {
        camera.eye += offset;
        camera.view *= Mat4::from_translation(-offset);
        camera.view_proj = camera.proj * camera.view;
    }
    camera
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::animation_rig::{AnimRig, PlayerAnimInput, PlayerAnimManager};
    use vibe_cs_source_assets::{
        NativeAnimationKit, NativeBoneTransform, NativeClassClip, NativeKitSkeleton, NativeMotion,
        NativePoseClass,
    };

    const RATE: f64 = 64.0;

    fn playing_clock(start: Instant) -> (PresentationClock, Instant) {
        let mut clock = PresentationClock::default();
        let arrival = start + Duration::from_millis(31);
        clock.ingest(100.0, RATE, start, false);
        clock.ingest(102.0, RATE, arrival, false);
        (clock, arrival)
    }

    #[test]
    fn same_snapshot_advances_animation_root_and_follow_camera_together() {
        let (mut clock, arrival) = playing_clock(Instant::now());
        let bind = vec![NativeBoneTransform::IDENTITY];
        let rig = AnimRig::from_kit(NativeAnimationKit {
            skeletons: vec![NativeKitSkeleton {
                path: "worldmodel.vnmskel".into(),
                names: vec!["root".into()],
                parents: vec![None],
                bind: bind.clone(),
                secondary_mounts: std::collections::BTreeMap::default(),
            }],
            class_clips: vec![NativeClassClip {
                name: "idle".into(),
                class: NativePoseClass::Rifle,
                motion: NativeMotion::Idle,
                direction: None,
                duration: 1.0,
                fps: 30.0,
                speed: None,
                frames: vec![bind],
                secondary: vec![],
                events: vec![],
            }],
            deltas: vec![],
            action_clips: std::collections::BTreeMap::default(),
            weapons: vec![],
        })
        .unwrap();
        let mut animator = PlayerAnimManager::new();
        let velocity = [128.0, 0.0, 0.0];
        let camera = CameraRig {
            mode: CameraMode::Follow,
            ..Default::default()
        };
        let base_eye = camera.matrices(1.0).eye;
        let mut previous_gait = -1.0;
        let mut previous_x = -1.0;
        for ms in [0, 8, 20] {
            let sample = clock.sample(arrival + Duration::from_millis(ms), RATE, 0.016);
            let mut position = [0.0; 3];
            let delta = project_root(
                &mut position,
                velocity,
                ((sample.tick - 102.0) / RATE) as f32,
                None,
            );
            let pose = animator.update_player(
                &rig,
                &PlayerAnimInput {
                    player_id: "moving",
                    tick: sample.tick,
                    tick_rate: RATE,
                    round_id: Some(1),
                    alive: true,
                    position,
                    velocity: Some(velocity),
                    yaw: 0.0,
                    pitch: 0.0,
                    duck: 0.0,
                    on_ground: true,
                    on_ladder: false,
                    planting: false,
                    defusing: false,
                    flashed: false,
                    weapon_item: None,
                    weapon_name: None,
                    weapon_action: None,
                    flinch: None,
                    corpse: None,
                    death_age_sec: 0.0,
                    death_hit_zone: crate::ragdoll::RagdollHitZone::Chest,
                },
            );
            let gait = animator.state("moving").unwrap().gait_cycles;
            let eye = presentation_camera(&camera, 1.0, delta).eye;
            let root_x = pose.player_world.w_axis.x;
            assert!(gait > previous_gait && root_x > previous_x);
            assert!((eye.x - base_eye.x - root_x).abs() < 0.001);
            assert!((position[0] - root_x).abs() < 0.001);
            if ms > 0 {
                assert!(sample.camera_dt > 0.0);
            }
            previous_gait = gait;
            previous_x = root_x;
        }
    }

    #[test]
    fn pause_reanchors_and_stale_tick_stops_advancing() {
        let (mut clock, arrival) = playing_clock(Instant::now());
        let cap = clock
            .sample(arrival + Duration::from_millis(95), RATE, 0.016)
            .tick;
        assert_eq!(cap, 102.0 + MAX_AHEAD_TICKS);
        assert_eq!(clock.sample(arrival + STALE_AFTER, RATE, 0.016).tick, cap);
        assert_eq!(clock.estimated_scale, 0.0);

        let paused = arrival + Duration::from_millis(130);
        clock.ingest(102.0, RATE, paused, false);
        assert_eq!(
            clock
                .sample(paused + Duration::from_millis(16), RATE, 0.016)
                .tick,
            102.0
        );
        assert!(clock.previous.is_none());
    }

    #[test]
    fn seek_and_round_discontinuity_discard_previous_sample() {
        let (mut clock, arrival) = playing_clock(Instant::now());
        assert!(
            clock
                .sample(arrival + Duration::from_millis(10), RATE, 0.016)
                .tick
                > 102.0
        );
        let seek = arrival + Duration::from_millis(16);
        clock.ingest(105.0, RATE, seek, true);
        assert_eq!(
            clock
                .sample(seek + Duration::from_millis(10), RATE, 0.016)
                .tick,
            105.0
        );
        let new_round = seek + Duration::from_millis(16);
        clock.ingest(2.0, RATE, new_round, true);
        assert_eq!(
            clock
                .sample(new_round + Duration::from_millis(10), RATE, 0.016)
                .tick,
            2.0
        );
        assert!(clock.previous.is_none());
    }
}
