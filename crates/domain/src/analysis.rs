use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use serde::{Deserialize, Serialize, Serializer};
use sha2::{Digest, Sha256};
use ts_rs::TS;
use uuid::Uuid;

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
            insights: self.derived_insights(),
        }
        .serialize(serializer)
    }
}

impl MatchAnalysis {
    /// Replaces side-based T/CT totals with stable Team A/B identities when
    /// every competitive round carries a complete, consistent roster.
    ///
    /// The first complete round roster anchors Team A to that round's T side
    /// and Team B to its CT side. Every round winner is then attributed using
    /// that round's roster, so halftime and overtime side swaps cannot corrupt
    /// the match score. Returns `false` without mutating the analysis when the
    /// decoded evidence is incomplete or inconsistent.
    pub fn normalize_team_continuity(&mut self) -> bool {
        let Some(continuity) = TeamContinuity::derive(self) else {
            return false;
        };

        for player in &mut self.players {
            if continuity.team_a.contains(&player.steam_id) {
                "A"
            } else {
                "B"
            }
            .clone_into(&mut player.team);
        }
        for (round, result) in self.rounds.iter_mut().zip(&continuity.rounds) {
            round.winner.clone_from(&result.winner);
            round.team_a_score = result.team_a_score;
            round.team_b_score = result.team_b_score;
        }
        self.teams = vec![
            crate::TeamSummary {
                name: "Team A".to_owned(),
                side: "A".to_owned(),
                score: continuity.team_a_score,
                players: continuity.team_a.into_iter().collect(),
            },
            crate::TeamSummary {
                name: "Team B".to_owned(),
                side: "B".to_owned(),
                score: continuity.team_b_score,
                players: continuity.team_b.into_iter().collect(),
            },
        ];
        true
    }

    /// Projects the two local five-player lineups proven by every competitive
    /// round roster. The stable identifier is derived only from the five
    /// canonical Steam64 identities; file names and display labels never
    /// participate in identity.
    #[must_use]
    pub fn verified_local_lineups(&self) -> Option<[VerifiedLocalLineup; 2]> {
        let continuity = TeamContinuity::derive(self)?;
        let team_a = lineup_members(&continuity.team_a)?;
        let team_b = lineup_members(&continuity.team_b)?;
        let anchor_lineup_id = local_lineup_id(&team_a);
        let opponent_lineup_id = local_lineup_id(&team_b);
        Some([
            VerifiedLocalLineup {
                lineup_id: anchor_lineup_id.clone(),
                opponent_lineup_id: opponent_lineup_id.clone(),
                team_slot: TeamSlot::A,
                members: team_a,
                rounds_for: continuity.team_a_score,
                rounds_against: continuity.team_b_score,
            },
            VerifiedLocalLineup {
                lineup_id: opponent_lineup_id,
                opponent_lineup_id: anchor_lineup_id,
                team_slot: TeamSlot::B,
                members: team_b,
                rounds_for: continuity.team_b_score,
                rounds_against: continuity.team_a_score,
            },
        ])
    }
}

/// Which side of a map a lineup played.
///
/// Two values, and the database has said so since the schema was written:
/// `CHECK(team_slot IN ('A', 'B'))`. Everything above it carried a `String`
/// anyway, so the generated TypeScript said `string` and the web app kept a
/// runtime guard for the pair — the one check `SQLite` had already made.
///
/// It is a slot, not a side: `A` is whichever lineup the projection anchored
/// on, not the terrorists. Nothing here maps to CT/T.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, TS)]
#[ts(export)]
pub enum TeamSlot {
    A,
    B,
}

impl std::fmt::Display for TeamSlot {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::A => "A",
            Self::B => "B",
        })
    }
}

impl std::str::FromStr for TeamSlot {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "A" => Ok(Self::A),
            "B" => Ok(Self::B),
            other => Err(format!("unknown team slot: {other}")),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct VerifiedLocalLineup {
    pub lineup_id: String,
    pub opponent_lineup_id: String,
    pub team_slot: TeamSlot,
    pub members: [String; 5],
    pub rounds_for: u32,
    pub rounds_against: u32,
}

fn lineup_members(players: &BTreeSet<String>) -> Option<[String; 5]> {
    let members = players
        .iter()
        .filter(|player| is_canonical_steam64(player))
        .cloned()
        .collect::<Vec<_>>();
    members.try_into().ok()
}

fn local_lineup_id(members: &[String; 5]) -> String {
    let mut digest = Sha256::new();
    digest.update(members.join("\n").as_bytes());
    hex::encode(digest.finalize())
}

fn is_canonical_steam64(value: &str) -> bool {
    if value.len() != 17 || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return false;
    }
    let Ok(steam_id) = value.parse::<u64>() else {
        return false;
    };
    let universe = (steam_id >> 56) & 0xff;
    let account_type = (steam_id >> 52) & 0x0f;
    let instance = (steam_id >> 32) & 0x000f_ffff;
    let account_id = steam_id & u64::from(u32::MAX);
    universe == 1 && account_type == 1 && instance == 1 && account_id != 0
}

#[derive(Debug)]
struct TeamContinuity {
    team_a: BTreeSet<String>,
    team_b: BTreeSet<String>,
    team_a_score: u32,
    team_b_score: u32,
    rounds: Vec<StableRoundResult>,
}

#[derive(Debug)]
struct StableRoundResult {
    winner: String,
    team_a_score: u32,
    team_b_score: u32,
}

impl TeamContinuity {
    fn derive(analysis: &MatchAnalysis) -> Option<Self> {
        let first_roster = analysis.rounds.first().and_then(round_roster)?;
        let team_a = roster_side(&first_roster, "T")?;
        let team_b = roster_side(&first_roster, "CT")?;
        if team_a.len() != 5 || team_b.len() != 5 {
            return None;
        }
        let analyzed_players = analysis
            .players
            .iter()
            .map(|player| player.steam_id.clone())
            .collect::<BTreeSet<_>>();
        if analyzed_players.len() != analysis.players.len()
            || analyzed_players != team_a.union(&team_b).cloned().collect()
        {
            return None;
        }

        let expected_players = team_a.union(&team_b).cloned().collect::<BTreeSet<_>>();
        let mut scores = [0_u32; 2];
        let mut rounds = Vec::with_capacity(analysis.rounds.len());
        for round in &analysis.rounds {
            let roster = round_roster(round)?;
            if roster.keys().cloned().collect::<BTreeSet<_>>() != expected_players {
                return None;
            }
            let anchor_side = stable_team_side(&roster, &team_a)?;
            let opponent_side = stable_team_side(&roster, &team_b)?;
            if anchor_side == opponent_side {
                return None;
            }
            let winner = match normalized_team_label(&round.winner) {
                Some("A") => "A",
                Some("B") => "B",
                _ => {
                    let winner_side = normalized_side(&round.winner)?;
                    if winner_side == anchor_side {
                        "A"
                    } else if winner_side == opponent_side {
                        "B"
                    } else {
                        return None;
                    }
                }
            };
            if winner == "A" {
                scores[0] = scores[0].saturating_add(1);
            } else {
                scores[1] = scores[1].saturating_add(1);
            }
            rounds.push(StableRoundResult {
                winner: winner.to_owned(),
                team_a_score: scores[0],
                team_b_score: scores[1],
            });
        }

        Some(Self {
            team_a,
            team_b,
            team_a_score: scores[0],
            team_b_score: scores[1],
            rounds,
        })
    }
}

