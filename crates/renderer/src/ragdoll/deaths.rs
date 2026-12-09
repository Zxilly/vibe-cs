//! Viewport replay camera and durable death records.

use std::{
    collections::HashMap,
    ops::{Deref, DerefMut},
    sync::Arc,
};

use crate::{
    camera::CameraRig,
    scene::{RenderCombatEvent, RenderPlayerState, SceneFrameSnapshot},
};

use super::{RagdollHitZone, RagdollManager};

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
    last_live: HashMap<String, (f64, RenderPlayerState)>,
    // The round event feed can replay a kill after its victim has respawned.
    respawns: HashMap<String, (f64, f64)>,
    timeline: Option<(Option<u32>, f64)>,
    previous_round_tick: Option<f64>,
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
                self.last_live.retain(|_, (at, _)| *at <= tick);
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
                attacker_id,
                attacker_position,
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
            let mut death = RecordedPlayerDeath {
                tick: *death_tick,
                attacker_position: attacker_position.or_else(|| {
                    let id = attacker_id.as_deref()?;
                    self.last_live
                        .get(id)
                        .filter(|(at, _)| *at <= *death_tick)
                        .map(|(_, p)| p.position)
                        .or_else(|| {
                            snapshot
                                .players
                                .iter()
                                .find(|p| p.id == id)
                                .map(|p| p.position)
                        })
                }),
                player: None,
                event: Some(event.clone()),
            };
            death.capture_player(
                self.last_live
                    .get(victim_id)
                    .filter(|(at, _)| *at <= *death_tick)
                    .map(|(_, p)| p),
                snapshot.players.iter().find(|p| p.id == *victim_id),
            );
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
                ragdolls.remove_player(&player.id);
            }
            if !player.alive && !self.players.contains_key(&player.id) {
                let mut death = RecordedPlayerDeath {
                    tick,
                    attacker_position: None,
                    player: None,
                    event: None,
                };
                death.capture_player(self.last_live.get(&player.id).map(|(_, p)| p), Some(player));
                self.players.insert(player.id.clone(), death);
            }
            if let Some(death) = self.players.get_mut(&player.id) {
                if death.player.is_none() {
                    death.capture_player(None, Some(player));
                }
            } else if let Some((at, live)) = self.last_live.get_mut(&player.id) {
                *at = tick;
                live.clone_from(player);
            } else {
                self.last_live
                    .insert(player.id.clone(), (tick, player.clone()));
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
