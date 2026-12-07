use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use source2_demo::prelude::Context;
use vibe_cs_domain::{ReplayFrame, RoundSummary, TimelineEvent};

mod fields;
#[cfg(test)]
mod tests;

use self::fields::snapshot_player;
pub(crate) use self::fields::{
    exact_handle, pawn_position, reconstruct_cell_position, unsigned, vector3,
};

const CELL_WIDTH: f64 = 512.0;
// The packed skeleton origin uses even cell indices in current CS2 demos:
// e.g. 30 * 512 - 16384 + 856.03125 = -167.96875 in Mirage.
const MAX_CELL_OFFSET: f64 = 1024.0;
const MAX_COORDINATE: f64 = 16_384.0;
const REPLAY_DETAIL_KEY: &str = "_entity_replay";
const REPLAY_UNAVAILABLE_DETAIL_KEY: &str = "_entity_replay_unavailable";
const MAX_DECODED_FRAMES: usize = vibe_cs_domain::REPLAY_MAX_FRAMES;
const MAX_DECODED_PLAYERS_PER_FRAME: usize = 64;

/// Bounds entity-state sampling independently from the game-event limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EntityReplayLimits {
    /// Minimum number of demo ticks between retained entity frames.
    pub sample_every_ticks: u32,
    /// Maximum retained entity frames for one analysis.
    pub maximum_frames: usize,
    /// Maximum fully linked players accepted in one frame.
    pub maximum_players_per_frame: usize,
}

impl Default for EntityReplayLimits {
    fn default() -> Self {
        Self {
            sample_every_ticks: 16,
            maximum_frames: vibe_cs_domain::REPLAY_MAX_FRAMES,
            maximum_players_per_frame: 24,
        }
    }
}

#[derive(Debug, Default)]
pub(crate) struct EntityReplayCapture {
    limits: EntityReplayLimits,
    last_sample_tick: Option<u32>,
    frames: Vec<ReplayFrame>,
    unavailable_reason: Option<String>,
    pub(super) saw_steam_controller: bool,
    pub(super) saw_exact_pawn_link: bool,
    pub(super) saw_position: bool,
}

impl EntityReplayCapture {
    pub(crate) fn new(limits: EntityReplayLimits) -> Self {
        let unavailable_reason = (limits.sample_every_ticks == 0
            || limits.maximum_frames == 0
            || limits.maximum_players_per_frame == 0)
            .then(|| "entity replay sampling is disabled by its configured limits".to_owned());
        Self {
            limits,
            unavailable_reason,
            ..Self::default()
        }
    }

    pub(crate) fn capture_tick(&mut self, context: &Context) {
        if self.unavailable_reason.is_some() {
            return;
        }
        let tick = context.tick();
        if self
            .last_sample_tick
            .is_some_and(|previous| tick.saturating_sub(previous) < self.limits.sample_every_ticks)
        {
            return;
        }
        self.last_sample_tick = Some(tick);
        if self.frames.len() >= self.limits.maximum_frames {
            self.frames.clear();
            self.unavailable_reason = Some(format!(
                "entity replay exceeded the configured {} frame limit",
                self.limits.maximum_frames
            ));
            return;
        }

        let mut players = BTreeMap::new();
        for controller in context
            .entities()
            .iter()
            .filter(|entity| entity.class().name() == "CCSPlayerController")
        {
            let Some(player) = snapshot_player(context, controller, self) else {
                continue;
            };
            if players.insert(player.id.clone(), player).is_some() {
                self.frames.clear();
                self.unavailable_reason =
                    Some("multiple controllers resolved to the same Steam identity".to_owned());
                return;
            }
            if players.len() > self.limits.maximum_players_per_frame {
                self.frames.clear();
                self.unavailable_reason = Some(format!(
                    "entity replay exceeded the configured {} players-per-frame limit",
                    self.limits.maximum_players_per_frame
                ));
                return;
            }
        }
        if !players.is_empty() {
            self.frames.push(ReplayFrame {
                weapon_fires: Vec::new(),
                tick: u64::from(tick),
                players: players.into_values().collect(),
                projectiles: Vec::new(),
                bomb: None,
            });
        }
    }

