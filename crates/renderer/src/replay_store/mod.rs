//! Native ARPL v18 replay decoding and tick-addressed evaluation for the renderer.

mod cadence;
mod camera;
mod combat;
mod decals;
mod drops;
mod frames;
mod interpolation;
mod looks;
mod motion;
mod pose;
mod props;
mod snapshot;
mod supplements;
mod view;
mod wire;

#[cfg(test)]
mod test_wire;
#[cfg(test)]
mod tests;

use std::{ops::Range, sync::Arc};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::{CameraMode, RenderCameraSample, RenderCombatEvent};
use combat::Combat;
use decals::Decals;
use frames::ReplayFrames;
pub(crate) use interpolation::RemoteTime;
use props::Prop;
use supplements::{Rounds, finite};
pub(crate) use wire::MAX_PLAYERS;
use wire::{Reader, require};

pub use decals::ReplayDecalCursor;
pub use looks::ReplayLookCosmetics;
pub use supplements::{
    ReplayBombPhase, ReplayBombTransition, ReplayBreakableTransition, ReplayCameraDiagnostic,
    ReplayRound, ReplaySupplements,
};

/// Malformed data encountered while loading an ARPL replay or its metadata.
#[derive(Debug, Error)]
pub enum ReplayStoreError {
    #[error("invalid replay data: {0}")]
    Invalid(&'static str),
    #[error("could not inflate ARPL: {0}")]
    Inflate(#[from] std::io::Error),
    #[error("invalid ARPL JSON record: {0}")]
    Json(#[from] serde_json::Error),
}

type Result<T> = std::result::Result<T, ReplayStoreError>;

#[cfg(test)]
pub(crate) fn playback_fixture() -> NativeReplayStore {
    let data = NativeReplayData::decode(&test_wire::envelope(&test_wire::payload())).unwrap();
    NativeReplayStore::new(Arc::new(data), ReplaySupplements::default()).unwrap()
}

/// Stable roster identity. The active T/CT side is part of the per-sample look.
#[derive(Debug)]
pub struct ReplayRosterEntry {
    pub id: String,
    pub name: String,
    pub team: &'static str,
}

/// Recording frame grid for resolving which server packets CS2 presented.
/// Replay inspection outside an edited shot has no recording grid.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplayShot {
    pub start_tick: u64,
    pub fps: u32,
    pub pov: Option<crate::scene::RenderPovPresentation>,
}

/// Viewport controls independent of playback time and replay data.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ReplayViewControl {
    pub mode: Option<CameraMode>,
    pub selected_player_id: Option<String>,
    pub show_players: bool,
    pub show_utilities: bool,
    pub show_bomb: bool,
    pub cutaway: bool,
    pub camera_aspect_ratio: Option<f32>,
    pub shot: Option<ReplayShot>,
    pub live_pose: Option<crate::scene::ReplayCameraPose>,
}

/// An absolute seek anchor and the controls for a viewport's native replay clock.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplayPlaybackControl {
    pub tick: f64,
    pub playing: bool,
    pub rate: f64,
    pub seek_revision: u64,
    #[serde(with = "playback_view")]
    pub view: ReplayViewControl,
}

mod playback_view {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    use super::{CameraMode, ReplayViewControl};

    const PLAYERS: u8 = 1;
    const UTILITIES: u8 = 2;
    const BOMB: u8 = 4;
    const ALL_LAYERS: u8 = PLAYERS | UTILITIES | BOMB;

