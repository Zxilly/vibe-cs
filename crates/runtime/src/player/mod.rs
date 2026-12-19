use std::{collections::BTreeMap, path::PathBuf, sync::Arc};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use url::Url;
use vibe_cs_application::{
    AvatarCacheCleanup, AvatarCacheStatus, PlayerAvatar, PlayerComparison, PlayerComparisonQuery,
    PlayerDirectoryItem, PlayerDirectoryPage, PlayerDirectoryQuery, PlayerDirectorySort,
    PlayerDirectorySortDirection, PlayerHeatmap, PlayerHeatmapPoint, PlayerHeatmapQuery,
    PlayerMapPage, PlayerMapQuery, PlayerMatchPage, PlayerMatchQuery, PlayerPort, PlayerProfile,
    PlayerProjectionCoverage, PlayerSteamProfile, SteamProfileState,
};
use vibe_cs_domain::DomainError;
use vibe_cs_integrations::{
    IntegrationError, SecretString, SteamAvatarImage, SteamPlayerSummary, SteamProfileClient,
    is_steam_id,
};
use vibe_cs_storage::{
    PlayerDirectoryQuery as StoragePlayerDirectoryQuery,
    PlayerHeatmapQuery as StoragePlayerHeatmapQuery, PlayerMapQuery as StoragePlayerMapQuery,
    PlayerMatchQuery as StoragePlayerMatchQuery, ProjectedPlayer, ProjectedPlayerHeatPoint,
};

use crate::avatar_cache::AvatarCache;

#[cfg(test)]
mod tests;

const MAXIMUM_PLAYER_PAGE_SIZE: u32 = 100;
const MAXIMUM_PLAYER_PAGE: u32 = 10_000;
const MAXIMUM_SEARCH_CHARS: usize = 128;

#[async_trait]
trait RuntimePlayerBackend: Send + Sync + std::fmt::Debug {
    async fn summaries(
        &self,
        api_key: SecretString,
        steam_ids: &[String],
    ) -> Result<Vec<SteamPlayerSummary>, IntegrationError>;
    async fn avatar(
        &self,
        api_key: SecretString,
        url: &Url,
    ) -> Result<SteamAvatarImage, IntegrationError>;
}

#[derive(Debug, Default)]
struct SystemPlayerBackend;

#[async_trait]
impl RuntimePlayerBackend for SystemPlayerBackend {
    async fn summaries(
        &self,
        api_key: SecretString,
        steam_ids: &[String],
    ) -> Result<Vec<SteamPlayerSummary>, IntegrationError> {
        SteamProfileClient::new(api_key)?.summaries(steam_ids).await
    }

    async fn avatar(
        &self,
        api_key: SecretString,
        url: &Url,
    ) -> Result<SteamAvatarImage, IntegrationError> {
        SteamProfileClient::new(api_key)?.avatar(url).await
    }
}

#[derive(Debug, Clone)]
pub struct RuntimePlayerPort {
    storage: vibe_cs_storage::Storage,
    backend: Arc<dyn RuntimePlayerBackend>,
    avatar_cache: AvatarCache,
}

impl RuntimePlayerPort {
    #[must_use]
    pub fn new(storage: vibe_cs_storage::Storage, avatar_cache_dir: PathBuf) -> Self {
        Self {
            storage,
            backend: Arc::new(SystemPlayerBackend),
            avatar_cache: AvatarCache::new(avatar_cache_dir),
        }
    }

    #[cfg(test)]
    fn with_backend(mut self, backend: Arc<dyn RuntimePlayerBackend>) -> Self {
        self.backend = backend;
        self
    }

    async fn steam_api_key(&self) -> Result<Option<SecretString>, DomainError> {
        let key = self
            .storage
            .get_config()
            .await
            .map_err(|error| storage_error(&error))?
            .unwrap_or_default()
            .steam
            .web_api_key;
        let key = key.trim();
        Ok((!key.is_empty()).then(|| SecretString::new(key)))
    }

    async fn enrich(&self, players: &mut [PlayerDirectoryItem]) -> Result<(), DomainError> {
        let Some(api_key) = self.steam_api_key().await? else {
            return Ok(());
        };
        let ids = players
            .iter()
            .map(|player| player.steam_id.clone())
            .collect::<Vec<_>>();
        if ids.is_empty() {
            return Ok(());
        }
        let summaries = match self.backend.summaries(api_key, &ids).await {
            Ok(summaries) => summaries,
            Err(error) => {
                tracing::warn!(%error, "Steam player profile enrichment failed");
                for player in players {
                    player.steam = PlayerSteamProfile::unavailable(
                        "Steam public profile is temporarily unavailable",
                    );
                }
                return Ok(());
            }
        };
        let summaries = summaries
            .into_iter()
            .map(|summary| (summary.steam_id.clone(), summary))
            .collect::<BTreeMap<_, _>>();
        for player in players {
            player.steam = summaries.get(&player.steam_id).map_or_else(
                || PlayerSteamProfile::unavailable("Steam did not return a public profile"),
                summary_profile,
            );
        }
        Ok(())
    }

