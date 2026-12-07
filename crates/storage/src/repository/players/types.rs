use chrono::{DateTime, Utc};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayerDirectorySort {
    Player,
    Team,
    Matches,
    Kd,
    Kills,
    Deaths,
    Assists,
    Headshots,
    Adr,
    Damage,
    LastMatch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayerSortDirection {
    Asc,
    Desc,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayerDirectoryQuery {
    pub search: Option<String>,
    pub page: u32,
    pub page_size: u32,
    pub sort: PlayerDirectorySort,
    pub direction: PlayerSortDirection,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PlayerProjectionCoverage {
    pub projected_demos: u64,
    pub total_analyses: u64,
    pub projection_complete: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct PlayerAggregateStats {
    pub matches: u32,
    pub kills: u64,
    pub deaths: u64,
    pub assists: u64,
    pub headshots: u64,
    pub damage: u64,
    pub average_adr: Option<f64>,
    pub average_kill_death_ratio: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProjectedPlayer {
    pub steam_id: String,
    pub name: String,
    pub aliases: Vec<String>,
    pub aliases_total: u64,
    pub last_team: Option<String>,
    pub last_match_date: Option<DateTime<Utc>>,
    pub last_cataloged_at: DateTime<Utc>,
    pub stats: PlayerAggregateStats,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlayerDirectoryPage {
    pub items: Vec<ProjectedPlayer>,
    pub total: u64,
    pub page: u32,
    pub page_size: u32,
    pub coverage: PlayerProjectionCoverage,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlayerProfile {
    pub player: ProjectedPlayer,
    pub coverage: PlayerProjectionCoverage,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlayerComparisonProjection {
    pub players: [Option<ProjectedPlayer>; 2],
    pub coverage: PlayerProjectionCoverage,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayerMatchQuery {
    pub steam_id: String,
    pub page: u32,
    pub page_size: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProjectedPlayerMatch {
    pub demo_id: Uuid,
    pub demo_name: String,
    pub map_name: Option<String>,
    pub match_date: Option<DateTime<Utc>>,
    pub cataloged_at: DateTime<Utc>,
    pub team: Option<String>,
    pub kills: u32,
    pub deaths: u32,
    pub assists: u32,
    pub headshots: u32,
    pub damage: u32,
    pub adr: Option<f64>,
    pub kill_death_ratio: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlayerMatchPage {
    pub steam_id: String,
    pub items: Vec<ProjectedPlayerMatch>,
    pub total: u64,
    pub page: u32,
    pub page_size: u32,
    pub coverage: PlayerProjectionCoverage,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayerMapQuery {
    pub steam_id: String,
    pub page: u32,
    pub page_size: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProjectedPlayerMap {
    pub map_name: Option<String>,
    pub stats: PlayerAggregateStats,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlayerMapPage {
    pub steam_id: String,
    pub items: Vec<ProjectedPlayerMap>,
    pub total: u64,
    pub page: u32,
    pub page_size: u32,
    pub coverage: PlayerProjectionCoverage,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayerHeatmapKind {
    All,
    Kills,
    Deaths,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayerHeatmapQuery {
    pub steam_id: String,
    pub map_name: String,
    pub kind: PlayerHeatmapKind,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProjectedPlayerHeatPoint {
    pub demo_id: Uuid,
    pub evidence_id: String,
    pub round: u32,
    pub tick: u64,
    pub kind: PlayerHeatmapKind,
    pub x: f64,
    pub y: f64,
    pub floor: i32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlayerHeatmapProjection {
    pub steam_id: String,
    pub map_name: String,
    pub points: Vec<ProjectedPlayerHeatPoint>,
    pub total: u64,
    pub maximum_points: u64,
    pub complete: bool,
    pub coverage: PlayerProjectionCoverage,
}

#[derive(Debug)]
pub(super) struct PersistedProjectedPlayer {
    pub(super) steam_id: String,
    pub(super) name: String,
    pub(super) last_team: Option<String>,
    pub(super) last_match_date: Option<DateTime<Utc>>,
    pub(super) last_cataloged_at: DateTime<Utc>,
    pub(super) stats: PlayerAggregateStats,
}
