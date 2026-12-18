mod continuity;
#[cfg(test)]
mod continuity_tests;
mod replay_actors;
mod replay_events;
#[cfg(test)]
mod replay_tests;
#[cfg(test)]
mod tests;

pub use continuity::*;
pub use replay_actors::*;
pub use replay_events::*;

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize, Serializer};
use ts_rs::TS;
use uuid::Uuid;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct PlayerTimelineEvents {
    pub shots: Vec<u64>,
    pub kills: Vec<u64>,
    pub deaths: Vec<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct DemoTimelineEvents {
    pub tick_rate: f64,
    pub players: BTreeMap<String, PlayerTimelineEvents>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MatchAnalysis {
    pub demo_id: Uuid,
    pub map_name: String,
    pub tick_rate: f64,
    pub duration_seconds: f64,
    /// Total demo ticks reported by the parser's authoritative replay header.
    pub verified_total_ticks: Option<u32>,
    pub teams: Vec<crate::TeamSummary>,
    pub players: Vec<crate::PlayerStats>,
    pub rounds: Vec<RoundSummary>,
    pub highlights: Vec<Highlight>,
    pub timeline_events: BTreeMap<String, PlayerTimelineEvents>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MatchAnalysisInput {
    demo_id: Uuid,
    map_name: String,
    tick_rate: f64,
    duration_seconds: f64,
    verified_total_ticks: RequiredNullable<u32>,
    teams: Vec<crate::TeamSummary>,
    players: Vec<crate::PlayerStats>,
    rounds: Vec<RoundSummary>,
    highlights: Vec<Highlight>,
    timeline_events: BTreeMap<String, PlayerTimelineEvents>,
    insights: crate::AnalysisInsights,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum RequiredNullable<T> {
    Value(T),
    Null(()),
}

impl<T> RequiredNullable<T> {
    fn into_option(self) -> Option<T> {
        match self {
            Self::Value(value) => Some(value),
            Self::Null(()) => None,
        }
    }
}

pub(crate) fn deserialize_required_nullable<'de, D, T>(
    deserializer: D,
) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer)
}

impl<'de> Deserialize<'de> for MatchAnalysis {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let input = MatchAnalysisInput::deserialize(deserializer)?;
        let analysis = Self {
            demo_id: input.demo_id,
            map_name: input.map_name,
            tick_rate: input.tick_rate,
            duration_seconds: input.duration_seconds,
            verified_total_ticks: input.verified_total_ticks.into_option(),
            teams: input.teams,
            players: input.players,
            rounds: input.rounds,
            highlights: input.highlights,
            timeline_events: input.timeline_events,
        };
        if input.insights != analysis.derived_insights() {
            return Err(serde::de::Error::custom(
                "analysis insights do not match their event-derived current value",
            ));
        }
        Ok(analysis)
    }
}

/// One analyzed match.
///
/// `insights` is derived from the round events rather than stored, which is why
/// this wire mirror - not [`MatchAnalysis`] itself - is the type the bindings
/// are generated from: the struct in memory has no `insights` field, and the
/// document on the wire always does.
#[derive(Serialize, TS)]
#[ts(export, rename = "MatchAnalysis")]
struct MatchAnalysisWire<'a> {
    demo_id: &'a Uuid,
    map_name: &'a str,
    tick_rate: f64,
    duration_seconds: f64,
    verified_total_ticks: Option<u32>,
    teams: &'a [crate::TeamSummary],
    players: &'a [crate::PlayerStats],
    rounds: &'a [RoundSummary],
    highlights: &'a [Highlight],
    timeline_events: &'a BTreeMap<String, PlayerTimelineEvents>,
    insights: crate::AnalysisInsights,
}

impl Serialize for MatchAnalysis {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        MatchAnalysisWire {
            demo_id: &self.demo_id,
            map_name: &self.map_name,
            tick_rate: self.tick_rate,
            duration_seconds: self.duration_seconds,
            verified_total_ticks: self.verified_total_ticks,
            teams: &self.teams,
            players: &self.players,
            rounds: &self.rounds,
            highlights: &self.highlights,
            timeline_events: &self.timeline_events,
            insights: self.derived_insights(),
        }
        .serialize(serializer)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct RoundSummary {
    pub number: u32,
    pub start_tick: u64,
    pub end_tick: u64,
    pub winner: String,
    pub reason: String,
    pub team_a_score: u32,
    pub team_b_score: u32,
    pub events: Vec<TimelineEvent>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct TimelineEvent {
    pub id: String,
    pub tick: u64,
    pub seconds: f64,
    pub kind: EventKind,
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub actor: Option<String>,
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub target: Option<String>,
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub weapon: Option<String>,
    pub headshot: bool,
    pub penetrated: bool,
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub position: Option<[f64; 3]>,
    pub detail: serde_json::Value,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum EventKind {
    RoundStart,
    RoundEnd,
    Kill,
    Damage,
    BombPlant,
    BombDefuse,
    BombExplode,
    Grenade,
    Purchase,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct Highlight {
    pub id: String,
    pub player_id: String,
    pub round: u32,
    pub start_tick: u64,
    pub end_tick: u64,
    pub kind: HighlightKind,
    pub title: String,
    pub description: String,
    pub score: f64,
    pub tags: Vec<String>,
    pub victims: Vec<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum HighlightKind {
    MultiKill,
    Clutch,
    OneTap,
    Wallbang,
    NoScope,
    Knife,
    Taser,
    Defuse,
    Fail,
    Timeline,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct HeatPoint {
    /// Stable evidence identity within a demo analysis.
    pub id: String,
    /// Authoritative analysis round when the point came from a round-scoped API.
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub round: Option<u32>,
    /// Exact source tick for event and movement evidence.
    pub tick: u64,
    pub x: f64,
    pub y: f64,
    pub weight: f64,
    pub floor: i32,
    pub kind: String,
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub player_id: Option<String>,
    /// T/CT side at the evidence tick. This is deliberately not a stable
    /// organization identity across side swaps.
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub side: Option<String>,
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub event_kind: Option<String>,
}
