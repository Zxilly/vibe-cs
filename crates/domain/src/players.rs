use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use ts_rs::TS;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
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

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PlayerSortDirection {
    Asc,
    Desc,
}

pub type PlayerDirectorySortDirection = PlayerSortDirection;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum PlayerHeatmapKind {
    All,
    Kills,
    Deaths,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum SteamProfileState {
    Available,
    NotConfigured,
    Unavailable,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, TS)]
#[ts(export)]
pub struct PlayerSteamProfile {
    pub state: SteamProfileState,
    pub persona_name: Option<String>,
    pub real_name: Option<String>,
    pub profile_url: Option<String>,
    pub country_code: Option<String>,
    pub persona_state: Option<u8>,
    pub last_logoff: Option<DateTime<Utc>>,
    pub created_at: Option<DateTime<Utc>>,
    pub avatar_url: Option<String>,
    pub reason: Option<String>,
}

impl PlayerSteamProfile {
    #[must_use]
    pub fn not_configured() -> Self {
        Self {
            state: SteamProfileState::NotConfigured,
            persona_name: None,
            real_name: None,
            profile_url: None,
            country_code: None,
            persona_state: None,
            last_logoff: None,
            created_at: None,
            avatar_url: None,
            reason: Some("Steam Web API key is not configured".to_owned()),
        }
    }

    #[must_use]
    pub fn unavailable(reason: impl Into<String>) -> Self {
        Self {
            state: SteamProfileState::Unavailable,
            persona_name: None,
            real_name: None,
            profile_url: None,
            country_code: None,
            persona_state: None,
            last_logoff: None,
            created_at: None,
            avatar_url: None,
            reason: Some(reason.into()),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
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

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct PlayerDirectoryItem {
    pub steam_id: String,
    pub name: String,
    pub aliases: Vec<String>,
    pub aliases_total: u64,
    pub last_team: Option<String>,
    pub last_match_date: Option<DateTime<Utc>>,
    pub last_cataloged_at: DateTime<Utc>,
    pub stats: PlayerAggregateStats,
    pub steam: PlayerSteamProfile,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct PlayerMatch {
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

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct PlayerProjectionCoverage {
    pub projected_demos: u64,
    pub total_analyses: u64,
    pub projection_complete: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct PlayerDirectoryPage {
    pub items: Vec<PlayerDirectoryItem>,
    pub total: u64,
    pub page: u32,
    pub page_size: u32,
    pub coverage: PlayerProjectionCoverage,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct PlayerMatchPage {
    pub steam_id: String,
    pub items: Vec<PlayerMatch>,
    pub total: u64,
    pub page: u32,
    pub page_size: u32,
    pub coverage: PlayerProjectionCoverage,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct PlayerMapItem {
    pub map_name: Option<String>,
    pub stats: PlayerAggregateStats,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct PlayerMapPage {
    pub steam_id: String,
    pub items: Vec<PlayerMapItem>,
    pub total: u64,
    pub page: u32,
    pub page_size: u32,
    pub coverage: PlayerProjectionCoverage,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct PlayerHeatmapPoint {
    pub demo_id: Uuid,
    pub evidence_id: String,
    pub round: u32,
    pub tick: u64,
    pub kind: PlayerHeatmapKind,
    pub x: f64,
    pub y: f64,
    pub floor: i32,
    pub analysis_href: String,
    pub replay_href: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct PlayerHeatmap {
    pub steam_id: String,
    pub map_name: String,
    pub points: Vec<PlayerHeatmapPoint>,
    pub total: u64,
    pub maximum_points: u64,
    pub complete: bool,
    pub coverage: PlayerProjectionCoverage,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PlayerComparison {
    pub players: [PlayerDirectoryItem; 2],
    pub coverage: PlayerProjectionCoverage,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct PlayerProfile {
    pub player: PlayerDirectoryItem,
    pub coverage: PlayerProjectionCoverage,
}

#[derive(Clone, PartialEq, Eq)]
pub struct PlayerAvatar {
    pub bytes: Vec<u8>,
    pub content_type: String,
    pub etag: String,
    pub last_modified: DateTime<Utc>,
    pub cached: bool,
}

impl std::fmt::Debug for PlayerAvatar {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PlayerAvatar")
            .field("bytes", &self.bytes.len())
            .field("content_type", &self.content_type)
            .field("etag", &self.etag)
            .field("last_modified", &self.last_modified)
            .field("cached", &self.cached)
            .finish()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AvatarCacheStatus {
    pub entries: u64,
    pub bytes: u64,
    pub maximum_entries: u64,
    pub maximum_bytes: u64,
    pub scan_complete: bool,
    pub checked_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AvatarCacheCleanup {
    pub removed_entries: u64,
    pub freed_bytes: u64,
    pub failed_entries: u64,
    pub scan_complete: bool,
    pub completed_at: DateTime<Utc>,
}
