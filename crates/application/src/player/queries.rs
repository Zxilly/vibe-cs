use serde::{Deserialize, Serialize};
use ts_rs::TS;
use vibe_cs_domain::DomainError;

pub const MAXIMUM_PLAYER_MATCH_PAGE: u32 = 10_000;
pub const MAXIMUM_PLAYER_MATCH_PAGE_SIZE: u32 = 100;

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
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

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PlayerDirectorySortDirection {
    Asc,
    Desc,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct PlayerDirectoryQuery {
    pub search: Option<String>,
    pub page: Option<u32>,
    pub page_size: Option<u32>,
    pub sort: PlayerDirectorySort,
    pub direction: PlayerDirectorySortDirection,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct PlayerComparisonQuery {
    pub left: String,
    pub right: String,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct PlayerMatchQuery {
    pub page: u32,
    pub page_size: u32,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct PlayerMapQuery {
    pub page: u32,
    pub page_size: u32,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum PlayerHeatmapKind {
    All,
    Kills,
    Deaths,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct PlayerHeatmapQuery {
    pub map: String,
    pub kind: PlayerHeatmapKind,
}

impl PlayerMatchQuery {
    /// Validates the exact bounded pagination contract.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError::InvalidInput`] when either pagination field is outside its
    /// supported range.
    pub fn validate(&self) -> Result<(), DomainError> {
        if self.page == 0 || self.page > MAXIMUM_PLAYER_MATCH_PAGE {
            return Err(DomainError::InvalidInput(format!(
                "page must be between 1 and {MAXIMUM_PLAYER_MATCH_PAGE}"
            )));
        }
        if self.page_size == 0 || self.page_size > MAXIMUM_PLAYER_MATCH_PAGE_SIZE {
            return Err(DomainError::InvalidInput(format!(
                "page_size must be between 1 and {MAXIMUM_PLAYER_MATCH_PAGE_SIZE}"
            )));
        }
        Ok(())
    }
}

impl PlayerMapQuery {
    /// Validates the exact bounded pagination contract.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError::InvalidInput`] when either pagination field is outside its
    /// supported range.
    pub fn validate(&self) -> Result<(), DomainError> {
        validate_player_page(self.page, self.page_size)
    }
}

impl PlayerHeatmapQuery {
    /// Validates the exact map-scoped heatmap contract.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError::InvalidInput`] when the map is empty, unbounded or contains
    /// control characters.
    pub fn validate(&self) -> Result<(), DomainError> {
        let map = self.map.trim();
        if map.is_empty()
            || map.chars().count() > 128
            || map.chars().any(char::is_control)
            || map != self.map
        {
            return Err(DomainError::InvalidInput(
                "map must contain 1 to 128 non-control characters without outer whitespace"
                    .to_owned(),
            ));
        }
        Ok(())
    }
}

fn validate_player_page(page: u32, page_size: u32) -> Result<(), DomainError> {
    if page == 0 || page > MAXIMUM_PLAYER_MATCH_PAGE {
        return Err(DomainError::InvalidInput(format!(
            "page must be between 1 and {MAXIMUM_PLAYER_MATCH_PAGE}"
        )));
    }
    if page_size == 0 || page_size > MAXIMUM_PLAYER_MATCH_PAGE_SIZE {
        return Err(DomainError::InvalidInput(format!(
            "page_size must be between 1 and {MAXIMUM_PLAYER_MATCH_PAGE_SIZE}"
        )));
    }
    Ok(())
}