    async fn require_local_player(&self, steam_id: &str) -> Result<(), DomainError> {
        validate_steam_id(steam_id)?;
        let projected = self
            .storage
            .get_players([steam_id.to_owned(), steam_id.to_owned()])
            .await
            .map_err(|error| storage_error(&error))?;
        require_projected_player(projected.players[0].as_ref(), projected.coverage, "player")?;
        Ok(())
    }
}

#[async_trait]
impl PlayerPort for RuntimePlayerPort {
    async fn list(&self, query: PlayerDirectoryQuery) -> Result<PlayerDirectoryPage, DomainError> {
        let (page, page_size, search, sort, direction) = validate_query(query)?;
        let projected = self
            .storage
            .list_players(StoragePlayerDirectoryQuery {
                search,
                page,
                page_size,
                sort,
                direction,
            })
            .await
            .map_err(|error| storage_error(&error))?;
        let mut items = projected
            .items
            .into_iter()
            .map(projected_player)
            .collect::<Vec<_>>();
        self.enrich(&mut items).await?;
        Ok(PlayerDirectoryPage {
            items,
            total: projected.total,
            page: projected.page,
            page_size: projected.page_size,
            coverage: projected.coverage,
        })
    }

    async fn get(&self, steam_id: String) -> Result<PlayerProfile, DomainError> {
        validate_steam_id(&steam_id)?;
        let projected = self
            .storage
            .get_players([steam_id.clone(), steam_id])
            .await
            .map_err(|error| storage_error(&error))?;
        let player =
            require_projected_player(projected.players[0].as_ref(), projected.coverage, "player")?
                .clone();
        let mut items = vec![projected_player(player)];
        self.enrich(&mut items).await?;
        Ok(PlayerProfile {
            player: items.remove(0),
            coverage: projected.coverage,
        })
    }

    async fn matches(
        &self,
        steam_id: String,
        query: PlayerMatchQuery,
    ) -> Result<PlayerMatchPage, DomainError> {
        validate_steam_id(&steam_id)?;
        query.validate()?;
        let page = self
            .storage
            .list_player_matches(StoragePlayerMatchQuery {
                steam_id,
                page: query.page,
                page_size: query.page_size,
            })
            .await
            .map_err(|error| storage_error(&error))?;
        if page.total == 0 {
            return Err(exact_player_absence(page.coverage, "player"));
        }
        Ok(page)
    }

    async fn maps(
        &self,
        steam_id: String,
        query: PlayerMapQuery,
    ) -> Result<PlayerMapPage, DomainError> {
        validate_steam_id(&steam_id)?;
        query.validate()?;
        let page = self
            .storage
            .list_player_maps(StoragePlayerMapQuery {
                steam_id,
                page: query.page,
                page_size: query.page_size,
            })
            .await
            .map_err(|error| storage_error(&error))?;
        if page.total == 0 {
            return Err(exact_player_absence(page.coverage, "player"));
        }
        Ok(page)
    }

    async fn heatmap(
        &self,
        steam_id: String,
        query: PlayerHeatmapQuery,
    ) -> Result<PlayerHeatmap, DomainError> {
        self.require_local_player(&steam_id).await?;
        query.validate()?;
        let projected = self
            .storage
            .player_heatmap(StoragePlayerHeatmapQuery {
                steam_id: steam_id.clone(),
                map_name: query.map,
                kind: query.kind,
            })
            .await
            .map_err(|error| storage_error(&error))?;
        if !projected.coverage.projection_complete {
            return Err(DomainError::DependencyUnavailable(
                "player heatmap projection is incomplete".to_owned(),
            ));
        }
        Ok(PlayerHeatmap {
            steam_id,
            map_name: projected.map_name,
            points: projected
                .points
                .into_iter()
                .map(|point| projected_heat_point(point, &projected.steam_id))
                .collect(),
            total: projected.total,
            maximum_points: projected.maximum_points,
            complete: projected.complete,
            coverage: projected.coverage,
        })
    }

