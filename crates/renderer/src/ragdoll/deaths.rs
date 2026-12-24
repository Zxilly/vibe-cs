//! Viewport replay camera and durable death records.

use std::{
    collections::HashMap,
    ops::{Deref, DerefMut},
    sync::Arc,
};

use glam::Vec3;

use crate::{
    animation_rig::MAX_STEP_TELEPORT,
    camera::CameraRig,
    scene::{RenderCombatEvent, RenderPlayerState, SceneFrameSnapshot},
};

use super::{RagdollHitZone, RagdollManager};

const MAX_OBSERVATION_GAP_SEC: f64 = 0.25;

/// Camera and watched-player state for one viewport's replay timeline.
#[derive(Debug, Default)]
pub struct ViewportCamera {
    pub(crate) rig: CameraRig,
    pub(crate) recorded_deaths: RecordedDeaths,
    pub(crate) ragdoll_manager: RagdollManager,
    pub(crate) watched_player_id: Option<String>,
}

impl ViewportCamera {
    pub(crate) fn clear_deaths(&mut self) {
        self.recorded_deaths = RecordedDeaths::default();
        self.ragdoll_manager.clear();
        self.watched_player_id = None;
    }
}

impl Deref for ViewportCamera {
    type Target = CameraRig;

    fn deref(&self) -> &Self::Target {
        &self.rig
    }
}

impl DerefMut for ViewportCamera {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.rig
    }
}

#[derive(Debug, Default)]
pub(crate) struct RecordedDeaths {
    pub(crate) players: HashMap<String, RecordedPlayerDeath>,
    last_live: HashMap<String, LivePawn>,
    // The round event feed can replay a kill after its victim has respawned.
    respawns: HashMap<String, (f64, f64)>,
    timeline: Option<(Option<u32>, f64)>,
    previous_round_tick: Option<f64>,
}

#[derive(Debug)]
struct LivePawn {
    tick: f64,
    player: RenderPlayerState,
    eye: Option<Vec3>,
    velocity: Option<Vec3>,
}

impl LivePawn {
    fn eye_position(player: &RenderPlayerState) -> Option<Vec3> {
        Some(Vec3::from_array(player.position) + Vec3::Z * player.eye_offset_z?)
    }

    fn new(tick: f64, player: &RenderPlayerState) -> Self {
        Self {
            tick,
            player: player.clone(),
            eye: Self::eye_position(player),
            velocity: None,
        }
    }

    fn observe(&mut self, player: &RenderPlayerState, tick: f64, rate: f64) {
        // The client samples the eye once per distinct tick. This avoids
        // counting a jump crouch's instantaneous hull resize as an impulse.
        let ticks = tick.floor() - self.tick.floor();
        if ticks > 0.0 {
            let eye = Self::eye_position(player);
            self.velocity = self.eye.zip(eye).and_then(|(previous, current)| {
                let delta = current - previous;
                if ticks > MAX_OBSERVATION_GAP_SEC * rate
                    || delta.length_squared() > MAX_STEP_TELEPORT * MAX_STEP_TELEPORT
                {
                    return None;
                }
                let mut velocity = delta * (rate / ticks) as f32;
                if player.on_ground {
                    let limit = 0.5 * velocity.truncate().length();
                    velocity.z = velocity.z.clamp(-limit, limit);
                }
                Some(self.velocity.unwrap_or_default().lerp(velocity, 0.2))
            });
            self.eye = eye;
        }
        self.tick = tick;
        self.player.clone_from(player);
    }
}

#[derive(Debug)]
pub(crate) struct RecordedPlayerDeath {
    pub(crate) tick: f64,
    pub(crate) attacker_position: Option<[f32; 3]>,
    pub(crate) player: Option<Arc<RenderPlayerState>>,
    pub(crate) event: Option<RenderCombatEvent>,
}

impl RecordedPlayerDeath {
    pub(crate) fn age(&self, tick: f64, tick_rate: f64) -> f32 {
        ((tick - self.tick) / tick_rate.max(1.0)).max(0.0) as f32
    }

