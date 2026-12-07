use async_trait::async_trait;
use vibe_cs_domain::DomainError;

use super::{
    AvatarCacheCleanup, AvatarCacheStatus, PlayerAvatar, PlayerComparison, PlayerComparisonQuery,
    PlayerDirectoryPage, PlayerDirectoryQuery, PlayerHeatmap, PlayerHeatmapQuery, PlayerMapPage,
    PlayerMapQuery, PlayerMatchPage, PlayerMatchQuery, PlayerProfile,
};

#[async_trait]
pub trait PlayerPort: Send + Sync + std::fmt::Debug {
    async fn list(&self, query: PlayerDirectoryQuery) -> Result<PlayerDirectoryPage, DomainError>;
    async fn get(&self, steam_id: String) -> Result<PlayerProfile, DomainError>;
    async fn matches(
        &self,
        steam_id: String,
        query: PlayerMatchQuery,
    ) -> Result<PlayerMatchPage, DomainError>;
    async fn maps(
        &self,
        steam_id: String,
        query: PlayerMapQuery,
    ) -> Result<PlayerMapPage, DomainError>;
    async fn heatmap(
        &self,
        steam_id: String,
        query: PlayerHeatmapQuery,
    ) -> Result<PlayerHeatmap, DomainError>;
    async fn compare(&self, query: PlayerComparisonQuery) -> Result<PlayerComparison, DomainError>;
    async fn avatar(&self, steam_id: String) -> Result<PlayerAvatar, DomainError>;
    async fn avatar_cache_status(&self) -> Result<AvatarCacheStatus, DomainError>;
    async fn clear_avatar_cache(&self) -> Result<AvatarCacheCleanup, DomainError>;
}

#[derive(Debug, Default)]
pub struct DisabledPlayerPort;

#[async_trait]
impl PlayerPort for DisabledPlayerPort {
    async fn list(&self, _query: PlayerDirectoryQuery) -> Result<PlayerDirectoryPage, DomainError> {
        Err(DomainError::DependencyUnavailable(
            "player directory adapter".to_owned(),
        ))
    }

    async fn get(&self, _steam_id: String) -> Result<PlayerProfile, DomainError> {
        Err(DomainError::DependencyUnavailable(
            "player directory adapter".to_owned(),
        ))
    }

    async fn matches(
        &self,
        _steam_id: String,
        _query: PlayerMatchQuery,
    ) -> Result<PlayerMatchPage, DomainError> {
        Err(DomainError::DependencyUnavailable(
            "player directory adapter".to_owned(),
        ))
    }

    async fn maps(
        &self,
        _steam_id: String,
        _query: PlayerMapQuery,
    ) -> Result<PlayerMapPage, DomainError> {
        Err(DomainError::DependencyUnavailable(
            "player directory adapter".to_owned(),
        ))
    }

    async fn heatmap(
        &self,
        _steam_id: String,
        _query: PlayerHeatmapQuery,
    ) -> Result<PlayerHeatmap, DomainError> {
        Err(DomainError::DependencyUnavailable(
            "player heatmap adapter".to_owned(),
        ))
    }

    async fn compare(
        &self,
        _query: PlayerComparisonQuery,
    ) -> Result<PlayerComparison, DomainError> {
        Err(DomainError::DependencyUnavailable(
            "player directory adapter".to_owned(),
        ))
    }

    async fn avatar(&self, _steam_id: String) -> Result<PlayerAvatar, DomainError> {
        Err(DomainError::DependencyUnavailable(
            "Steam avatar adapter".to_owned(),
        ))
    }

    async fn avatar_cache_status(&self) -> Result<AvatarCacheStatus, DomainError> {
        Err(DomainError::DependencyUnavailable(
            "avatar cache adapter".to_owned(),
        ))
    }

    async fn clear_avatar_cache(&self) -> Result<AvatarCacheCleanup, DomainError> {
        Err(DomainError::DependencyUnavailable(
            "avatar cache adapter".to_owned(),
        ))
    }
}