fn round_roster(round: &RoundSummary) -> Option<BTreeMap<String, String>> {
    let roster = round
        .events
        .iter()
        .find(|event| event.kind == EventKind::RoundStart)?
        .detail
        .get("_round_roster")?
        .as_object()?;
    roster
        .iter()
        .map(|(player, side)| {
            let side = side.as_str().and_then(normalized_side)?;
            Some((player.clone(), side.to_owned()))
        })
        .collect()
}

fn roster_side(roster: &BTreeMap<String, String>, side: &str) -> Option<BTreeSet<String>> {
    let players = roster
        .iter()
        .filter(|(_, player_side)| player_side.as_str() == side)
        .map(|(player, _)| player.clone())
        .collect::<BTreeSet<_>>();
    (!players.is_empty()).then_some(players)
}

fn stable_team_side<'a>(
    roster: &'a BTreeMap<String, String>,
    players: &BTreeSet<String>,
) -> Option<&'a str> {
    let mut sides = players
        .iter()
        .map(|player| roster.get(player).map(String::as_str));
    let side = sides.next()??;
    sides
        .all(|candidate| candidate == Some(side))
        .then_some(side)
}

fn normalized_side(side: &str) -> Option<&'static str> {
    match side.trim().to_ascii_uppercase().as_str() {
        "T" | "TERRORIST" | "TERRORISTS" | "2" => Some("T"),
        "CT" | "COUNTER-TERRORIST" | "COUNTER-TERRORISTS" | "COUNTERTERRORIST" | "3" => Some("CT"),
        _ => None,
    }
}

fn normalized_team_label(team: &str) -> Option<&'static str> {
    match team.trim().to_ascii_uppercase().as_str() {
        "A" => Some("A"),
        "B" => Some("B"),
        _ => None,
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
pub struct ReplayFrame {
    pub tick: u64,
    pub players: Vec<ReplayPlayer>,
    pub projectiles: Vec<ReplayProjectile>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub weapon_fires: Vec<ReplayWeaponFire>,
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub bomb: Option<ReplayBomb>,
}

/// A finite segment recorded by a Demo bullet impact effect and matched to its weapon discharge.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct ReplayBulletTrace {
    pub tick: u64,
    pub start: [f32; 3],
    pub end: [f32; 3],
}

/// Bound the event table independently of the number of spatial samples.
pub const REPLAY_MAX_BULLET_TRACES: usize = 1_000_000;
pub const REPLAY_BULLET_TRACE_LOOKBACK_SECONDS: f64 = 1.0;

#[must_use]
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
pub fn first_bullet_trace_tick(start: u64, tick_rate: f64) -> u64 {
    start.saturating_sub((REPLAY_BULLET_TRACE_LOOKBACK_SECONDS * tick_rate).ceil() as u64)
}

#[must_use]
#[allow(
    clippy::float_cmp,
    reason = "identical endpoints describe a zero-length source segment"
)]
pub fn valid_bullet_traces(
    rows: &[ReplayBulletTrace],
    start: u64,
    end: u64,
    tick_rate: f64,
) -> bool {
    let first = first_bullet_trace_tick(start, tick_rate);
    rows.len() <= REPLAY_MAX_BULLET_TRACES
        && rows.windows(2).all(|pair| pair[0].tick <= pair[1].tick)
        && rows.iter().all(|trace| {
            (first..=end).contains(&trace.tick)
                && trace
                    .start
                    .iter()
                    .chain(&trace.end)
                    .all(|coord| coord.is_finite())
                && trace.start != trace.end
        })
}

/// A positioned HE detonation identified by its original demo tick and entity index.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct ReplayHeDetonation {
    pub tick: u64,
    pub entity_id: u32,
    pub position: [f64; 3],
}

pub const REPLAY_MAX_HE_DETONATIONS: usize = 65_536;
pub const REPLAY_HE_LOOKBACK_SECONDS: f64 = 5.0;

#[must_use]
pub fn valid_he_detonations(
    rows: &[ReplayHeDetonation],
    start: u64,
    end: u64,
    tick_rate: f64,
) -> bool {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let first = start.saturating_sub((REPLAY_HE_LOOKBACK_SECONDS * tick_rate).ceil() as u64);
    rows.len() <= REPLAY_MAX_HE_DETONATIONS
        && rows
            .windows(2)
            .all(|w| (w[0].tick, w[0].entity_id) < (w[1].tick, w[1].entity_id))
        && rows.iter().all(|r| {
            (first..=end).contains(&r.tick)
                && r.position.iter().all(|v| v.abs() <= f64::from(f32::MAX))
        })
}

/// A recorded weapon discharge at the original Demo tick.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct ReplayWeaponFire {
    pub player_id: String,
    pub tick: u64,
    pub weapon_item: u16,
    pub silenced: bool,
    pub weapon_entity: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct ReplayHurtEvent {
    pub tick: u64,
    pub victim_player_id: String,
    pub attacker_player_id: Option<String>,
    pub hitgroup: u8,
    pub damage: u16,
    pub headshot: bool,
    pub armor_damage: u16,
}

