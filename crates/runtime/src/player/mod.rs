use std::{collections::BTreeMap, path::PathBuf, sync::Arc};

use async_trait::async_trait;
use url::Url;
use vibe_cs_application::{
    AvatarCacheCleanup, AvatarCacheStatus, PlayerAvatar, PlayerComparison, PlayerComparisonQuery,
    PlayerDirectoryItem, PlayerDirectoryPage, PlayerDirectoryQuery, PlayerHeatmap,
    PlayerHeatmapQuery, PlayerMapPage, PlayerMapQuery, PlayerMatchPage, PlayerMatchQuery,
    PlayerPort, PlayerProfile, PlayerSteamProfile,
};
use vibe_cs_domain::DomainError;
use vibe_cs_integrations::{
    IntegrationError, SecretString, SteamAvatarImage, SteamPlayerProfilePort, SteamPlayerSummary,
    SteamProfileClient,
};
use vibe_cs_storage::{
    PlayerDirectoryQuery as StoragePlayerDirectoryQuery,
    PlayerHeatmapQuery as StoragePlayerHeatmapQuery, PlayerMapQuery as StoragePlayerMapQuery,
    PlayerMatchQuery as StoragePlayerMatchQuery,
};

use crate::avatar_cache::AvatarCache;

mod mapping;
#[cfg(test)]
mod tests;

use self::mapping::{
    exact_player_absence, integration_error, projected_heat_point, projected_map, projected_match,
    projected_player, projection_coverage, require_projected_player, storage_direction,
    storage_error, storage_heatmap_kind, storage_sort, summary_profile, validate_map_query,
    validate_match_query, validate_query, validate_steam_id,
};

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
                sort: storage_sort(sort),
                direction: storage_direction(direction),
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
            coverage: projection_coverage(projected.coverage),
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
            coverage: projection_coverage(projected.coverage),
        })
    }

    async fn matches(
        &self,
        steam_id: String,
        query: PlayerMatchQuery,
    ) -> Result<PlayerMatchPage, DomainError> {
        validate_steam_id(&steam_id)?;
        let (page, page_size) = validate_match_query(&query)?;
        let requested_steam_id = steam_id.clone();
        let projected = self
            .storage
            .list_player_matches(StoragePlayerMatchQuery {
                steam_id,
                page,
                page_size,
            })
            .await
            .map_err(|error| storage_error(&error))?;
        if projected.total == 0 {
            return Err(exact_player_absence(projected.coverage, "player"));
        }
        Ok(PlayerMatchPage {
            steam_id: requested_steam_id,
            items: projected.items.into_iter().map(projected_match).collect(),
            total: projected.total,
            page: projected.page,
            page_size: projected.page_size,
            coverage: projection_coverage(projected.coverage),
        })
    }

    async fn maps(
        &self,
        steam_id: String,
        query: PlayerMapQuery,
    ) -> Result<PlayerMapPage, DomainError> {
        validate_steam_id(&steam_id)?;
        let (page, page_size) = validate_map_query(&query)?;
        let requested_steam_id = steam_id.clone();
        let projected = self
            .storage
            .list_player_maps(StoragePlayerMapQuery {
                steam_id,
                page,
                page_size,
            })
            .await
            .map_err(|error| storage_error(&error))?;
        if projected.total == 0 {
            return Err(exact_player_absence(projected.coverage, "player"));
        }
        Ok(PlayerMapPage {
            steam_id: requested_steam_id,
            items: projected.items.into_iter().map(projected_map).collect(),
            total: projected.total,
            page: projected.page,
            page_size: projected.page_size,
            coverage: projection_coverage(projected.coverage),
        })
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
                kind: storage_heatmap_kind(query.kind),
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
            coverage: projection_coverage(projected.coverage),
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
            coverage: projection_coverage(projected.coverage),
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