    #[derive(Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct View {
        mode: Option<CameraMode>,
        #[serde(skip_serializing_if = "Option::is_none")]
        selected_player_id: Option<String>,
        #[serde(default = "all_layers", skip_serializing_if = "shows_all_layers")]
        layers: u8,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        cutaway: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        camera_aspect_ratio: Option<f32>,
        #[serde(skip_serializing_if = "Option::is_none")]
        shot: Option<super::ReplayShot>,
        #[serde(skip_serializing_if = "Option::is_none")]
        live_pose: Option<crate::scene::ReplayCameraPose>,
    }

    fn all_layers() -> u8 {
        ALL_LAYERS
    }

    #[expect(
        clippy::trivially_copy_pass_by_ref,
        reason = "serde skip predicate takes a reference"
    )]
    fn shows_all_layers(&layers: &u8) -> bool {
        layers == ALL_LAYERS
    }

    pub(super) fn serialize<S: Serializer>(
        view: &ReplayViewControl,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        View {
            mode: view.mode,
            selected_player_id: view.selected_player_id.clone(),
            layers: (u8::from(view.show_players) * PLAYERS)
                | (u8::from(view.show_utilities) * UTILITIES)
                | (u8::from(view.show_bomb) * BOMB),
            cutaway: view.cutaway,
            camera_aspect_ratio: view.camera_aspect_ratio,
            shot: view.shot,
            live_pose: view.live_pose,
        }
        .serialize(serializer)
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<ReplayViewControl, D::Error> {
        let view = View::deserialize(deserializer)?;
        Ok(ReplayViewControl {
            mode: view.mode,
            selected_player_id: view.selected_player_id,
            show_players: view.layers & PLAYERS != 0,
            show_utilities: view.layers & UTILITIES != 0,
            show_bomb: view.layers & BOMB != 0,
            cutaway: view.cutaway,
            camera_aspect_ratio: view.camera_aspect_ratio,
            shot: view.shot,
            live_pose: view.live_pose,
        })
    }
}

/// Immutable match data. Viewport cameras, cuts and round overlays are
/// supplied separately so a lens change can keep the parsed samples.
#[derive(Debug)]
pub struct NativeReplayData {
    replay: ReplayFrames,
    combat: Combat,
    props: Vec<Prop>,
}

/// A viewport's replay with its own camera and match annotations.
#[derive(Debug)]
pub struct NativeReplayStore {
    data: Arc<NativeReplayData>,
    rounds: Rounds,
    decals: Decals,
    bomb_transitions: Vec<ReplayBombTransition>,
    bomb_plants: Vec<f64>,
    breakable_transitions: Vec<RenderCombatEvent>,
    camera_samples: Vec<RenderCameraSample>,
    camera_path: Vec<RenderCameraSample>,
    camera_aspect_ratio: Option<f32>,
}

impl NativeReplayData {
    /// Decode a whole ARPL v18 replay and validate its lookup tables.
    ///
    /// # Errors
    /// Returns a replay error for an invalid envelope or data record.
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        let payload = wire::inflate(bytes)?;
        let mut reader = Reader(&payload);
        let replay = ReplayFrames::read(&mut reader)?;
        let combat = Combat::read(&mut reader, &replay)?;
        let props = props::read_props(&mut reader, &replay.fidelity, &replay.strings)?;
        require(reader.0.is_empty(), "trailing ARPL payload bytes")?;
        Ok(Self {
            replay,
            combat,
            props,
        })
    }
}

impl NativeReplayStore {
    /// Prepare shot-specific schedules against previously decoded samples.
    ///
    /// # Errors
    /// Returns a replay error for invalid viewport supplements.
    pub fn new(data: Arc<NativeReplayData>, supplements: ReplaySupplements) -> Result<Self> {
        let NativeReplayData {
            replay,
            combat,
            props,
        } = data.as_ref();
        let rounds = Rounds::new(supplements.rounds.unwrap_or_default())?;
        let mut bomb_transitions = supplements
            .bomb_transitions
            .unwrap_or_else(|| snapshot::bomb_transitions(replay, &rounds));
        require(
            bomb_transitions
                .iter()
                .all(|event| event.tick.is_finite() && finite(&event.position)),
            "bomb transitions",
        )?;
        bomb_transitions.sort_by(|a, b| a.tick.total_cmp(&b.tick));
        let bomb_plants = bomb_transitions
            .iter()
            .filter(|event| event.event == ReplayBombPhase::Planted)
            .map(|event| event.tick)
            .collect();

        let mut breakable_transitions = supplements
            .breakable_transitions
            .unwrap_or_else(|| props.iter().flat_map(Prop::breaks).collect());
        require(
            breakable_transitions.iter().all(|event| {
                event.tick.is_finite()
                    && finite(&event.position)
                    && event.half_extents.as_ref().is_none_or(|size| finite(size))
            }),
            "breakable transitions",
        )?;
        breakable_transitions.sort_by(|a, b| a.tick.total_cmp(&b.tick));
        let breakable_transitions = breakable_transitions
            .into_iter()
            .map(RenderCombatEvent::from)
            .collect();
        let decals = Decals::new(replay, combat, &bomb_transitions, &rounds);

        let camera_aspect_ratio = supplements.camera_aspect_ratio;
        require(
            camera_aspect_ratio.is_none_or(|ratio| ratio.is_finite() && ratio > 0.0),
            "camera aspect ratio",
        )?;
        let mut camera_samples = supplements.camera_samples.unwrap_or_default();
        camera::prepare(
            &mut camera_samples,
            supplements
                .camera_diagnostics
                .as_deref()
                .unwrap_or_default(),
        )?;
        let camera_path = if let Some(mut path) = supplements.camera_path {
            camera::prepare(&mut path, &[])?;
            path
        } else {
            camera_samples.clone()
        };

        Ok(Self {
            data,
            rounds,
            decals,
            bomb_transitions,
            bomb_plants,
            breakable_transitions,
            camera_samples,
            camera_path,
            camera_aspect_ratio,
        })
    }

