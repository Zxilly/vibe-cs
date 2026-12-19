//! In-process application command dispatcher used by the Tauri desktop host.

mod analysis_tasks;
mod camera;
mod error;
mod extract;
mod player;
mod ports;
mod project_delivery;
mod recording_materialization;
mod replay_binary;
mod routes;
mod state;

pub(crate) use extract::{ApiJson, ApiQuery};

use axum::Router;

pub use camera::*;
pub use error::{ApiError, ApiResult, sanitize_verbatim_paths};
pub use player::*;
pub use ports::{
    AnalysisCancellation, AnalysisCancellationSource, AnalysisPort, AnalysisProgressReporter,
    CosmeticCatalogDto, CosmeticCatalogItemDto, CosmeticImageOutput, CosmeticPaintKitDto,
    CosmeticRewriteOutput, CosmeticsPort, DemoPlaybackLaunch, DemoPlaybackLaunchRequest,
    DemoPlaybackStop, DemoWatchPort, DemoWatchRootStatus, DemoWatchStatus, DisabledAnalysisPort,
    DisabledCosmeticsPort, DisabledDemoWatchPort, DisabledExportPort, DisabledIntegrationPort,
    DisabledMediaPort, DisabledRecordingPort, DisabledReviewPort, DisabledSourceAssetPort,
    ExportPort, IntegrationPort, LlmCapabilities, LlmProtocol, LlmReviewRequest, LlmReviewResult,
    LlmTestResult, MapGeometryCacheSummary, MatchHistorySyncResult, MediaPort, MediaProxyRequest,
    ProbedMediaMetadata, RadarImageData, RadarOverviewData, RadarTransformData, RecordingPort,
    ReplayCacheCleanup, ReplayCacheMetadata, ReplayCacheState, ReplayCacheStatus, ReplayPayload,
    ReviewPort, ReviewScope, ReviewTone, SourceAssetPort,
};
pub use project_delivery::{
    PreparedProjectRender, ProjectDelivery, ProjectRenderOptions, ProjectRenderSource,
};
pub use replay_binary::{REPLAY_WIRE_HEADER, encode_replay_binary};
pub use routes::demo_file_matches_catalog;
pub use state::AppState;
pub use vibe_cs_domain::{ReplayFidelityMetadata, ReplayFidelityMode};

/// Builds the private command dispatcher hosted inside the desktop process.
pub fn build_dispatcher(state: AppState) -> Router {
    routes::router()
        .fallback(routes::not_found)
        .with_state(state)
}

#[cfg(test)]
mod tests;