    async fn compare(&self, query: PlayerComparisonQuery) -> Result<PlayerComparison, DomainError> {
        validate_steam_id(&query.left)?;
        validate_steam_id(&query.right)?;
        if query.left == query.right {
            return Err(DomainError::InvalidInput(
                "player comparison requires two different Steam IDs".to_owned(),
            ));
        }

        let projected = self
            .storage
            .get_players([query.left.clone(), query.right.clone()])
            .await
            .map_err(|error| storage_error(&error))?;
        let [left, right] = projected.players;
        let left = require_projected_player(
            left.as_ref(),
            projected.coverage,
            &format!("player {}", query.left),
        )?
        .clone();
        let right = require_projected_player(
            right.as_ref(),
            projected.coverage,
            &format!("player {}", query.right),
        )?
        .clone();
        let mut players = [projected_player(left), projected_player(right)];
        self.enrich(&mut players).await?;
        Ok(PlayerComparison {
            players,
            coverage: projected.coverage,
        })
    }

    async fn avatar(&self, steam_id: String) -> Result<PlayerAvatar, DomainError> {
        self.require_local_player(&steam_id).await?;
        let api_key = self.steam_api_key().await?.ok_or_else(|| {
            DomainError::DependencyUnavailable(
                "Steam avatar is unavailable until a Web API key is configured".to_owned(),
            )
        })?;
        let backend = Arc::clone(&self.backend);
        let id = steam_id.clone();
        self.avatar_cache
            .resolve(&steam_id, move || async move {
                let summaries = backend
                    .summaries(api_key.clone(), std::slice::from_ref(&id))
                    .await
                    .map_err(integration_error)?;
                let url = summaries
                    .into_iter()
                    .find(|summary| summary.steam_id == id)
                    .and_then(|summary| summary.avatar_url)
                    .ok_or_else(|| {
                        DomainError::DependencyUnavailable(
                            "Steam did not return a trusted avatar for this player".to_owned(),
                        )
                    })?;
                backend
                    .avatar(api_key, &url)
                    .await
                    .map_err(integration_error)
            })
            .await
    }

    async fn avatar_cache_status(&self) -> Result<AvatarCacheStatus, DomainError> {
        self.avatar_cache.status().await
    }

    async fn clear_avatar_cache(&self) -> Result<AvatarCacheCleanup, DomainError> {
        self.avatar_cache.clear().await
    }
}

fn projected_player(player: ProjectedPlayer) -> PlayerDirectoryItem {
    PlayerDirectoryItem {
        steam_id: player.steam_id,
        name: player.name,
        aliases: player.aliases,
        aliases_total: player.aliases_total,
        last_team: player.last_team,
        last_match_date: player.last_match_date,
        last_cataloged_at: player.last_cataloged_at,
        stats: player.stats,
        steam: PlayerSteamProfile::not_configured(),
    }
}

fn projected_heat_point(point: ProjectedPlayerHeatPoint, steam_id: &str) -> PlayerHeatmapPoint {
    PlayerHeatmapPoint {
        analysis_href: player_heatmap_href(&point, steam_id, "rounds"),
        replay_href: player_heatmap_href(&point, steam_id, "replay"),
        demo_id: point.demo_id,
        evidence_id: point.evidence_id,
        round: point.round,
        tick: point.tick,
        kind: point.kind,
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

fn require_projected_player<'a, T>(
    player: Option<&'a T>,
    coverage: PlayerProjectionCoverage,
    resource: &str,
) -> Result<&'a T, DomainError> {
    player.ok_or_else(|| exact_player_absence(coverage, resource))
}

fn exact_player_absence(coverage: PlayerProjectionCoverage, resource: &str) -> DomainError {
    if coverage.projection_complete {
        DomainError::NotFound(resource.to_owned())
    } else {
        DomainError::DependencyUnavailable(
            "player projection is incomplete; exact player absence cannot be proven".to_owned(),
        )
    }
}

fn summary_profile(summary: &SteamPlayerSummary) -> PlayerSteamProfile {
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

fn validate_query(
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

fn validate_steam_id(steam_id: &str) -> Result<(), DomainError> {
    if is_steam_id(steam_id) {
        Ok(())
    } else {
        Err(DomainError::InvalidInput(
            "Steam ID must contain exactly 17 digits".to_owned(),
        ))
    }
}

fn storage_error(error: &vibe_cs_storage::StorageError) -> DomainError {
    DomainError::Internal(format!("player directory storage failed: {error}"))
}

fn integration_error(error: IntegrationError) -> DomainError {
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