    pub(crate) fn into_parts(self) -> (Vec<ReplayFrame>, Option<String>) {
        if let Some(reason) = self.unavailable_reason {
            return (Vec::new(), Some(reason));
        }
        if !self.frames.is_empty() {
            return (self.frames, None);
        }
        let reason = if !self.saw_steam_controller {
            "no CCSPlayerController with a non-zero Steam identity was decoded"
        } else if !self.saw_exact_pawn_link {
            "no controller resolved to an exact-serial CCSPlayerPawn handle"
        } else if !self.saw_position {
            "linked pawns did not expose a complete finite world position"
        } else {
            "linked pawns did not expose complete yaw, health, armor, life-state, and weapon state"
        };
        (Vec::new(), Some(reason.to_owned()))
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReplayEnvelope {
    frames: Vec<ReplayFrame>,
}

pub(crate) fn attach_entity_replay(
    rounds: &mut [RoundSummary],
    frames: &[ReplayFrame],
    unavailable_reason: Option<&str>,
) {
    let mut attached = false;
    for round in rounds.iter_mut() {
        let round_frames = frames
            .iter()
            .filter(|frame| frame.tick >= round.start_tick && frame.tick <= round.end_tick)
            .cloned()
            .collect::<Vec<_>>();
        if round_frames.is_empty() {
            continue;
        }
        let Some(detail) = round
            .events
            .first_mut()
            .and_then(|event| event.detail.as_object_mut())
        else {
            continue;
        };
        detail.insert(
            REPLAY_DETAIL_KEY.to_owned(),
            serde_json::to_value(ReplayEnvelope {
                frames: round_frames,
            })
            .expect("ReplayFrame serialization cannot fail"),
        );
        attached = true;
    }
    if attached {
        return;
    }
    let reason = unavailable_reason.unwrap_or("no entity snapshots fell within decoded rounds");
    if let Some(detail) = rounds
        .first_mut()
        .and_then(|round| round.events.first_mut())
        .and_then(|event| event.detail.as_object_mut())
    {
        detail.insert(
            REPLAY_UNAVAILABLE_DETAIL_KEY.to_owned(),
            Value::String(reason.to_owned()),
        );
    }
}

pub(crate) fn embedded_entity_replay(events: &[TimelineEvent]) -> Result<Vec<ReplayFrame>, String> {
    let mut frames = Vec::new();
    for value in events
        .iter()
        .filter_map(|event| event.detail.get(REPLAY_DETAIL_KEY))
    {
        let envelope: ReplayEnvelope = serde_json::from_value(value.clone())
            .map_err(|error| format!("invalid embedded entity replay: {error}"))?;
        frames.extend(envelope.frames);
        if frames.len() > MAX_DECODED_FRAMES {
            return Err(format!(
                "embedded entity replay exceeds {MAX_DECODED_FRAMES} frames"
            ));
        }
    }
    frames.sort_by_key(|frame| frame.tick);
    if frames.windows(2).any(|pair| pair[0].tick == pair[1].tick) {
        return Err("embedded entity replay contains duplicate frame ticks".to_owned());
    }
    for frame in &frames {
        let mut identities = BTreeSet::new();
        if frame.players.is_empty()
            || frame.players.len() > MAX_DECODED_PLAYERS_PER_FRAME
            || frame.players.iter().any(|player| {
                player.id.is_empty()
                    || player.name.is_empty()
                    || !matches!(player.team.as_str(), "T" | "CT")
                    || player.health > 200
                    || player.armor > 200
                    || (player.alive && player.weapon.is_empty())
                    || !player.yaw.is_finite()
                    || player.position.iter().any(|value| !value.is_finite())
                    || !identities.insert(player.id.as_str())
            })
        {
            return Err("embedded entity replay contains invalid player state".to_owned());
        }
    }
    Ok(frames)
}

pub(crate) fn entity_replay_unavailable_reason(events: &[TimelineEvent]) -> Option<String> {
    events.iter().find_map(|event| {
        event
            .detail
            .get(REPLAY_UNAVAILABLE_DETAIL_KEY)
            .and_then(Value::as_str)
            .map(str::to_owned)
    })
}
