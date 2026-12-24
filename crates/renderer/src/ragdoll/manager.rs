//! Scrub-safe multi-player ragdoll lifecycle manager.

use std::{collections::HashMap, sync::Arc};

use vibe_cs_source_assets::{NativeBoneTransform, NativeKitSkeleton};

use super::{
    CorpsePose, RagdollClock, RagdollHitZone, RagdollRig, RagdollSurfaceQuery, SettledCorpse,
};

/// The map and skeleton are fixed for a viewport. All per-death inputs that
/// aren't already stored in CorpsePose must match before adopting a forecast.
#[derive(Debug, PartialEq)]
struct LaunchKey {
    player_id: String,
    team: String,
    tick_rate: f64,
    velocity: [f32; 3],
    impulse: [f32; 3],
    native_impact: bool,
    hit_zone: RagdollHitZone,
    force_bone: Option<usize>,
    impact_position: Option<[f32; 3]>,
    ground_z: f32,
}

/// Manages active baked ragdolls across players with deterministic scrub and round resets.
#[derive(Debug, Default)]
pub struct RagdollManager {
    round_id: Option<u32>,
    last_tick: Option<f64>,
    corpses: HashMap<String, CorpsePose>,
    prediction: Option<(LaunchKey, CorpsePose)>,
    #[cfg(test)]
    pub(crate) predictions_used: usize,
}

impl RagdollManager {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Clears all ragdolls immediately (e.g. when loading a new map or demo).
    pub fn clear(&mut self) {
        self.corpses.clear();
        self.prediction = None;
        self.last_tick = None;
        self.round_id = None;
    }

    /// Synchronizes timeline tick & round number, deterministically clearing corpses on round
    /// change or evicting corpses whose `death_tick` is in the future after a backward seek.
    pub fn sync_timeline(&mut self, tick: f64, round_id: Option<u32>) {
        if round_id.is_some() && self.round_id.is_some() && round_id != self.round_id {
            self.corpses.clear();
            self.prediction = None;
        }
        self.round_id = round_id;

        if let Some(prev) = self.last_tick
            && tick < prev
        {
            self.prediction = None;
            self.corpses.retain(|_, corpse| corpse.death_tick <= tick);
        }
        if self
            .prediction
            .as_ref()
            .is_some_and(|(_, pose)| self.last_tick.is_some_and(|prev| prev >= pose.death_tick))
        {
            self.prediction = None;
        }
        self.last_tick = Some(tick);
    }

    /// Removes a player's corpse (e.g. if the player is alive again on the current tick).
    pub fn remove_player(&mut self, player_id: &str) {
        if self.corpses.remove(player_id).is_some() {
            self.prediction = None;
        }
    }

    /// Returns a player's active baked corpse if present.
    #[must_use]
    pub fn get(&self, player_id: &str) -> Option<&CorpsePose> {
        self.corpses.get(player_id)
    }

    /// Returns the number of cached active corpses.
    #[must_use]
    pub fn len(&self) -> usize {
        self.corpses.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.corpses.is_empty()
    }

    /// Ensures a dead player has a baked [`CorpsePose`], launching and baking one on demand
    /// with corpse-to-corpse separation against earlier deaths in the same round.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn ensure_corpse(
        &mut self,
        player_id: &str,
        team: &str,
        rig: &RagdollRig,
        skeleton: &NativeKitSkeleton,
        launch_local: &[NativeBoneTransform],
        origin: [f32; 3],
        yaw_deg: f32,
        death_tick: f64,
        tick_rate: f64,
        velocity: [f32; 3],
        impulse: [f32; 3],
        native_impact: bool,
        hit_zone: RagdollHitZone,
        force_bone: Option<usize>,
        impact_position: Option<[f32; 3]>,
        ground_z: f32,
        surface: Option<Arc<dyn RagdollSurfaceQuery>>,
        predict: bool,
    ) {
        if self
            .corpses
            .get(player_id)
            .is_some_and(|p| (p.death_tick - death_tick).abs() <= 1e-3)
        {
            return;
        }
        let safe_rate = tick_rate.max(1.0);
        let key = LaunchKey {
            player_id: player_id.to_owned(),
            team: team.to_owned(),
            tick_rate: safe_rate,
            velocity,
            impulse,
            native_impact,
            hit_zone,
            force_bone,
            impact_position,
            ground_z,
        };
        // An intervening launch changes the ordered set of collision obstacles.
        // Taking the prediction here invalidates it even on an unrelated kill.
        if let Some((prior, pose)) = self.prediction.take()
            && key == prior
            && pose.death_tick == death_tick
            && pose.origin == origin
            && pose.yaw_deg == yaw_deg
            && pose.launch_local == launch_local
        {
            if predict {
                self.prediction = Some((prior, pose));
            } else {
                #[cfg(test)]
                {
                    self.predictions_used += 1;
                }
                self.corpses.insert(key.player_id, pose);
            }
            return;
        }
        let mut earlier: Vec<_> = self
            .corpses
            .iter()
            .filter(|(id, c)| id.as_str() != player_id && c.death_tick <= death_tick)
            .collect();
        earlier.sort_unstable_by(|(id_a, a), (id_b, b)| {
            a.death_tick
                .total_cmp(&b.death_tick)
                .then_with(|| id_a.cmp(id_b))
        });
        let settled: Vec<SettledCorpse> = earlier
            .into_iter()
            .map(|(_, c)| {
                let delay = (death_tick - c.death_tick) / safe_rate;
                c.trajectory.as_settled_corpse(delay)
            })
            .collect();
        let pose = CorpsePose::prepare(
            rig,
            skeleton,
            launch_local,
            origin,
            yaw_deg,
            death_tick,
            velocity,
            impulse,
            native_impact,
            hit_zone,
            force_bone,
            impact_position,
            ground_z,
            surface,
            Some(RagdollClock {
                start_tick: death_tick,
                tick_rate: safe_rate,
            }),
            &settled,
        );
        if predict {
            self.prediction = Some((key, pose));
        } else {
            self.corpses.insert(key.player_id, pose);
        }
    }

    #[cfg(test)]
    pub(super) fn predicted(&self) -> Option<&CorpsePose> {
        self.prediction.as_ref().map(|(_, pose)| pose)
    }
}