    pub(crate) fn hit_zone(&self) -> RagdollHitZone {
        match self.event.as_ref() {
            Some(
                RenderCombatEvent::Kill { headshot: true, .. }
                | RenderCombatEvent::Kill {
                    hitgroup: Some(1), ..
                },
            ) => RagdollHitZone::Head,
            Some(RenderCombatEvent::Kill {
                hitgroup: Some(3), ..
            }) => RagdollHitZone::Stomach,
            _ => RagdollHitZone::Chest,
        }
    }

    fn capture_player(
        &mut self,
        last_live: Option<&RenderPlayerState>,
        sampled: Option<&RenderPlayerState>,
    ) {
        let (victim_id, position, yaw) = match self.event.as_ref() {
            Some(RenderCombatEvent::Kill {
                victim_id,
                victim_position,
                ragdoll_origin,
                death_yaw,
                ..
            }) => (
                Some(victim_id),
                ragdoll_origin.or(*victim_position),
                *death_yaw,
            ),
            _ => (None, None, None),
        };
        let mut player = last_live.or(sampled).cloned().or_else(|| {
            Some(RenderPlayerState {
                id: victim_id?.clone(),
                position: position?,
                ..Default::default()
            })
        });
        if let Some(player) = player.as_mut() {
            player.alive = false;
            player.health = 0;
            player.position = position.unwrap_or(player.position);
            player.yaw = yaw.unwrap_or(player.yaw);
        }
        self.player = player.map(Arc::new);
    }
}

impl RecordedDeaths {
    /// Only launch a speculative solve for a pawn observed alive on this frame.
    /// Keep the authoritative death and respawn history untouched.
    pub(crate) fn preview_death(
        &self,
        event: &RenderCombatEvent,
        snapshot: &SceneFrameSnapshot,
    ) -> Option<RecordedPlayerDeath> {
        let RenderCombatEvent::Kill {
            victim_id, tick, ..
        } = event
        else {
            return None;
        };
        if *tick <= snapshot.tick
            || self.players.contains_key(victim_id)
            || self.last_live.get(victim_id)?.tick != snapshot.tick
        {
            return None;
        }
        Some(self.capture_kill(event, &snapshot.players))
    }

    fn capture_kill(
        &self,
        event: &RenderCombatEvent,
        sampled: &[RenderPlayerState],
    ) -> RecordedPlayerDeath {
        let RenderCombatEvent::Kill {
            tick,
            victim_id,
            attacker_id,
            attacker_position,
            ..
        } = event
        else {
            unreachable!("only kill events create a recorded death");
        };
        let last_live = |id: &str| {
            self.last_live
                .get(id)
                .filter(|live| live.tick <= *tick)
                .map(|live| &live.player)
        };
        let mut death = RecordedPlayerDeath {
            tick: *tick,
            attacker_position: attacker_position.or_else(|| {
                let id = attacker_id.as_deref()?;
                last_live(id)
                    .or_else(|| sampled.iter().find(|p| p.id == id))
                    .map(|p| p.position)
            }),
            player: None,
            event: Some(event.clone()),
        };
        death.capture_player(
            last_live(victim_id),
            sampled.iter().find(|p| p.id == *victim_id),
        );
        death
    }

    /// An airborne corpse inherits the motion seen by the observer. A seek
    /// directly to the death has no history, so keep the packet velocity.
    pub(crate) fn airborne_velocity(&self, id: &str, death: f64, rate: f64) -> Option<[f32; 3]> {
        let live = self.last_live.get(id)?;
        if live.player.on_ground
            || !(0.0..=MAX_OBSERVATION_GAP_SEC * rate).contains(&(death - live.tick))
        {
            return None;
        }
        Some(live.velocity?.to_array())
    }

