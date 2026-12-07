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

pub(crate) use extract::{ApiJson, ApiMultipart, ApiQuery};

use axum::Router;

pub use camera::*;
pub use error::{ApiError, ApiResult, sanitize_verbatim_paths};
pub use player::*;
pub use ports::{
    AnalysisCancellation, AnalysisCancellationSource, AnalysisPort, AnalysisProgressReporter,
    CosmeticCatalogDto, CosmeticCatalogItemDto, CosmeticImageOutput, CosmeticPaintKitDto,
    CosmeticRewriteOutput, CosmeticsPort, DemoWatchPort, DemoWatchRootStatus, DemoWatchStatus,
    DisabledAnalysisPort, DisabledCosmeticsPort, DisabledDemoWatchPort, DisabledExportPort,
    DisabledIntegrationPort, DisabledMediaPort, DisabledRecordingPort, DisabledReviewPort,
    DisabledSourceAssetPort, ExportPort, IntegrationPort, LlmReviewRequest, LlmReviewResult,
    MapGeometryCacheSummary, MediaPort, MediaProxyRequest, ProbedMediaMetadata, RadarImageData,
    RadarOverviewData, RadarTransformData, RecordingPort, ReplayCacheCleanup, ReplayCacheMetadata,
    ReplayCacheState, ReplayCacheStatus, ReplayPayload, ReviewPort, ReviewScope, ReviewTone,
    SourceAssetPort,
};
pub use project_delivery::{
    PreparedProjectRender, ProjectDelivery, ProjectRenderOptions, ProjectRenderSource,
};
pub use replay_binary::{REPLAY_WIRE_HEADER, encode_replay_binary};
pub use state::{AppState, ChangedEvent, EventHub};
pub use vibe_cs_domain::{ReplayFidelityMetadata, ReplayFidelityMode};

/// Builds the private command dispatcher hosted inside the desktop process.
pub fn build_dispatcher(state: AppState) -> Router {
    routes::router()
        .fallback(routes::not_found)
        .with_state(state)
}

/// Builds the loopback-only receiver required by the CS2 GSI protocol.
///
/// This router intentionally exposes only the authenticated GSI ingestion route. Product and UI
/// commands remain available exclusively through Tauri IPC.
pub fn build_gsi_receiver(state: AppState) -> Router {
    routes::gsi_router()
        .fallback(routes::not_found)
        .with_state(state)
}

#[cfg(test)]
mod tests;
