//! `SQLite` persistence with serialized access and one current schema.

mod error;
mod repository;
mod schema;

pub use error::{Result, StorageError};
pub use repository::{
    ActivityKind, ActivityPage, ActivityQuery, ActivitySource, ActivityState, ActivitySummary,
    AnalysisReplaySource, AnalysisRunClaim, ContentAddressedDemoPut, DemoCatalogIdentity,
    DemoContentIdentity, DemoContentRecovery, ExportJobRecord, LineupDirectoryItem,
    LineupDirectoryPage, LineupDirectoryQuery, LineupMapItem, LineupMapPage, MatchDownloadClaim,
    MediaAssetUpdate, MediaProxyCleanupPlan, PlayerAggregateStats, PlayerComparisonProjection,
    PlayerDirectoryProjection, PlayerDirectoryQuery, PlayerDirectorySort, PlayerHeatmapKind,
    PlayerHeatmapProjection, PlayerHeatmapQuery, PlayerMapItem, PlayerMapPage, PlayerMapQuery,
    PlayerMatch, PlayerMatchPage, PlayerMatchQuery, PlayerProjectionCoverage, PlayerSortDirection,
    ProjectedPlayer, ProjectedPlayerHeatPoint, Storage,
};