/// Pose and impact evidence tied to the packet tick of a death.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct ReplayRagdoll {
    /// World coordinates of the two pawns in the killing packet.
    pub victim_position: [f32; 3],
    pub attacker_position: Option<[f32; 3]>,
    pub ragdoll_origin: Option<[f32; 3]>,
    pub ragdoll_velocity: Option<[f32; 3]>,
    /// Native impulse, or a unit shot direction when `force_is_direction` is set.
    pub ragdoll_force: Option<[f32; 3]>,
    pub force_is_direction: bool,
    pub impact_position: Option<[f32; 3]>,
    pub force_bone: Option<i16>,
    pub death_yaw: Option<f32>,
    pub death_pose: Option<i16>,
    pub death_frame: Option<i16>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct ReplayDeathEvent {
    pub tick: u64,
    pub victim_player_id: String,
    pub attacker_player_id: Option<String>,
    pub weapon_item: Option<u16>,
    pub hitgroup: Option<u8>,
    pub headshot: bool,
    pub penetrated: u8,
    pub noscope: bool,
    pub throughsmoke: bool,
    /// Absent when the recording has no resolvable victim pawn at the event.
    #[ts(optional = nullable)]
    pub ragdoll: Option<ReplayRagdoll>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ReplayGrenadeKind {
    Flash,
    He,
    Smoke,
    Molotov,
    Decoy,
    Incendiary,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct ReplayGrenadeThrowEvent {
    pub tick: u64,
    pub player_id: String,
    pub kind: ReplayGrenadeKind,
    pub strength: Option<f32>,
}

pub const REPLAY_MAX_COMBAT_EVENTS_PER_KIND: usize = 100_000;

fn valid_replay_event_ticks(
    mut ticks: impl ExactSizeIterator<Item = u64>,
    start: u64,
    end: u64,
) -> bool {
    let mut previous = start;
    ticks.len() <= REPLAY_MAX_COMBAT_EVENTS_PER_KIND
        && ticks.all(|tick| {
            let valid = (previous..=end).contains(&tick);
            previous = tick;
            valid
        })
}

fn valid_ragdoll(ragdoll: &ReplayRagdoll, has_attacker: bool) -> bool {
    let coordinate = |point: [f32; 3]| point.into_iter().all(|axis| axis.abs() <= 1_000_000.0);
    let finite = |vector: [f32; 3]| vector.into_iter().all(f32::is_finite);
    coordinate(ragdoll.victim_position)
        && ragdoll
            .attacker_position
            .is_none_or(|point| has_attacker && coordinate(point))
        && ragdoll.ragdoll_origin.is_none_or(coordinate)
        && ragdoll.impact_position.is_none_or(coordinate)
        && ragdoll.ragdoll_velocity.is_none_or(finite)
        && ragdoll.ragdoll_force.is_none_or(finite)
        && (!ragdoll.force_is_direction
            || (ragdoll.attacker_position.is_some()
                && ragdoll.ragdoll_force.is_some_and(|force| {
                    (force.into_iter().map(|axis| axis * axis).sum::<f32>() - 1.0).abs() <= 0.001
                })))
        && ragdoll.death_yaw.is_none_or(|angle| angle.abs() <= 360.0)
}

/// Shared validation for the sparse event tables in replay artifacts and ARPL.
#[must_use]
pub fn valid_replay_combat_events(
    hurt: &[ReplayHurtEvent],
    death: &[ReplayDeathEvent],
    throws: &[ReplayGrenadeThrowEvent],
    [start, end]: [u64; 2],
    has_player: impl Fn(&str) -> bool,
) -> bool {
    valid_replay_event_ticks(hurt.iter().map(|event| event.tick), start, end)
        && valid_replay_event_ticks(death.iter().map(|event| event.tick), start, end)
        && valid_replay_event_ticks(throws.iter().map(|event| event.tick), start, end)
        && hurt.iter().all(|event| {
            has_player(&event.victim_player_id)
                && event.attacker_player_id.as_deref().is_none_or(&has_player)
                && event.headshot == (event.hitgroup == 1)
        })
        && death.iter().all(|event| {
            has_player(&event.victim_player_id)
                && event.attacker_player_id.as_deref().is_none_or(&has_player)
                && event.hitgroup != Some(u8::MAX)
                && event
                    .weapon_item
                    .is_none_or(|item| item != 0 && item != u16::MAX)
                && event.ragdoll.as_ref().is_none_or(|ragdoll| {
                    valid_ragdoll(ragdoll, event.attacker_player_id.is_some())
                })
        })
        && throws.iter().all(|event| {
            has_player(&event.player_id)
                && event
                    .strength
                    .is_none_or(|strength| (0.0..=1.0).contains(&strength))
        })
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ReplayFidelityMode {
    /// Periodic entity snapshots are the spatial source.
    EntitySnapshots,
    /// Entity snapshots are enriched with event-only utility/objective evidence.
    Hybrid,
}

/// Machine-readable replay provenance. Consumers must use `tick_rate` and the
/// source tick distance between frames rather than assuming a fixed frame rate.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct ReplayFidelityMetadata {
    pub mode: ReplayFidelityMode,
    pub tick_rate: f64,
    pub frame_count: u64,
    pub positioned_event_count: u64,
    pub start_tick: u64,
    pub end_tick: u64,
    /// Packet evidence for map placements, transmitted in its own ARPL table.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub dynamic_props: Option<Vec<ReplayDynamicProp>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ReplayDynamicPropKind {
    Breakable,
    RotatingDoor,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct ReplayDynamicPropState {
    pub tick: u32,
    pub intact: bool,
    /// Source pitch, yaw, roll in degrees.
    pub angles: [f32; 3],
    /// The door moved continuously from the previous keyframe to this one.
    pub interpolate: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct ReplayDynamicProp {
    /// Replay-local identity from the first recorded entity handle at this spawn.
    pub id: u32,
    pub kind: ReplayDynamicPropKind,
    pub spawn_origin: [f32; 3],
    pub spawn_angles: [f32; 3],
    pub name: Option<String>,
    pub states: Vec<ReplayDynamicPropState>,
}

pub const REPLAY_MAX_DYNAMIC_PROPS: usize = 4_096;
pub const REPLAY_MAX_DYNAMIC_PROP_STATES: usize = 1_000_000;

#[must_use]
#[expect(
    clippy::float_cmp,
    reason = "replay flags and spawn poses require exact decoded values"
)]
pub fn valid_replay_dynamic_props(props: &[ReplayDynamicProp], start: u64, end: u64) -> bool {
    let valid_angles = |angles: [f32; 3]| angles.iter().all(|angle| angle.abs() <= 360.0);
    let mut state_count = 0;
    let mut ids = std::collections::HashSet::new();
    props.len() <= REPLAY_MAX_DYNAMIC_PROPS
        && props.iter().all(|prop| {
            state_count += prop.states.len();
            let mut previous = None::<ReplayDynamicPropState>;
            state_count <= REPLAY_MAX_DYNAMIC_PROP_STATES
                && ids.insert(prop.id)
                && prop
                    .name
                    .as_ref()
                    .is_none_or(|name| !name.is_empty() && name.len() <= 512)
                && prop
                    .spawn_origin
                    .iter()
                    .all(|value| value.abs() <= 1_000_000.0)
                && valid_angles(prop.spawn_angles)
                && !prop.states.is_empty()
                && prop.states.iter().all(|state| {
                    let ordered = previous.is_none_or(|prev| prev.tick < state.tick);
                    let continuous = previous.is_some_and(|prev| prev.angles != state.angles);
                    previous = Some(*state);
                    (start..=end).contains(&u64::from(state.tick))
                        && ordered
                        && match prop.kind {
                            ReplayDynamicPropKind::Breakable => {
                                state.angles == prop.spawn_angles && !state.interpolate
                            }
                            ReplayDynamicPropKind::RotatingDoor => {
                                valid_angles(state.angles)
                                    && state.intact
                                    && (!state.interpolate || continuous)
                            }
                        }
                })
        })
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ReplayArtifact {
    pub he_detonations: Vec<ReplayHeDetonation>,
    pub bullet_traces: Vec<ReplayBulletTrace>,
    pub hurt_events: Vec<ReplayHurtEvent>,
    pub death_events: Vec<ReplayDeathEvent>,
    pub grenade_throw_events: Vec<ReplayGrenadeThrowEvent>,
    #[serde(with = "crate::compact_replay_frames")]
    pub frames: Vec<ReplayFrame>,
    pub fidelity: ReplayFidelityMetadata,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct ReplayPlayer {
    pub id: String,
    pub name: String,
    pub team: String,
    pub position: [f64; 3],
    pub yaw: f64,
    pub pitch: f64,
    pub health: u32,
    pub armor: u32,
    pub alive: bool,
    pub weapon: String,
    /// Evidence-backed player input sampled from the pawn button mask.
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub input: Option<ReplayInputState>,
    /// Game side at this sample (`team_num` 2/3); `team` stays the stable A/B identity.
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub side: Option<ReplaySide>,
    /// Agent item definition index (`m_nPawnCharacterDefIndex`); null when the
    /// controller reports none (0 or 65535).
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub character: Option<u16>,
    /// Crouch amount `0..=1` (`m_flDuckAmount`).
    pub duck: f32,
    /// Item definition index of the active weapon.
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub weapon_item: Option<u16>,
    /// Paint of the active weapon; null when it carries no paint kit.
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub weapon_paint: Option<ReplayPaint>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub motion: Option<ReplayMotion>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub inventory: Option<Arc<ReplayInventory>>,
}

#[derive(Debug, Default, Clone, Copy, Serialize, Deserialize, PartialEq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "independent recorded flags can coexist in the same sample"
)]
pub struct ReplayMotion {
    pub airborne: Option<bool>,
    pub planting: bool,
    pub defusing: bool,
    pub flash_remaining: f32,
    /// The active weapon's observed reload state, when available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reloading: Option<bool>,
    pub scoped: bool,
    pub zoom_level: u8,
    pub fov_override: Option<u8>,
    pub on_ladder: bool,
    pub silencer_on: Option<bool>,
    pub needs_bolt_action: bool,
    pub pin_pulled: bool,
    pub throw_strength: Option<f32>,
    pub active_weapon_ammo: Option<u16>,
    /// Full Source 2 network handle, including the entity slot's serial.
    pub active_weapon_entity: Option<u32>,
    /// The controller's current pawn handle, including its incarnation serial.
    pub pawn_entity: Option<u32>,
    pub aim_punch_pitch: f32,
    pub aim_punch_yaw: f32,
    pub view_punch: Option<[f32; 3]>,
    pub flash_max_alpha: f32,
    pub flash_onset_tick: Option<u64>,
    pub eye_offset_z: Option<f32>,
    pub left_handed: Option<bool>,
    pub viewmodel_fov: Option<f32>,
}

impl ReplayMotion {
    #[must_use]
    pub fn valid_at_tick(&self, tick: u64) -> bool {
        self.zoom_level <= 2
            && self.fov_override.is_none_or(|fov| (1..=180).contains(&fov))
            && self.throw_strength.is_none_or(|v| (0.0..=1.0).contains(&v))
            && self
                .active_weapon_entity
                .is_none_or(valid_replay_weapon_entity)
            && self.pawn_entity.is_none_or(valid_replay_weapon_entity)
            && [self.aim_punch_pitch, self.aim_punch_yaw]
                .into_iter()
                .chain(self.view_punch.into_iter().flatten())
                .all(|angle| (-256.0..=255.992_19).contains(&angle))
            && (0.0..=60.0).contains(&self.flash_remaining)
            && (0.0..=255.0).contains(&self.flash_max_alpha)
            && self.flash_onset_tick.is_none_or(|onset| {
                onset <= tick && onset < u64::from(u32::MAX) && self.flash_remaining > 0.0
            })
            && self.eye_offset_z.is_none_or(|z| (0.0..=128.0).contains(&z))
            && self
                .viewmodel_fov
                .is_none_or(|fov| (1.0..=180.0).contains(&fov))
    }
}

#[must_use]
pub fn valid_replay_weapon_entity(handle: u32) -> bool {
    (1..0x00ff_ffff).contains(&handle) && (handle & 0x3fff) != 0
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct ReplayInventory {
    pub weapons: Vec<ReplayInventoryItem>,
    pub glove: Option<ReplayInventoryItem>,
    /// A Source 2 mask has 64 bits and is sent to JavaScript as hexadecimal.
    pub mesh_group_mask: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct ReplayInventoryItem {
    pub item: u16,
    pub active: bool,
    /// Definition index paired with its original 32-bit attribute payload.
    pub attributes: Vec<[u32; 2]>,
    pub name: Option<String>,
}

impl ReplayInventoryItem {
    /// The three econ paint attributes use numeric floats inside their raw payload.
    #[must_use]
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    pub fn paint(&self) -> Option<ReplayPaint> {
        let read = |id| {
            self.attributes
                .iter()
                .find(|pair| pair[0] == id)
                .map(|pair| f32::from_bits(pair[1]))
        };
        let kit = read(6)?;
        let seed = read(7).unwrap_or_default();
        let wear = read(8)?;
        if !(1.0..=65_535.0).contains(&kit)
            || kit.fract() != 0.0
            || !(0.0..=u16::MAX.into()).contains(&seed)
            || !(0.0..=1.0).contains(&wear)
        {
            return None;
        }
        Some(ReplayPaint {
            kit: kit as u32,
            seed: seed as u32,
            wear,
        })
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash, TS)]
#[ts(export)]
pub enum ReplaySide {
    #[serde(rename = "CT")]
    Ct,
    #[serde(rename = "T")]
    T,
}

impl ReplaySide {
    /// Source `team_num`: 2 is T, 3 is CT, anything else has no side.
    #[must_use]
    pub const fn from_team_num(team_num: i64) -> Option<Self> {
        match team_num {
            2 => Some(Self::T),
            3 => Some(Self::Ct),
            _ => None,
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ct => "CT",
            Self::T => "T",
        }
    }
}

/// Econ paint of a weapon: kit id, integer pattern seed (floor of the float
/// attribute) and wear `0..=1`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct ReplayPaint {
    pub kit: u32,
    pub seed: u32,
    pub wear: f32,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq, TS)]
#[serde(deny_unknown_fields)]
#[allow(clippy::struct_excessive_bools)] // Each bit is an independent player input.
#[ts(export)]
pub struct ReplayInputState {
    pub forward: bool,
    pub left: bool,
    pub backward: bool,
    pub right: bool,
    pub jump: bool,
    pub crouch: bool,
    pub walk: bool,
    pub reload: bool,
    pub fire: bool,
    pub secondary_fire: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct ReplayProjectile {
    /// Stable identity within this replay, including the entity incarnation.
    pub id: String,
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub owner_id: Option<String>,
    pub kind: String,
    pub phase: ReplayProjectilePhase,
    pub start_tick: u64,
    pub end_tick: u64,
    pub position: [f64; 3],
    pub active: bool,
    /// Evidence-backed effect radius when the event supplies one, otherwise a
    /// conservative game-semantic fallback for persistent utility.
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub radius: Option<f64>,
    /// Whether this effect participates in the tactical utility visibility
    /// mask. This never implies reconstructed volumetric geometry.
    pub masks_vision: bool,
    /// World positions of the burning flames of an `inferno` effect at this
    /// frame's tick; empty for every other projectile.
    pub flames: Vec<[f64; 3]>,
    /// Shared native simulation keyframes for this smoke lifetime.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub smoke_field: Option<Arc<[crate::ReplaySmokeKeyframe]>>,
    /// Native RGB from the active smoke entity's `m_vSmokeColor`, in byte space.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub smoke_color: Option<[u8; 3]>,
}

/// `CInferno` networks at most 64 flames.
pub const REPLAY_MAX_FLAMES: usize = 64;
pub const REPLAY_MAX_WEAPON_FIRES_PER_FRAME: usize = 512;
pub const REPLAY_MAX_WEAPON_FIRES: usize = 100_000;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ReplayProjectilePhase {
    Flying,
    Effect,
}

pub const REPLAY_MAX_FRAMES: usize = 100_000;
pub const REPLAY_MAX_PLAYER_RECORDS: usize = 1_000_000;
pub const REPLAY_MAX_EFFECT_RECORDS: usize = 1_000_000;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct ReplayBomb {
    pub position: [f64; 3],
    pub state: String,
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub carrier_id: Option<String>,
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

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use serde_json::json;

    use super::*;
    use crate::{PlayerStats, TeamSummary};

    fn minimal_analysis(players: Vec<PlayerStats>) -> MatchAnalysis {
        MatchAnalysis {
            demo_id: Uuid::nil(),
            map_name: "de_mirage".to_owned(),
            tick_rate: 64.0,
            duration_seconds: 120.0,
            verified_total_ticks: None,
            teams: Vec::new(),
            players,
            rounds: Vec::new(),
            highlights: Vec::new(),
        }
    }

    fn player_with_spectator_slot(spectator_slot: Option<u8>) -> PlayerStats {
        PlayerStats {
            steam_id: "76561198000000001".to_owned(),
            spectator_slot,
            name: "Player One".to_owned(),
            team: "T".to_owned(),
            kills: 1,
            deaths: 0,
            assists: 0,
            headshots: 1,
            damage: 100,
            adr: 100.0,
            kill_death_ratio: 1.0,
            score: 2,
        }
    }

    #[test]
    fn analysis_without_current_total_ticks_contract_is_rejected() {
        let mut incomplete =
            serde_json::to_value(minimal_analysis(Vec::new())).expect("current analysis JSON");
        incomplete
            .as_object_mut()
            .expect("analysis is an object")
            .remove("verified_total_ticks");

        assert!(serde_json::from_value::<MatchAnalysis>(incomplete).is_err());
    }

    #[test]
    fn analysis_without_current_spectator_slot_contract_is_rejected() {
        let mut incomplete =
            serde_json::to_value(minimal_analysis(vec![player_with_spectator_slot(Some(8))]))
                .expect("current analysis JSON");
        incomplete["players"][0]
            .as_object_mut()
            .expect("player is an object")
            .remove("spectator_slot");

        assert!(serde_json::from_value::<MatchAnalysis>(incomplete).is_err());
    }

    #[test]
    fn analysis_rejects_retired_fields_inside_typed_round_evidence() {
        let mut analysis = minimal_analysis(Vec::new());
        analysis.rounds = vec![RoundSummary {
            number: 1,
            start_tick: 100,
            end_tick: 200,
            winner: "T".to_owned(),
            reason: "target_bombed".to_owned(),
            team_a_score: 1,
            team_b_score: 0,
            events: vec![TimelineEvent {
                id: "round_start-1".to_owned(),
                tick: 100,
                seconds: 1.562_5,
                kind: EventKind::RoundStart,
                actor: None,
                target: None,
                weapon: None,
                headshot: false,
                penetrated: false,
                position: None,
                detail: json!({"retired_field": "allowed inside open event detail"}),
            }],
        }];
        let current = serde_json::to_value(&analysis).expect("current analysis JSON");
        serde_json::from_value::<MatchAnalysis>(current.clone())
            .expect("open detail remains part of the current wire");

        let mut retired_round = current.clone();
        retired_round["rounds"][0]["retired_field"] = json!(true);
        assert!(serde_json::from_value::<MatchAnalysis>(retired_round).is_err());

        let mut retired_event = current;
        retired_event["rounds"][0]["events"][0]["retired_field"] = json!(true);
        assert!(serde_json::from_value::<MatchAnalysis>(retired_event).is_err());

        for field in ["actor", "target", "weapon", "position"] {
            let mut missing = serde_json::to_value(&analysis).expect("current analysis JSON");
            missing["rounds"][0]["events"][0]
                .as_object_mut()
                .expect("timeline event")
                .remove(field);
            assert!(
                serde_json::from_value::<MatchAnalysis>(missing).is_err(),
                "missing nullable timeline field {field} must be rejected"
            );
        }
    }

    #[test]
    fn analysis_rejects_retired_fields_inside_typed_team_and_highlight_records() {
        let mut analysis = minimal_analysis(Vec::new());
        analysis.teams = vec![TeamSummary {
            name: "Team A".to_owned(),
            side: "A".to_owned(),
            score: 1,
            players: Vec::new(),
        }];
        analysis.highlights = vec![Highlight {
            id: "highlight-1".to_owned(),
            player_id: "76561198000000000".to_owned(),
            round: 1,
            start_tick: 100,
            end_tick: 200,
            kind: HighlightKind::OneTap,
            title: "One tap".to_owned(),
            description: "Evidence-backed kill".to_owned(),
            score: 0.9,
            tags: vec!["one_tap".to_owned()],
            victims: vec!["76561198000000001".to_owned()],
        }];
        let current = serde_json::to_value(&analysis).expect("current analysis JSON");

        let mut retired_team = current.clone();
        retired_team["teams"][0]["retired_field"] = json!(true);
        assert!(serde_json::from_value::<MatchAnalysis>(retired_team).is_err());

        let mut retired_highlight = current;
        retired_highlight["highlights"][0]["retired_field"] = json!(true);
        assert!(serde_json::from_value::<MatchAnalysis>(retired_highlight).is_err());
    }

    #[test]
    fn analysis_rejects_retired_fields_inside_derived_insights() {
        let mut analysis = minimal_analysis(Vec::new());
        analysis.rounds = vec![RoundSummary {
            number: 1,
            start_tick: 100,
            end_tick: 200,
            winner: "T".to_owned(),
            reason: "target_bombed".to_owned(),
            team_a_score: 1,
            team_b_score: 0,
            events: vec![
                TimelineEvent {
                    id: "item_purchase-1".to_owned(),
                    tick: 120,
                    seconds: 1.875,
                    kind: EventKind::Purchase,
                    actor: Some("76561198000000000".to_owned()),
                    target: None,
                    weapon: Some("ak47".to_owned()),
                    headshot: false,
                    penetrated: false,
                    position: None,
                    detail: json!({"price": 2700, "team": "T"}),
                },
                TimelineEvent {
                    id: "grenade_thrown-2".to_owned(),
                    tick: 130,
                    seconds: 2.031_25,
                    kind: EventKind::Grenade,
                    actor: Some("76561198000000000".to_owned()),
                    target: None,
                    weapon: Some("smokegrenade".to_owned()),
                    headshot: false,
                    penetrated: false,
                    position: None,
                    detail: json!({}),
                },
            ],
        }];
        let current = serde_json::to_value(&analysis).expect("current analysis JSON");

        let mut retired_insights = current.clone();
        retired_insights["insights"]["retired_field"] = json!(true);
        assert!(serde_json::from_value::<MatchAnalysis>(retired_insights).is_err());

        let mut retired_availability = current.clone();
        retired_availability["insights"]["availability"]["matchups"]["retired_field"] = json!(true);
        assert!(serde_json::from_value::<MatchAnalysis>(retired_availability).is_err());

        let mut retired_economy = current;
        retired_economy["insights"]["round_economy"][0]["teams"][1]["items"][0]["retired_field"] =
            json!(true);
        assert!(serde_json::from_value::<MatchAnalysis>(retired_economy).is_err());

        for path in [
            &["insights", "round_economy", "0", "teams", "1", "spend"][..],
            &["insights", "player_utility", "0", "flash_duration_seconds"][..],
            &["insights", "availability", "matchups", "reason"][..],
        ] {
            let mut missing = serde_json::to_value(&analysis).expect("current analysis JSON");
            let (parent, field) = path.split_at(path.len() - 1);
            let mut node = &mut missing;
            for segment in parent {
                node = if let Ok(index) = segment.parse::<usize>() {
                    &mut node[index]
                } else {
                    &mut node[*segment]
                };
            }
            node.as_object_mut()
                .expect("typed insight object")
                .remove(field[0]);
            assert!(
                serde_json::from_value::<MatchAnalysis>(missing).is_err(),
                "missing nullable insight field at {path:?} must be rejected"
            );
        }
    }

    fn current_replay_artifact() -> ReplayArtifact {
        ReplayArtifact {
            he_detonations: Vec::new(),
            bullet_traces: Vec::new(),
            hurt_events: Vec::new(),
            death_events: Vec::new(),
            grenade_throw_events: Vec::new(),
            frames: vec![ReplayFrame {
                tick: 100,
                players: vec![ReplayPlayer {
                    pitch: 0.0,
                    id: "76561198000000000".to_owned(),
                    name: "Player".to_owned(),
                    team: "T".to_owned(),
                    position: [1.0, 2.0, 3.0],
                    yaw: 90.0,
                    health: 100,
                    armor: 100,
                    alive: true,
                    weapon: "ak47".to_owned(),
                    input: None,
                    side: Some(ReplaySide::Ct),
                    character: Some(5037),
                    duck: 0.5,
                    weapon_item: Some(7),
                    weapon_paint: Some(ReplayPaint {
                        kit: 724,
                        seed: 512,
                        wear: 0.25,
                    }),
                    motion: None,
                    inventory: None,
                }],
                projectiles: vec![ReplayProjectile {
                    id: "fixture-projectile".to_owned(),
                    owner_id: None,
                    phase: crate::ReplayProjectilePhase::Effect,
                    start_tick: 0,
                    end_tick: 1_000_000,
                    kind: "smoke".to_owned(),
                    position: [4.0, 5.0, 6.0],
                    active: true,
                    radius: None,
                    masks_vision: true,
                    flames: vec![[1.0, 2.0, 3.0]],
                    smoke_field: None,
                    smoke_color: None,
                }],
                weapon_fires: Vec::new(),
                bomb: Some(ReplayBomb {
                    position: [7.0, 8.0, 9.0],
                    state: "carried".to_owned(),
                    carrier_id: None,
                }),
            }],
            fidelity: ReplayFidelityMetadata {
                dynamic_props: None,
                mode: ReplayFidelityMode::EntitySnapshots,
                tick_rate: 64.0,
                frame_count: 1,
                positioned_event_count: 0,
                start_tick: 100,
                end_tick: 100,
            },
        }
    }

    #[test]
    fn replay_player_looks_use_game_side_labels_and_require_every_nullable_field() {
        let current =
            serde_json::to_value(current_replay_artifact()).expect("current replay artifact");
        let player = &current["frames"]["samples"][0]["players"][0];
        assert_eq!(player["side"], json!("CT"));
        assert_eq!(
            player["weapon_paint"],
            json!({"kit": 724, "seed": 512, "wear": 0.25})
        );
        assert_eq!(
            current["frames"]["samples"][0]["projectiles"][0]["flames"],
            json!([[1.0, 2.0, 3.0]])
        );
        for field in ["side", "character", "duck", "weapon_item", "weapon_paint"] {
            let mut missing = current.clone();
            missing["frames"]["samples"][0]["players"][0]
                .as_object_mut()
                .expect("player object")
                .remove(field);
            assert!(
                serde_json::from_value::<ReplayArtifact>(missing).is_err(),
                "{field} must be present"
            );
        }
        assert_eq!(ReplaySide::from_team_num(2), Some(ReplaySide::T));
        assert_eq!(ReplaySide::from_team_num(1), None);
    }

    #[test]
    fn replay_artifact_rejects_retired_fields_inside_typed_frames() {
        let current =
            serde_json::to_value(current_replay_artifact()).expect("current replay artifact");

        for path in [
            &["frames", "samples", "0"][..],
            &["frames", "samples", "0", "players", "0"][..],
            &["frames", "samples", "0", "projectiles", "0"][..],
            &["frames", "samples", "0", "bomb"][..],
        ] {
            let mut retired = current.clone();
            let mut node = &mut retired;
            for segment in path {
                node = if let Ok(index) = segment.parse::<usize>() {
                    &mut node[index]
                } else {
                    &mut node[*segment]
                };
            }
            node["retired_field"] = json!(true);
            assert!(
                serde_json::from_value::<ReplayArtifact>(retired).is_err(),
                "retired field at {path:?} must be rejected"
            );
        }
    }

    #[test]
    fn replay_artifact_requires_current_nullable_fields_to_be_explicit() {
        let current =
            serde_json::to_value(current_replay_artifact()).expect("current replay artifact");

        for path in [
            &["frames", "samples", "0", "bomb"][..],
            &["frames", "samples", "0", "players", "0", "input"][..],
            &["frames", "samples", "0", "projectiles", "0", "radius"][..],
            &["frames", "samples", "0", "bomb", "carrier_id"][..],
        ] {
            let mut missing = current.clone();
            let (parent, field) = path.split_at(path.len() - 1);
            let mut node = &mut missing;
            for segment in parent {
                node = if let Ok(index) = segment.parse::<usize>() {
                    &mut node[index]
                } else {
                    &mut node[*segment]
                };
            }
            node.as_object_mut()
                .expect("typed replay object")
                .remove(field[0]);
            assert!(
                serde_json::from_value::<ReplayArtifact>(missing).is_err(),
                "missing nullable field at {path:?} must be rejected"
            );
        }
    }

    #[test]
    fn whole_replay_interns_equal_shapes_without_losing_empty_and_missing_smoke() {
        let mut replay = current_replay_artifact();
        let field = |density: u8| {
            vec![crate::ReplaySmokeKeyframe {
                tick: 2,
                server_tick: 13,
                cells: vec![7, 0, 1, 0, density],
            }]
        };
        for (offset, shape) in [
            (1, Some(vec![])),
            (2, Some(field(255))),
            (3, Some(field(255))),
            (4, Some(field(32))),
        ] {
            let mut frame = replay.frames[0].clone();
            frame.tick += offset;
            frame.projectiles[0].smoke_field = shape.map(Arc::from);
            frame.projectiles[0].smoke_color = Some([180, 129, 50]);
            replay.frames.push(frame);
        }
        let artifact = serde_json::to_value(&replay).unwrap();
        assert_eq!(
            artifact["frames"]["smoke_fields"],
            json!([[], field(255), field(32)])
        );
        let samples = artifact["frames"]["samples"].as_array().unwrap();
        assert!(samples[0]["projectiles"][0].get("smoke_field").is_none());
        assert!(samples[0]["projectiles"][0].get("smoke_color").is_none());
        for (sample, expected) in samples[1..].iter().zip([0, 1, 1, 2]) {
            assert_eq!(sample["projectiles"][0]["smoke_field"], json!(expected));
            assert_eq!(
                sample["projectiles"][0]["smoke_color"],
                json!([180, 129, 50])
            );
        }
        let decoded: ReplayArtifact = serde_json::from_value(artifact).unwrap();
        assert_eq!(decoded, replay);
        assert!(!Arc::ptr_eq(
            replay.frames[2].projectiles[0]
                .smoke_field
                .as_ref()
                .unwrap(),
            replay.frames[3].projectiles[0]
                .smoke_field
                .as_ref()
                .unwrap(),
        ));
        assert!(Arc::ptr_eq(
            decoded.frames[2].projectiles[0]
                .smoke_field
                .as_ref()
                .unwrap(),
            decoded.frames[3].projectiles[0]
                .smoke_field
                .as_ref()
                .unwrap(),
        ));
        assert_eq!(
            serde_json::to_vec(&decoded).unwrap(),
            serde_json::to_vec(&replay).unwrap()
        );
        let individual_frame = serde_json::to_value(&replay.frames[2]).unwrap();
        assert_eq!(
            individual_frame["projectiles"][0]["smoke_field"],
            json!(field(255))
        );
    }

    #[test]
    fn whole_replay_rejects_invalid_smoke_references_and_runs() {
        let mut replay = current_replay_artifact();
        replay.frames[0].projectiles[0].smoke_field =
            Some(Arc::from([crate::ReplaySmokeKeyframe {
                tick: 2,
                server_tick: 13,
                cells: vec![7, 0, 1, 0, 255],
            }]));
        let good = serde_json::to_value(&replay).unwrap();
        for invalid in [json!(1), json!(null), json!([[7, 9, 255]])] {
            let mut broken = good.clone();
            broken["frames"]["samples"][0]["projectiles"][0]["smoke_field"] = invalid;
            assert!(serde_json::from_value::<ReplayArtifact>(broken).is_err());
        }
        for invalid in [
            json!([{ "tick": 2, "server_tick": 13, "cells": [7, 0] }]),
            json!([{ "tick": 2, "server_tick": 13, "cells": [7, 0, 1, 0, 0] }]),
            json!([{ "tick": 2, "server_tick": 13, "cells": [7, 0, 0, 0] }]),
            json!([{ "tick": 2, "server_tick": 13, "cells": [255, 127, 2, 0, 32, 32] }]),
            json!([{ "tick": 2, "server_tick": 13, "cells": [7, 0, 1, 0, 32, 7, 0, 1, 0, 255] }]),
            json!([{ "tick": 2, "server_tick": 13, "cells": [] }, { "tick": 2, "server_tick": 13, "cells": [] }]),
        ] {
            let mut broken = good.clone();
            broken["frames"]["smoke_fields"][0] = invalid;
            assert!(serde_json::from_value::<ReplayArtifact>(broken).is_err());
        }
        let mut wrong_effect = good;
        wrong_effect["frames"]["samples"][0]["projectiles"][0]["kind"] = json!("flash");
        assert!(serde_json::from_value::<ReplayArtifact>(wrong_effect).is_err());
    }

    #[test]
    fn whole_replay_caps_nested_lists_during_decode() {
        let good = serde_json::to_value(current_replay_artifact()).unwrap();
        for (list, limit) in [
            ("players", 64),
            ("projectiles", 512),
            ("flames", REPLAY_MAX_FLAMES),
        ] {
            let mut payload = good.clone();
            let sample = &mut payload["frames"]["samples"][0];
            let entries = if list == "flames" {
                &mut sample["projectiles"][0][list]
            } else {
                &mut sample[list]
            };
            *entries = json!(vec![entries[0].clone(); limit + 1]);
            let error = serde_json::from_value::<ReplayArtifact>(payload).unwrap_err();
            assert!(error.to_string().contains(&format!("at most {limit}")));
        }
    }

    #[test]
    fn whole_replay_interns_inventory_and_keeps_unobserved_equipment_distinct() {
        let mut replay = current_replay_artifact();
        let empty = ReplayInventory {
            weapons: vec![],
            glove: None,
            mesh_group_mask: None,
        };
        let equipped = ReplayInventory {
            weapons: vec![ReplayInventoryItem {
                item: 7,
                active: true,
                attributes: vec![[113, 500]],
                name: Some("名前".into()),
            }],
            glove: None,
            mesh_group_mask: Some("2".into()),
        };
        for (offset, inventory) in [(1, &empty), (2, &equipped), (3, &equipped)] {
            let mut frame = replay.frames[0].clone();
            frame.tick += offset;
            frame.players[0].inventory = Some(Arc::new(inventory.clone()));
            replay.frames.push(frame);
        }
        let encoded = serde_json::to_value(&replay).unwrap();
        assert_eq!(encoded["frames"]["inventories"], json!([empty, equipped]));
        let samples = encoded["frames"]["samples"].as_array().unwrap();
        assert!(samples[0]["players"][0].get("inventory").is_none());
        for (sample, index) in samples[1..].iter().zip([0, 1, 1, 2]) {
            assert_eq!(sample["players"][0]["inventory"], json!(index));
        }
        let decoded: ReplayArtifact = serde_json::from_value(encoded.clone()).unwrap();
        assert_eq!(decoded, replay);
        assert!(!Arc::ptr_eq(
            replay.frames[2].players[0].inventory.as_ref().unwrap(),
            replay.frames[3].players[0].inventory.as_ref().unwrap(),
        ));
        assert!(Arc::ptr_eq(
            decoded.frames[2].players[0].inventory.as_ref().unwrap(),
            decoded.frames[3].players[0].inventory.as_ref().unwrap(),
        ));
        assert_eq!(
            serde_json::to_vec(&decoded).unwrap(),
            serde_json::to_vec(&replay).unwrap()
        );
        assert_eq!(
            serde_json::to_value(&replay.frames[2]).unwrap()["players"][0]["inventory"],
            json!(equipped)
        );
        for reference in [json!(2), json!(null), json!(empty)] {
            let mut broken = encoded.clone();
            broken["frames"]["samples"][0]["players"][0]["inventory"] = reference;
            assert!(serde_json::from_value::<ReplayArtifact>(broken).is_err());
        }
        let mut invalid = encoded;
        invalid["frames"]["inventories"][1]["weapons"][0]["item"] = json!(0);
        assert!(serde_json::from_value::<ReplayArtifact>(invalid).is_err());
    }

    #[test]
    fn heat_point_accepts_only_the_complete_current_typed_shape() {
        let current = serde_json::to_value(HeatPoint {
            id: "kill-1".to_owned(),
            round: None,
            tick: 100,
            x: 1.0,
            y: 2.0,
            weight: 1.0,
            floor: 0,
            kind: "kill".to_owned(),
            player_id: None,
            side: None,
            event_kind: None,
        })
        .expect("current heat point");

        for field in ["round", "player_id", "side", "event_kind"] {
            let mut missing = current.clone();
            missing
                .as_object_mut()
                .expect("heat point object")
                .remove(field);
            assert!(
                serde_json::from_value::<HeatPoint>(missing).is_err(),
                "missing nullable field {field} must be rejected"
            );
        }

        let mut retired = current;
        retired["retired_field"] = json!(true);
        assert!(serde_json::from_value::<HeatPoint>(retired).is_err());
    }

    #[test]
    fn parser_observed_spectator_slot_round_trips_through_analysis_json() {
        let wire =
            serde_json::to_value(minimal_analysis(vec![player_with_spectator_slot(Some(8))]))
                .expect("current analysis JSON");
        let analysis: MatchAnalysis = serde_json::from_value(wire).expect("analysis with slot");

        assert_eq!(analysis.players[0].spectator_slot, Some(8));
        assert_eq!(
            serde_json::to_value(&analysis).expect("analysis wire json")["players"][0]["spectator_slot"],
            json!(8)
        );
    }

    #[test]
    fn verified_total_ticks_round_trips_in_the_current_wire_shape() {
        let mut analysis = minimal_analysis(Vec::new());
        assert!(
            serde_json::to_value(&analysis).expect("current JSON")["verified_total_ticks"]
                .is_null()
        );

        analysis.verified_total_ticks = Some(7_680);
        let json = serde_json::to_value(&analysis).expect("analysis JSON");
        assert_eq!(json["verified_total_ticks"], 7_680);
        assert_eq!(
            serde_json::from_value::<MatchAnalysis>(json)
                .expect("round-tripped analysis")
                .verified_total_ticks,
            Some(7_680)
        );
    }

    #[test]
    fn stable_team_continuity_follows_rosters_across_the_side_swap() {
        let team_a = ["a1", "a2", "a3", "a4", "a5"];
        let team_b = ["b1", "b2", "b3", "b4", "b5"];
        let mut analysis = MatchAnalysis {
            demo_id: Uuid::new_v4(),
            map_name: "de_mirage".to_owned(),
            tick_rate: 64.0,
            duration_seconds: 2_958.062_5,
            verified_total_ticks: None,
            teams: vec![
                team_summary("T", 3, &team_b),
                team_summary("CT", 1, &team_a),
            ],
            players: team_a
                .iter()
                .map(|id| player(id, "CT"))
                .chain(team_b.iter().map(|id| player(id, "T")))
                .collect(),
            rounds: vec![
                round(1, "CT", roster(&team_a, "T", &team_b, "CT")),
                round(2, "T", roster(&team_a, "T", &team_b, "CT")),
                round(3, "T", roster(&team_a, "CT", &team_b, "T")),
                round(4, "T", roster(&team_a, "CT", &team_b, "T")),
            ],
            highlights: vec![],
        };

        assert!(analysis.normalize_team_continuity());

        assert_eq!(analysis.teams[0], team_summary("A", 1, &team_a));
        assert_eq!(analysis.teams[1], team_summary("B", 3, &team_b));
        assert!(
            analysis.players[..5]
                .iter()
                .all(|player| player.team == "A")
        );
        assert!(
            analysis.players[5..]
                .iter()
                .all(|player| player.team == "B")
        );
        assert_eq!(
            analysis
                .rounds
                .iter()
                .map(|round| (
                    round.winner.as_str(),
                    round.team_a_score,
                    round.team_b_score
                ))
                .collect::<Vec<_>>(),
            vec![("B", 0, 1), ("A", 1, 1), ("B", 1, 2), ("B", 1, 3)]
        );
    }

    #[test]
    fn incomplete_round_rosters_never_create_claimed_team_scores() {
        let team_a = ["a1", "a2", "a3", "a4", "a5"];
        let team_b = ["b1", "b2", "b3", "b4", "b5"];
        let mut incomplete_roster = roster(&team_a, "T", &team_b, "CT");
        incomplete_roster.remove("b5");
        let mut analysis = MatchAnalysis {
            demo_id: Uuid::new_v4(),
            map_name: "de_mirage".to_owned(),
            tick_rate: 64.0,
            duration_seconds: 120.0,
            verified_total_ticks: None,
            teams: vec![
                team_summary("T", 1, &team_a),
                team_summary("CT", 0, &team_b),
            ],
            players: team_a
                .iter()
                .map(|id| player(id, "T"))
                .chain(team_b.iter().map(|id| player(id, "CT")))
                .collect(),
            rounds: vec![round(1, "T", incomplete_roster)],
            highlights: vec![],
        };
        let original = analysis.clone();

        assert!(!analysis.normalize_team_continuity());
        assert_eq!(analysis, original);
    }

    #[test]
    fn normalized_team_continuity_is_idempotent() {
        let team_a = ["a1", "a2", "a3", "a4", "a5"];
        let team_b = ["b1", "b2", "b3", "b4", "b5"];
        let mut analysis = MatchAnalysis {
            demo_id: Uuid::new_v4(),
            map_name: "de_mirage".to_owned(),
            tick_rate: 64.0,
            duration_seconds: 120.0,
            verified_total_ticks: None,
            teams: vec![
                team_summary("T", 1, &team_a),
                team_summary("CT", 1, &team_b),
            ],
            players: team_a
                .iter()
                .map(|id| player(id, "T"))
                .chain(team_b.iter().map(|id| player(id, "CT")))
                .collect(),
            rounds: vec![
                round(1, "T", roster(&team_a, "T", &team_b, "CT")),
                round(2, "T", roster(&team_a, "CT", &team_b, "T")),
            ],
            highlights: vec![],
        };
        assert!(analysis.normalize_team_continuity());
        let normalized = analysis.clone();

        assert!(analysis.normalize_team_continuity());
        assert_eq!(analysis, normalized);
    }

    #[test]
    fn major_final_mirage_round_evidence_reconstructs_eight_to_thirteen() {
        let furia = ["FalleN", "molodoy", "KSCERATO", "yuurih", "YEKINDAR"];
        let falcons = ["karrigan", "TeSeS", "NiKo", "m0NESY", "kyousuke"];
        let winners = [
            "CT", "CT", "CT", "CT", "CT", "CT", "CT", "CT", "T", "T", "T", "T", "T", "CT", "T",
            "T", "T", "CT", "CT", "CT", "T",
        ];
        let rounds = winners
            .iter()
            .enumerate()
            .map(|(index, winner)| {
                let number = u32::try_from(index + 1).expect("fixture round number");
                let roster = if number <= 12 {
                    roster(&furia, "T", &falcons, "CT")
                } else {
                    roster(&furia, "CT", &falcons, "T")
                };
                round(number, winner, roster)
            })
            .collect();
        let mut analysis = MatchAnalysis {
            demo_id: Uuid::new_v4(),
            map_name: "de_mirage".to_owned(),
            tick_rate: 64.0,
            duration_seconds: 2_958.062_5,
            verified_total_ticks: None,
            teams: vec![
                team_summary("T", 9, &falcons),
                team_summary("CT", 12, &furia),
            ],
            players: furia
                .iter()
                .map(|id| player(id, "CT"))
                .chain(falcons.iter().map(|id| player(id, "T")))
                .collect(),
            rounds,
            highlights: vec![],
        };

        assert!(analysis.normalize_team_continuity());
        assert_eq!(analysis.teams[0].score, 8);
        assert_eq!(analysis.teams[1].score, 13);
        assert_eq!(
            analysis.rounds.last().map(|round| (
                round.winner.as_str(),
                round.team_a_score,
                round.team_b_score
            )),
            Some(("B", 8, 13))
        );
    }

    #[test]
    fn verified_local_lineups_use_only_the_exact_five_player_rosters() {
        let team_a = [
            "76561198000000001",
            "76561198000000002",
            "76561198000000003",
            "76561198000000004",
            "76561198000000005",
        ];
        let team_b = [
            "76561198000000006",
            "76561198000000007",
            "76561198000000008",
            "76561198000000009",
            "76561198000000010",
        ];
        let analysis = MatchAnalysis {
            demo_id: Uuid::new_v4(),
            map_name: "de_mirage".to_owned(),
            tick_rate: 64.0,
            duration_seconds: 120.0,
            verified_total_ticks: None,
            teams: vec![team_summary("A", 1, &team_a), team_summary("B", 2, &team_b)],
            players: team_a
                .iter()
                .map(|id| player(id, "A"))
                .chain(team_b.iter().map(|id| player(id, "B")))
                .collect(),
            rounds: vec![
                round(1, "A", roster(&team_a, "T", &team_b, "CT")),
                round(2, "B", roster(&team_a, "T", &team_b, "CT")),
                round(3, "B", roster(&team_a, "CT", &team_b, "T")),
            ],
            highlights: vec![],
        };

        let lineups = analysis.verified_local_lineups().expect("verified lineups");
        assert_eq!(lineups.len(), 2);
        assert_eq!(lineups[0].members, team_a.map(str::to_owned));
        assert_eq!(lineups[0].rounds_for, 1);
        assert_eq!(lineups[0].rounds_against, 2);
        assert_eq!(lineups[0].opponent_lineup_id, lineups[1].lineup_id);
        assert_eq!(lineups[0].lineup_id.len(), 64);
    }

    fn roster(
        anchor: &[&str; 5],
        anchor_side: &str,
        opponent: &[&str; 5],
        opponent_side: &str,
    ) -> BTreeMap<String, String> {
        anchor
            .iter()
            .map(|id| ((*id).to_owned(), anchor_side.to_owned()))
            .chain(
                opponent
                    .iter()
                    .map(|id| ((*id).to_owned(), opponent_side.to_owned())),
            )
            .collect()
    }

    #[allow(clippy::needless_pass_by_value)] // The fixture JSON owns the roster value.
    fn round(number: u32, winner: &str, roster: BTreeMap<String, String>) -> RoundSummary {
        RoundSummary {
            number,
            start_tick: u64::from(number) * 100,
            end_tick: u64::from(number) * 100 + 99,
            winner: winner.to_owned(),
            reason: String::new(),
            team_a_score: 0,
            team_b_score: 0,
            events: vec![TimelineEvent {
                id: format!("round-{number}-start"),
                tick: u64::from(number) * 100,
                seconds: f64::from(number),
                kind: EventKind::RoundStart,
                actor: None,
                target: None,
                weapon: None,
                headshot: false,
                penetrated: false,
                position: None,
                detail: json!({ "_round_roster": roster }),
            }],
        }
    }

    fn player(id: &str, side: &str) -> PlayerStats {
        PlayerStats {
            steam_id: id.to_owned(),
            spectator_slot: None,
            name: id.to_owned(),
            team: side.to_owned(),
            kills: 0,
            deaths: 0,
            assists: 0,
            headshots: 0,
            damage: 0,
            adr: 0.0,
            kill_death_ratio: 0.0,
            score: 0,
        }
    }

    fn team_summary(side: &str, score: u32, players: &[&str; 5]) -> TeamSummary {
        TeamSummary {
            name: format!("Team {side}"),
            side: side.to_owned(),
            score,
            players: players.iter().map(|id| (*id).to_owned()).collect(),
        }
    }
}
