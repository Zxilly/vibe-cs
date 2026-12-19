use chrono::{DateTime, Utc};
use uuid::Uuid;
pub use vibe_cs_domain::players::{
    PlayerAggregateStats, PlayerDirectorySort, PlayerHeatmapKind, PlayerMapItem, PlayerMapPage,
    PlayerMatch, PlayerMatchPage, PlayerProjectionCoverage, PlayerSortDirection,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayerDirectoryQuery {
    pub search: Option<String>,
    pub page: u32,
    pub page_size: u32,
    pub sort: PlayerDirectorySort,
    pub direction: PlayerSortDirection,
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
pub struct PlayerDirectoryProjection {
    pub items: Vec<ProjectedPlayer>,
    pub total: u64,
    pub page: u32,
    pub page_size: u32,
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayerMapQuery {
    pub steam_id: String,
    pub page: u32,
    pub page_size: u32,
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
