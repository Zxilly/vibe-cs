use chrono::{DateTime, Utc};
use vibe_cs_application::{
    PlayerAggregateStats, PlayerDirectoryItem, PlayerDirectoryQuery, PlayerDirectorySort,
    PlayerDirectorySortDirection, PlayerHeatmapKind, PlayerHeatmapPoint, PlayerMapItem,
    PlayerMapQuery, PlayerMatch, PlayerMatchQuery, PlayerProjectionCoverage, PlayerSteamProfile,
    SteamProfileState,
};
use vibe_cs_domain::DomainError;
use vibe_cs_integrations::{IntegrationError, SteamPlayerSummary, is_steam_id};
use vibe_cs_storage::{
    PlayerDirectorySort as StoragePlayerDirectorySort,
    PlayerHeatmapKind as StoragePlayerHeatmapKind,
    PlayerProjectionCoverage as StoragePlayerProjectionCoverage,
    PlayerSortDirection as StoragePlayerSortDirection, ProjectedPlayer, ProjectedPlayerHeatPoint,
    ProjectedPlayerMap, ProjectedPlayerMatch,
};

const MAXIMUM_PLAYER_PAGE_SIZE: u32 = 100;
const MAXIMUM_PLAYER_PAGE: u32 = 10_000;
const MAXIMUM_SEARCH_CHARS: usize = 128;

pub(super) fn projected_match(projected: ProjectedPlayerMatch) -> PlayerMatch {
    PlayerMatch {
        demo_id: projected.demo_id,
        demo_name: projected.demo_name,
        map_name: projected.map_name,
        match_date: projected.match_date,
        cataloged_at: projected.cataloged_at,
        team: projected.team,
        kills: projected.kills,
        deaths: projected.deaths,
        assists: projected.assists,
        headshots: projected.headshots,
        damage: projected.damage,
        adr: projected.adr,
        kill_death_ratio: projected.kill_death_ratio,
    }
}

pub(super) fn projected_map(projected: ProjectedPlayerMap) -> PlayerMapItem {
    PlayerMapItem {
        map_name: projected.map_name,
        stats: PlayerAggregateStats {
            matches: projected.stats.matches,
            kills: projected.stats.kills,
            deaths: projected.stats.deaths,
            assists: projected.stats.assists,
            headshots: projected.stats.headshots,
            damage: projected.stats.damage,
            average_adr: projected.stats.average_adr,
            average_kill_death_ratio: projected.stats.average_kill_death_ratio,
        },
    }
}

pub(super) const fn storage_heatmap_kind(kind: PlayerHeatmapKind) -> StoragePlayerHeatmapKind {
    match kind {
        PlayerHeatmapKind::All => StoragePlayerHeatmapKind::All,
        PlayerHeatmapKind::Kills => StoragePlayerHeatmapKind::Kills,
        PlayerHeatmapKind::Deaths => StoragePlayerHeatmapKind::Deaths,
    }
}

pub(super) fn projected_heat_point(
    point: ProjectedPlayerHeatPoint,
    steam_id: &str,
) -> PlayerHeatmapPoint {
    let kind = match point.kind {
        StoragePlayerHeatmapKind::Kills => PlayerHeatmapKind::Kills,
        StoragePlayerHeatmapKind::Deaths => PlayerHeatmapKind::Deaths,
        StoragePlayerHeatmapKind::All => unreachable!("stored heat points are role-specific"),
    };
    PlayerHeatmapPoint {
        analysis_href: player_heatmap_href(&point, steam_id, "rounds"),
        replay_href: player_heatmap_href(&point, steam_id, "replay"),
        demo_id: point.demo_id,
        evidence_id: point.evidence_id,
        round: point.round,
        tick: point.tick,
        kind,
        x: point.x,
        y: point.y,
        floor: point.floor,
    }
}

fn player_heatmap_href(point: &ProjectedPlayerHeatPoint, steam_id: &str, tab: &str) -> String {
    let mut query = url::form_urlencoded::Serializer::new(String::new());
    query.append_pair("demo", &point.demo_id.to_string());
    query.append_pair("tab", tab);
    query.append_pair("round", &point.round.to_string());
    query.append_pair("tick", &point.tick.to_string());
    query.append_pair("evidence", &point.evidence_id);
    query.append_pair("player", steam_id);
    format!("/analysis?{}", query.finish())
}

pub(super) fn projected_player(player: ProjectedPlayer) -> PlayerDirectoryItem {
    PlayerDirectoryItem {
        steam_id: player.steam_id,
        name: player.name,
        aliases: player.aliases,
        aliases_total: player.aliases_total,
        last_team: player.last_team,
        last_match_date: player.last_match_date,
        last_cataloged_at: player.last_cataloged_at,
        stats: PlayerAggregateStats {
            matches: player.stats.matches,
            kills: player.stats.kills,
            deaths: player.stats.deaths,
            assists: player.stats.assists,
            headshots: player.stats.headshots,
            damage: player.stats.damage,
            average_adr: player.stats.average_adr,
            average_kill_death_ratio: player.stats.average_kill_death_ratio,
        },
        steam: PlayerSteamProfile::not_configured(),
    }
}

pub(super) const fn projection_coverage(
    coverage: StoragePlayerProjectionCoverage,
) -> PlayerProjectionCoverage {
    PlayerProjectionCoverage {
        projected_demos: coverage.projected_demos,
        total_analyses: coverage.total_analyses,
        projection_complete: coverage.projection_complete,
    }
}