    /// Freezes the victim's appearance and root when the kill first enters the viewport.
    /// The effective actor rows are shared by camera selection, animation, and draw submission.
    pub(crate) fn apply(
        &mut self,
        snapshot: &SceneFrameSnapshot,
        ragdolls: &mut RagdollManager,
    ) -> Vec<Arc<RenderPlayerState>> {
        let tick = snapshot.tick;
        let rate = snapshot.tick_rate.max(1.0);
        let round = snapshot.round_number;
        if let Some((prev_round, prev_tick)) = self.timeline {
            if prev_round != round {
                *self = Self::default();
                self.previous_round_tick = (tick >= prev_tick).then_some(prev_tick);
                ragdolls.clear();
            } else if tick < prev_tick {
                self.players.retain(|_, d| d.tick <= tick);
                self.last_live.retain(|_, live| live.tick <= tick);
                self.respawns.retain(|_, (_, at)| *at <= tick);
            }
        }
        self.timeline = Some((round, tick));
        ragdolls.sync_timeline(tick, round);

        // The short live window can straddle a round boundary. The history is round-scoped.
        let live_events = snapshot.events.iter().filter(|event| {
            !matches!(event, RenderCombatEvent::Kill { tick, .. }
                if self.previous_round_tick.is_some_and(|previous| *tick <= previous))
        });
        for event in live_events.chain(&snapshot.round_decal_events) {
            let RenderCombatEvent::Kill {
                tick: death_tick,
                victim_id,
                ..
            } = event
            else {
                continue;
            };
            if *death_tick > tick
                || self
                    .respawns
                    .get(victim_id)
                    .is_some_and(|(old_death, _)| *death_tick <= *old_death)
                || self
                    .players
                    .get(victim_id)
                    .is_some_and(|d| d.event.is_some() && d.tick >= *death_tick)
            {
                continue;
            }
            let death = self.capture_kill(event, &snapshot.players);
            self.players.insert(victim_id.clone(), death);
        }

        for player in &snapshot.players {
            if let Some(death) = self.players.get(&player.id)
                && player.alive
                && player.health > 0
                && tick > death.tick + 2.0 * rate
            {
                self.respawns.insert(player.id.clone(), (death.tick, tick));
                self.players.remove(&player.id);
                self.last_live.remove(&player.id);
                ragdolls.remove_player(&player.id);
            }
            if !player.alive && !self.players.contains_key(&player.id) {
                let mut death = RecordedPlayerDeath {
                    tick,
                    attacker_position: None,
                    player: None,
                    event: None,
                };
                death.capture_player(
                    self.last_live.get(&player.id).map(|live| &live.player),
                    Some(player),
                );
                self.players.insert(player.id.clone(), death);
            }
            if let Some(death) = self.players.get_mut(&player.id) {
                if death.player.is_none() {
                    death.capture_player(None, Some(player));
                }
            } else if let Some(live) = self.last_live.get_mut(&player.id) {
                live.observe(player, tick, rate);
            } else {
                self.last_live
                    .insert(player.id.clone(), LivePawn::new(tick, player));
            }
        }

        let mut corpses: Vec<_> = self
            .players
            .values()
            .filter_map(|death| death.player.clone())
            .collect();
        corpses.sort_unstable_by(|a, b| a.id.cmp(&b.id));
        corpses
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f64 = 64.0;

    fn airborne() -> RenderPlayerState {
        RenderPlayerState {
            id: "victim".into(),
            alive: true,
            health: 100,
            on_ground: false,
            eye_offset_z: Some(64.0),
            ..Default::default()
        }
    }

    #[test]
    fn preview_uses_the_last_live_frame_without_publishing_the_death() {
        let replay = crate::replay_store::playback_fixture();
        let kill = replay.next_death(112.5, 113.0).unwrap();
        let mut deaths = RecordedDeaths::default();
        let mut ragdolls = RagdollManager::default();
        let mut frame = SceneFrameSnapshot {
            tick: 112.0,
            tick_rate: RATE,
            players: vec![RenderPlayerState {
                id: "bravo".into(),
                team: "CT".into(),
                ..airborne()
            }],
            ..Default::default()
        };
        assert!(deaths.preview_death(kill, &frame).is_none());
        deaths.apply(&frame, &mut ragdolls);
        frame.tick = 112.5;
        assert!(deaths.preview_death(kill, &frame).is_none());
        frame.players[0].velocity = [20.0, 40.0, 0.0];
        deaths.apply(&frame, &mut ragdolls);
        let preview = deaths.preview_death(kill, &frame).unwrap();
        assert!(deaths.players.is_empty());
        assert!(deaths.last_live["bravo"].player.alive);
        let predicted = preview.player.unwrap();
        assert!(!predicted.alive);
        assert_eq!(predicted.position, [12.0, 13.0, 14.0]);
        assert_eq!(predicted.velocity, frame.players[0].velocity);

        frame.tick = 113.0;
        frame.players.clear();
        frame.events.push(kill.clone());
        let actual = deaths.apply(&frame, &mut ragdolls);
        assert_eq!(actual[0].position, predicted.position);
        assert_eq!(actual[0].velocity, predicted.velocity);
        assert_eq!(actual[0].yaw, predicted.yaw);
        assert_eq!(actual[0].team, predicted.team);
        assert_eq!(
            deaths.players["bravo"].attacker_position,
            preview.attacker_position
        );
        assert!(deaths.preview_death(kill, &frame).is_none());
    }

    #[test]
    fn jump_crouch_samples_eye_motion_once_per_tick() {
        let mut player = airborne();
        let mut live = LivePawn::new(0.0, &player);
        player.position = [5.0, 0.0, 9.0];
        player.eye_offset_z = Some(55.0);
        live.observe(&player, 1.0, RATE);
        assert_eq!(live.velocity, Some(Vec3::X * 64.0));
        player.position[2] -= 2.0;
        live.observe(&player, 1.5, RATE);
        assert_eq!(live.velocity, Some(Vec3::X * 64.0));
        assert_eq!(live.player.position, player.position);
        player.position[2] -= 3.0;
        live.observe(&player, 2.0, RATE);
        assert!(
            live.velocity
                .unwrap()
                .abs_diff_eq(Vec3::new(51.2, 0.0, -64.0), 1e-5)
        );
    }

    #[test]
    fn grounded_steps_are_limited_and_missing_history_reverts_to_the_packet() {
        let mut player = airborne();
        let mut live = LivePawn::new(0.0, &player);
        player.on_ground = true;
        player.position = [3.0, 4.0, -12.0];
        live.observe(&player, 1.0, RATE);
        assert_eq!(live.velocity.unwrap().z, -32.0);
        player.on_ground = false;
        player.position[0] += MAX_STEP_TELEPORT + 1.0;
        live.observe(&player, 2.0, RATE);
        assert!(live.velocity.is_none());
        live.observe(&player, 3.0, RATE);
        assert_eq!(live.velocity, Some(Vec3::ZERO));
        live.observe(&player, 20.0, RATE);
        assert!(live.velocity.is_none());
        player.eye_offset_z = None;
        live.observe(&player, 21.0, RATE);
        assert!(live.velocity.is_none());
    }

    #[test]
    fn airborne_estimate_expires_at_a_seek_and_does_not_cross_a_respawn() {
        let mut deaths = RecordedDeaths::default();
        let mut ragdolls = RagdollManager::default();
        let mut frame = SceneFrameSnapshot {
            tick_rate: RATE,
            players: vec![airborne()],
            ..Default::default()
        };
        deaths.apply(&frame, &mut ragdolls);
        assert_eq!(deaths.airborne_velocity("victim", 0.0, RATE), None);
        frame.tick = 1.0;
        frame.players[0].position[2] -= 5.0;
        deaths.apply(&frame, &mut ragdolls);
        assert_eq!(
            deaths.airborne_velocity("victim", 2.0, RATE),
            Some([0.0, 0.0, -64.0])
        );
        assert_eq!(deaths.airborne_velocity("victim", 18.0, RATE), None);
        frame.tick = 2.0;
        frame.players[0].alive = false;
        deaths.apply(&frame, &mut ragdolls);
        frame.tick = 2.0 + 2.5 * RATE;
        frame.players[0].alive = true;
        deaths.apply(&frame, &mut ragdolls);
        assert_eq!(deaths.airborne_velocity("victim", frame.tick, RATE), None);
    }
}