    /// Inclusive bounds of the recorded samples. An empty replay has bounds `(0, 0)`.
    pub fn tick_bounds(&self) -> (f64, f64) {
        (
            f64::from(self.data.replay.fidelity.start_tick),
            f64::from(self.data.replay.fidelity.end_tick),
        )
    }

    pub fn tick_rate(&self) -> f64 {
        self.data.replay.fidelity.tick_rate
    }

    /// Peek without advancing the viewport's event cursor. Simultaneous deaths
    /// must follow the same victim order used for corpse separation.
    pub(crate) fn next_death(&self, tick: f64, through: f64) -> Option<&RenderCombatEvent> {
        fn victim(event: &RenderCombatEvent) -> &str {
            let RenderCombatEvent::Kill { victim_id, .. } = event else {
                unreachable!("the death stream only contains kills")
            };
            victim_id
        }
        let deaths = &self.data.combat.deaths;
        let first = deaths.partition_point(|death| event_tick(death) <= tick);
        let at = event_tick(deaths.get(first)?);
        if at > through || self.rounds.index(tick)? != self.rounds.index(at)? {
            return None;
        }
        deaths[first..]
            .iter()
            .take_while(|event| event_tick(event) == at)
            .min_by_key(|event| victim(event))
    }

    pub fn frame_count(&self) -> usize {
        self.data.replay.fidelity.frame_count
    }

    pub fn roster(&self) -> &[ReplayRosterEntry] {
        &self.data.replay.roster
    }

    /// All observed roster/look pairs, once per pair, including inventory cosmetics.
    pub fn all_roster_cosmetic_hints(
        &self,
    ) -> impl Iterator<Item = (&ReplayRosterEntry, &ReplayLookCosmetics)> {
        self.data
            .replay
            .cosmetic_hints
            .iter()
            .map(|&(actor, look)| {
                (
                    &self.data.replay.roster[usize::from(actor)],
                    &self.data.replay.looks[usize::from(look)],
                )
            })
    }
}

fn lerp(a: f32, b: f32, alpha: f64) -> f32 {
    (f64::from(a) + (f64::from(b) - f64::from(a)) * alpha) as f32
}

fn lerp_vec(a: [f32; 3], b: [f32; 3], alpha: f64) -> [f32; 3] {
    std::array::from_fn(|axis| lerp(a[axis], b[axis], alpha))
}

fn lerp_angle(a: f32, b: f32, alpha: f64) -> f32 {
    let a = f64::from(a);
    let delta = (f64::from(b) - a + 180.0).rem_euclid(360.0) - 180.0;
    (a + delta * alpha) as f32
}

fn tick_window<T>(values: &[T], start: f64, end: f64, tick: impl Fn(&T) -> f64) -> Range<usize> {
    values.partition_point(|value| tick(value) < start)
        ..values.partition_point(|value| tick(value) <= end)
}

fn event_tick(event: &RenderCombatEvent) -> f64 {
    match event {
        RenderCombatEvent::Fire { tick, .. }
        | RenderCombatEvent::Impact { tick, .. }
        | RenderCombatEvent::Hurt { tick, .. }
        | RenderCombatEvent::Kill { tick, .. }
        | RenderCombatEvent::GrenadeDetonate { tick, .. }
        | RenderCombatEvent::Breakable { tick, .. }
        | RenderCombatEvent::Bomb { tick, .. } => *tick,
    }
}
