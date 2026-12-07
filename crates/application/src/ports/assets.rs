use std::collections::BTreeMap;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;
use vibe_cs_domain::DomainError;

#[derive(Debug, Clone, PartialEq)]
pub struct RadarTransformData {
    pub position_x: f64,
    pub position_y: f64,
    pub scale: f64,
    pub rotate: bool,
    pub zoom: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RadarImageData {
    pub bytes: Vec<u8>,
    pub content_type: String,
    pub browser_displayable: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RadarOverviewData {
    pub map_name: String,
    pub transform: Option<RadarTransformData>,
    pub image: Option<RadarImageData>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq, Eq, TS)]
#[ts(export)]
pub struct MapGeometryCacheSummary {
    pub files: u32,
    pub bytes: u64,
}

#[async_trait]
pub trait SourceAssetPort: Send + Sync + std::fmt::Debug {
    async fn radar_overview(&self, map_name: String) -> Result<RadarOverviewData, DomainError>;
    /// The game's own HUD icons as SVG text, keyed `group/name`.
    async fn hud_icons(&self) -> Result<BTreeMap<String, String>, DomainError>;
    /// Cached collision geometry files (`.vmap`) used by camera planning.
    async fn map_geometry_cache(&self) -> Result<MapGeometryCacheSummary, DomainError>;
    async fn clear_map_geometry_cache(&self) -> Result<(), DomainError>;
}

#[derive(Debug, Default)]
pub struct DisabledSourceAssetPort;

#[async_trait]
impl SourceAssetPort for DisabledSourceAssetPort {
    async fn radar_overview(&self, _map_name: String) -> Result<RadarOverviewData, DomainError> {
        Err(DomainError::DependencyUnavailable(
            "local game asset store".to_owned(),
        ))
    }

    async fn hud_icons(&self) -> Result<BTreeMap<String, String>, DomainError> {
        Err(DomainError::DependencyUnavailable(
            "local game asset store".to_owned(),
        ))
    }

    async fn map_geometry_cache(&self) -> Result<MapGeometryCacheSummary, DomainError> {
        Err(DomainError::DependencyUnavailable(
            "local map geometry".to_owned(),
        ))
    }
    async fn clear_map_geometry_cache(&self) -> Result<(), DomainError> {
        Err(DomainError::DependencyUnavailable(
            "local map geometry".to_owned(),
        ))
    }
}

#[async_trait]
pub trait IntegrationPort: Send + Sync + std::fmt::Debug {
    async fn request(&self, capability: &str, request: Value) -> Result<Value, DomainError>;
}

#[derive(Debug, Default)]
pub struct DisabledIntegrationPort;

#[async_trait]
impl IntegrationPort for DisabledIntegrationPort {
    async fn request(&self, capability: &str, _request: Value) -> Result<Value, DomainError> {
        Err(DomainError::DependencyUnavailable(capability.to_owned()))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, TS)]
#[ts(export)]
pub struct DemoWatchRootStatus {
    pub path: String,
    pub state: String,
    pub message: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq, TS)]
#[ts(export)]
pub struct DemoWatchStatus {
    pub running: bool,
    pub roots: Vec<DemoWatchRootStatus>,
    pub last_scan_at: Option<DateTime<Utc>>,
    pub last_event_at: Option<DateTime<Utc>>,
    pub last_error: Option<String>,
    pub imported: u64,
    pub updated: u64,
    pub missing: u64,
}

#[async_trait]
pub trait DemoWatchPort: Send + Sync + std::fmt::Debug {
    async fn reconfigure(&self, paths: Vec<String>) -> Result<DemoWatchStatus, DomainError>;
    async fn rescan(&self) -> Result<DemoWatchStatus, DomainError>;
    async fn status(&self) -> DemoWatchStatus;
}

#[derive(Debug, Default)]
pub struct DisabledDemoWatchPort;

#[async_trait]
impl DemoWatchPort for DisabledDemoWatchPort {
    async fn reconfigure(&self, paths: Vec<String>) -> Result<DemoWatchStatus, DomainError> {
        Ok(DemoWatchStatus {
            roots: paths
                .into_iter()
                .map(|path| DemoWatchRootStatus {
                    path,
                    state: "disabled".to_owned(),
                    message: Some("directory watcher is not available in this host".to_owned()),
                })
                .collect(),
            ..DemoWatchStatus::default()
        })
    }

    async fn rescan(&self) -> Result<DemoWatchStatus, DomainError> {
        Ok(DemoWatchStatus::default())
    }

    async fn status(&self) -> DemoWatchStatus {
        DemoWatchStatus::default()
    }
}
