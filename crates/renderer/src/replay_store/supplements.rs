use serde::{Deserialize, Deserializer};

use crate::{RenderCameraSample, RenderCombatEvent, RenderDroppedWeapon};

use super::{Result, wire::require};

/// Match metadata supplied alongside ARPL. Combat events and dynamic props are decoded from ARPL.
#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ReplaySupplements {
    pub rounds: Option<Vec<ReplayRound>>,
    pub breakable_transitions: Option<Vec<ReplayBreakableTransition>>,
    pub bomb_transitions: Option<Vec<ReplayBombTransition>>,
    pub dropped_weapon_schedules: Option<Vec<ReplayDropSchedule>>,
    #[serde(deserialize_with = "deserialize_samples")]
    pub camera_samples: Option<Vec<RenderCameraSample>>,
    pub camera_diagnostics: Option<Vec<ReplayCameraDiagnostic>>,
    pub camera_path: Option<Vec<RenderCameraSample>>,
    pub camera_aspect_ratio: Option<f32>,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplayRound {
    pub start_tick: f64,
    pub end_tick: f64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplayBreakableTransition {
    pub tick: f64,
    pub entity_index: usize,
    pub position: [f32; 3],
    #[serde(default)]
    pub half_extents: Option<[f32; 3]>,
}

impl From<ReplayBreakableTransition> for RenderCombatEvent {
    fn from(value: ReplayBreakableTransition) -> Self {
        Self::Breakable {
            tick: value.tick,
            entity_index: value.entity_index,
            position: value.position,
            half_extents: value.half_extents,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ReplayBombPhase {
    Planted,
    Exploded,
    Defused,
}

impl ReplayBombPhase {
    pub(super) fn from_state(state: &str) -> Option<Self> {
        if state.eq_ignore_ascii_case("planted") {
            Some(Self::Planted)
        } else if state.eq_ignore_ascii_case("exploded") {
            Some(Self::Exploded)
        } else if state.eq_ignore_ascii_case("defused") {
            Some(Self::Defused)
        } else {
            None
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Planted => "planted",
            Self::Exploded => "exploded",
            Self::Defused => "defused",
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplayBombTransition {
    pub tick: f64,
    pub event: ReplayBombPhase,
    pub position: [f32; 3],
}

impl ReplayBombTransition {
    pub(super) fn render_event(&self) -> RenderCombatEvent {
        RenderCombatEvent::Bomb {
            tick: self.tick,
            event: self.event.name().to_owned(),
            position: self.position,
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplayDropSchedule {
    pub start_tick: f64,
    pub end_tick: f64,
    pub changes: Vec<ReplayDropChange>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplayDropChange {
    pub tick: f64,
    pub weapons: Vec<RenderDroppedWeapon>,
}

impl ReplayDropSchedule {
    pub(super) fn prepare(&mut self) -> Result<()> {
        require(
            valid_range(self.start_tick, self.end_tick),
            "drop schedule range",
        )?;
        require(
            self.changes.iter().all(|change| {
                (self.start_tick..=self.end_tick).contains(&change.tick)
                    && change.weapons.iter().all(|weapon| {
                        finite(&weapon.position)
                            && finite(&weapon.angles)
                            && weapon
                                .paint
                                .as_ref()
                                .is_none_or(|paint| (0.0..=1.0).contains(&paint.wear))
                    })
            }),
            "drop schedule state",
        )?;
        self.changes.sort_by(|a, b| a.tick.total_cmp(&b.tick));
        Ok(())
    }

    pub(super) fn weapons_at(&self, tick: f64) -> Vec<RenderDroppedWeapon> {
        if !(self.start_tick..=self.end_tick).contains(&tick) {
            return Vec::new();
        }
        let index = self.changes.partition_point(|change| change.tick <= tick);
        index
            .checked_sub(1)
            .map_or_else(Vec::new, |index| self.changes[index].weapons.clone())
    }
}

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ReplayCameraDiagnostic {
    pub inside_solid: bool,
    pub near_wall: bool,
    pub crossed_surface: bool,
    pub head_occluded: Option<bool>,
    pub chest_occluded: Option<bool>,
    pub target_in_view: Option<bool>,
}

impl ReplayCameraDiagnostic {
    pub(super) fn has_issue(&self) -> bool {
        self.inside_solid
            || self.near_wall
            || self.crossed_surface
            || self.head_occluded == Some(true)
            || self.chest_occluded == Some(true)
            || self.target_in_view == Some(false)
    }
}

fn deserialize_samples<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<Option<Vec<RenderCameraSample>>, D::Error> {
    #[derive(Deserialize)]
    struct SourceCameraSample {
        tick: f64,
        position: SourcePoint,
        quaternion: [f32; 4],
        fov: f32,
    }

    #[derive(Deserialize)]
    struct SourcePoint {
        x: f32,
        y: f32,
        z: f32,
    }

    #[derive(Deserialize)]
    #[serde(untagged)]
    enum CameraSample {
        Render(RenderCameraSample),
        Source(SourceCameraSample),
    }

    Ok(
        Option::<Vec<CameraSample>>::deserialize(deserializer)?.map(|samples| {
            samples
                .into_iter()
                .map(|sample| match sample {
                    CameraSample::Render(sample) => sample,
                    CameraSample::Source(sample) => RenderCameraSample {
                        tick: sample.tick,
                        position: [sample.position.x, sample.position.y, sample.position.z],
                        quaternion: Some(sample.quaternion),
                        yaw: 0.0,
                        pitch: 0.0,
                        fov: sample.fov,
                        has_issue: false,
                    },
                })
                .collect()
        }),
    )
}

pub(super) fn finite(values: &[f32]) -> bool {
    values.iter().all(|value| value.is_finite())
}

fn valid_range(start: f64, end: f64) -> bool {
    start.is_finite() && end.is_finite() && start <= end
}

#[derive(Debug)]
pub(super) struct Rounds {
    ranges: Vec<ReplayRound>,
    prefix_end: Vec<f64>,
}

impl Rounds {
    pub(super) fn new(ranges: Vec<ReplayRound>) -> Result<Self> {
        require(
            ranges
                .iter()
                .all(|range| valid_range(range.start_tick, range.end_tick))
                && ranges
                    .windows(2)
                    .all(|pair| pair[0].start_tick <= pair[1].start_tick),
            "round ranges",
        )?;
        // Keep the first matching round at shared endpoints and in overlapping ranges.
        let prefix_end = ranges
            .iter()
            .scan(f64::NEG_INFINITY, |end, range| {
                *end = end.max(range.end_tick);
                Some(*end)
            })
            .collect();
        Ok(Self { ranges, prefix_end })
    }

    pub(super) fn index(&self, tick: f64) -> Option<usize> {
        if self.ranges.is_empty() {
            return Some(0);
        }
        let index = self.prefix_end.partition_point(|&end| end < tick);
        self.ranges
            .get(index)
            .filter(|range| range.start_tick <= tick)
            .map(|_| index)
    }

    pub(super) fn number(&self, index: usize) -> Option<u32> {
        self.ranges.get(index)?;
        u32::try_from(index + 1).ok()
    }

    pub(super) fn start(&self, index: usize) -> f64 {
        self.ranges
            .get(index)
            .map_or(f64::NEG_INFINITY, |round| round.start_tick)
    }

    pub(super) fn bucket_count(&self) -> usize {
        self.ranges.len().max(1)
    }
}