pub(super) fn require_projected_player<'a, T>(
    player: Option<&'a T>,
    coverage: StoragePlayerProjectionCoverage,
    resource: &str,
) -> Result<&'a T, DomainError> {
    player.ok_or_else(|| exact_player_absence(coverage, resource))
}

pub(super) fn exact_player_absence(
    coverage: StoragePlayerProjectionCoverage,
    resource: &str,
) -> DomainError {
    if coverage.projection_complete {
        DomainError::NotFound(resource.to_owned())
    } else {
        DomainError::DependencyUnavailable(
            "player projection is incomplete; exact player absence cannot be proven".to_owned(),
        )
    }
}

pub(super) fn summary_profile(summary: &SteamPlayerSummary) -> PlayerSteamProfile {
    PlayerSteamProfile {
        state: SteamProfileState::Available,
        persona_name: Some(summary.persona_name.clone()),
        real_name: summary.real_name.clone(),
        profile_url: summary.profile_url.as_ref().map(ToString::to_string),
        country_code: summary.country_code.clone(),
        persona_state: summary.persona_state,
        last_logoff: unix_time(summary.last_logoff),
        created_at: unix_time(summary.created_at),
        avatar_url: summary
            .avatar_url
            .as_ref()
            .map(|_| format!("/api/players/{}/avatar", summary.steam_id)),
        reason: None,
    }
}

fn unix_time(value: Option<u64>) -> Option<DateTime<Utc>> {
    value
        .and_then(|value| i64::try_from(value).ok())
        .and_then(|seconds| DateTime::from_timestamp(seconds, 0))
}

pub(super) fn validate_query(
    query: PlayerDirectoryQuery,
) -> Result<
    (
        u32,
        u32,
        Option<String>,
        PlayerDirectorySort,
        PlayerDirectorySortDirection,
    ),
    DomainError,
> {
    let page = query.page.unwrap_or(1);
    let page_size = query.page_size.unwrap_or(50);
    if page == 0 || page > MAXIMUM_PLAYER_PAGE {
        return Err(DomainError::InvalidInput(format!(
            "page must be between 1 and {MAXIMUM_PLAYER_PAGE}"
        )));
    }
    if page_size == 0 || page_size > MAXIMUM_PLAYER_PAGE_SIZE {
        return Err(DomainError::InvalidInput(format!(
            "page_size must be between 1 and {MAXIMUM_PLAYER_PAGE_SIZE}"
        )));
    }
    let search = query
        .search
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty());
    if search
        .as_ref()
        .is_some_and(|value| value.chars().count() > MAXIMUM_SEARCH_CHARS)
    {
        return Err(DomainError::InvalidInput(format!(
            "search must not exceed {MAXIMUM_SEARCH_CHARS} characters"
        )));
    }
    Ok((page, page_size, search, query.sort, query.direction))
}

pub(super) fn validate_match_query(query: &PlayerMatchQuery) -> Result<(u32, u32), DomainError> {
    query.validate()?;
    Ok((query.page, query.page_size))
}

pub(super) fn validate_map_query(query: &PlayerMapQuery) -> Result<(u32, u32), DomainError> {
    query.validate()?;
    Ok((query.page, query.page_size))
}

pub(super) const fn storage_sort(sort: PlayerDirectorySort) -> StoragePlayerDirectorySort {
    match sort {
        PlayerDirectorySort::Player => StoragePlayerDirectorySort::Player,
        PlayerDirectorySort::Team => StoragePlayerDirectorySort::Team,
        PlayerDirectorySort::Matches => StoragePlayerDirectorySort::Matches,
        PlayerDirectorySort::Kd => StoragePlayerDirectorySort::Kd,
        PlayerDirectorySort::Kills => StoragePlayerDirectorySort::Kills,
        PlayerDirectorySort::Deaths => StoragePlayerDirectorySort::Deaths,
        PlayerDirectorySort::Assists => StoragePlayerDirectorySort::Assists,
        PlayerDirectorySort::Headshots => StoragePlayerDirectorySort::Headshots,
        PlayerDirectorySort::Adr => StoragePlayerDirectorySort::Adr,
        PlayerDirectorySort::Damage => StoragePlayerDirectorySort::Damage,
        PlayerDirectorySort::LastMatch => StoragePlayerDirectorySort::LastMatch,
    }
}

pub(super) const fn storage_direction(
    direction: PlayerDirectorySortDirection,
) -> StoragePlayerSortDirection {
    match direction {
        PlayerDirectorySortDirection::Asc => StoragePlayerSortDirection::Asc,
        PlayerDirectorySortDirection::Desc => StoragePlayerSortDirection::Desc,
    }
}

pub(super) fn validate_steam_id(steam_id: &str) -> Result<(), DomainError> {
    if is_steam_id(steam_id) {
        Ok(())
    } else {
        Err(DomainError::InvalidInput(
            "Steam ID must contain exactly 17 digits".to_owned(),
        ))
    }
}

pub(super) fn storage_error(error: &vibe_cs_storage::StorageError) -> DomainError {
    DomainError::Internal(format!("player directory storage failed: {error}"))
}

pub(super) fn integration_error(error: IntegrationError) -> DomainError {
    match error {
        IntegrationError::InvalidInput(message)
        | IntegrationError::InvalidConfiguration(message) => DomainError::InvalidInput(message),
        IntegrationError::NotConfigured { message, .. } => {
            DomainError::DependencyUnavailable(message)
        }
        _ => DomainError::DependencyUnavailable(
            "Steam public profile service is unavailable".to_owned(),
        ),
    }
}
