/* ── the demo library ─────────────────────────────────────────────────────── */

/**
 * The demo lifecycle. Both names are the same generated enum: `DemoStatus` is
 * what Rust calls it, `DemoLifecycleStatus` is what most of this application
 * calls it.
 */
export type { DemoStatus } from '../generated/DemoStatus';
export type { DemoStatus as DemoLifecycleStatus } from '../generated/DemoStatus';

/**
 * The `/api/demos` list row.
 *
 * Two Rust types wear this name. This one is application's `DemoSummaryDto`,
 * which renames `player_names` to `players`; domain's own `DemoRecord` is the
 * export/cosmetic-rewrite shape and is re-exported below as
 * `DemoCatalogRecord`. They are not interchangeable.
 */
export type { DemoSummaryDto as DemoRecord } from '../generated/DemoSummaryDto';

/**
 * Domain's catalog record — the shape `CosmeticRewriteResponse.demo` carries
 * and the demo-export endpoint returns. Its player list is `player_names`.
 */
export type { DemoRecord as DemoCatalogRecord } from '../generated/DemoRecord';

export type { DemoSort } from '../generated/DemoSort';
export type { DemoQuery } from '../generated/DemoQuery';
export type { DemoPatch as DemoUpdate } from '../generated/DemoPatch';
export type { DemoMatchSource } from '../generated/DemoMatchSource';
export type { ScanRequest } from '../generated/ScanRequest';
export type { ScanResult } from '../generated/ScanResult';
export type { DemoWatchRootStatus } from '../generated/DemoWatchRootStatus';
export type { DemoWatchStatus } from '../generated/DemoWatchStatus';

/* ── review metadata: tags, comments ──────────────────────────────────────── */

export type { ReviewTag } from '../generated/ReviewTag';
export type { ReviewTag as DemoTag } from '../generated/ReviewTag';
export type { ReviewTagCreate } from '../generated/ReviewTagCreate';
export type { ReviewTagCreate as DemoTagCreate } from '../generated/ReviewTagCreate';
export type { ReviewMetadataUpdate } from '../generated/ReviewMetadataUpdate';
export type { DemoMetadata } from '../generated/DemoMetadata';
export type { DemoMetadataUpdate } from '../generated/DemoMetadataUpdate';
export type { DemoMetadataBatchUpdate } from '../generated/DemoMetadataBatchUpdate';
export type { PlayerReviewMetadata } from '../generated/PlayerReviewMetadata';
export type { RoundReviewMetadata } from '../generated/RoundReviewMetadata';

/* ── cosmetics ────────────────────────────────────────────────────────────── */

export type { CosmeticField } from '../generated/CosmeticField';
export type { CosmeticField as CosmeticFieldName } from '../generated/CosmeticField';
export type { MatchBasis } from '../generated/MatchBasis';
export type { StablePlayerIdentity } from '../generated/StablePlayerIdentity';
export type { CosmeticInspectionItem } from '../generated/CosmeticInspectionItem';
export type { CosmeticInspectionReport } from '../generated/CosmeticInspectionReport';
export type { CosmeticValues } from '../generated/CosmeticValues';
export type { CosmeticTarget } from '../generated/CosmeticTarget';
export type { CosmeticPatch } from '../generated/CosmeticPatch';

/**
 * The rewrite request body.
 *
 * `confirm_new_file` is `boolean` here and not the literal `true` the mirror
 * used to assert: the constraint is real but it lives in the Rust validator,
 * which rejects `false`, and no TypeScript type can be generated from a
 * runtime check.
 */
export type { CosmeticRewriteBody as CosmeticRewriteRequest } from '../generated/CosmeticRewriteBody';

export type { RewriteReport as CosmeticRewriteReport } from '../generated/RewriteReport';
export type { BackendReport } from '../generated/BackendReport';
export type { PatchRewriteReport } from '../generated/PatchRewriteReport';
export type { FieldHit } from '../generated/FieldHit';
export type { CosmeticRewriteResponse } from '../generated/CosmeticRewriteResponse';
export type { CosmeticCatalogItemDto as CosmeticCatalogItem } from '../generated/CosmeticCatalogItemDto';
export type { CosmeticPaintKitDto as CosmeticPaintKit } from '../generated/CosmeticPaintKitDto';
export type { CosmeticCatalogDto as CosmeticCatalog } from '../generated/CosmeticCatalogDto';

/**
 * A saved cosmetic plan.
 *
 * `patches` is `JsonValue` and not `CosmeticPatch[]`: storage keeps the
 * document as `serde_json::Value`, so the *mirror* was more precise than the
 * server. Narrow it with `CosmeticPatch[]` at the point of use until the Rust
 * field is tightened.
 */
export type { CosmeticPlan } from '../generated/CosmeticPlan';

/* ── match analysis ───────────────────────────────────────────────────────── */

export type { PlayerStats } from '../generated/PlayerStats';
export type { TeamSummary } from '../generated/TeamSummary';
export type { EventKind } from '../generated/EventKind';
export type { TimelineEvent } from '../generated/TimelineEvent';
export type { RoundSummary as AnalysisRoundRecord } from '../generated/RoundSummary';
export type { HighlightKind } from '../generated/HighlightKind';
export type { Highlight as AnalysisHighlightRecord } from '../generated/Highlight';
export type { InsightCapability as InsightCapabilityRecord } from '../generated/InsightCapability';
export type { CountedItem as CountedItemRecord } from '../generated/CountedItem';
export type { TeamPurchaseInsight as TeamPurchaseInsightRecord } from '../generated/TeamPurchaseInsight';
export type { RoundEconomyInsight as RoundEconomyInsightRecord } from '../generated/RoundEconomyInsight';
export type { PlayerUtilityInsight as PlayerUtilityInsightRecord } from '../generated/PlayerUtilityInsight';
export type { PlayerMatchupInsight as PlayerMatchupInsightRecord } from '../generated/PlayerMatchupInsight';
export type { AnalysisInsightAvailability } from '../generated/AnalysisInsightAvailability';
export type { AnalysisInsights as AnalysisInsightsRecord } from '../generated/AnalysisInsights';
export type { MatchAnalysis as MatchAnalysisRecord } from '../generated/MatchAnalysis';

export type { AnalysisRunStatus } from '../generated/AnalysisRunStatus';
export type { AnalysisRunStage } from '../generated/AnalysisRunStage';
export type { AnalysisRunEventCode } from '../generated/AnalysisRunEventCode';
export type { AnalysisRun } from '../generated/AnalysisRun';
export type { AnalysisRunEvent } from '../generated/AnalysisRunEvent';
export type { AnalysisRunDetail } from '../generated/AnalysisRunDetail';

export type { ReviewScope as LlmReviewScope } from '../generated/ReviewScope';
export type { ReviewTone as LlmReviewTone } from '../generated/ReviewTone';
export type { LlmReviewRequest } from '../generated/LlmReviewRequest';
export type { LlmReviewResult } from '../generated/LlmReviewResult';

/* ── replay, heat points, radar ───────────────────────────────────────────── */

export type { ReplayInputState } from '../generated/ReplayInputState';
export type { ReplayPaint } from '../generated/ReplayPaint';
export type { ReplaySide } from '../generated/ReplaySide';
export type { ReplayPlayer as ReplayPlayerRecord } from '../generated/ReplayPlayer';
export type { ReplaySmokeKeyframe } from '../generated/ReplaySmokeKeyframe';
export type { ReplayProjectile as ReplayProjectileRecord } from '../generated/ReplayProjectile';
export type { ReplayBomb as ReplayBombRecord } from '../generated/ReplayBomb';
export type { ReplayFrame as ReplayFrameRecord } from '../generated/ReplayFrame';
export type { ReplayCacheState } from '../generated/ReplayCacheState';
export type { ReplayCacheMetadata } from '../generated/ReplayCacheMetadata';
export type { ReplayFidelityMode } from '../generated/ReplayFidelityMode';
export type { ReplayFidelityMetadata } from '../generated/ReplayFidelityMetadata';
export type { ReplayPayload } from '../generated/ReplayPayload';
export type { ReplayBulletTrace } from '../generated/ReplayBulletTrace';
export type { DemoTimelineEvents } from '../generated/DemoTimelineEvents';
export type { ReplayDeathEvent } from '../generated/ReplayDeathEvent';
export type { ReplayGrenadeKind } from '../generated/ReplayGrenadeKind';
export type { ReplayGrenadeThrowEvent } from '../generated/ReplayGrenadeThrowEvent';
export type { ReplayHurtEvent } from '../generated/ReplayHurtEvent';
export type { ReplayMotion } from '../generated/ReplayMotion';
export type { ReplayHeDetonation } from '../generated/ReplayHeDetonation';
export type { ReplayCacheStatus } from '../generated/ReplayCacheStatus';
export type { ReplayCacheCleanup } from '../generated/ReplayCacheCleanup';
export type { HeatPoint as HeatPointRecord } from '../generated/HeatPoint';

/**
 * The radar calibration for one map. `image_url` addresses this service's own
 * radar route, so the client never fetches a third-party image.
 */
export type { RadarMetadataResponse as RadarOverviewRecord } from '../generated/RadarMetadataResponse';
export type { RadarTransformResponse } from '../generated/RadarTransformResponse';
export type { MapGeometryCacheSummary } from '../generated/MapGeometryCacheSummary';

/* ── players and lineups ──────────────────────────────────────────────────── */

export type { SteamProfileState } from '../generated/SteamProfileState';
export type { PlayerSteamProfile } from '../generated/PlayerSteamProfile';
export type { PlayerAggregateStats } from '../generated/PlayerAggregateStats';
export type { PlayerDirectoryItem } from '../generated/PlayerDirectoryItem';
export type { PlayerMatch } from '../generated/PlayerMatch';
export type { PlayerProjectionCoverage } from '../generated/PlayerProjectionCoverage';
export type { PlayerDirectoryPage } from '../generated/PlayerDirectoryPage';
export type { PlayerMatchPage } from '../generated/PlayerMatchPage';
export type { PlayerMapItem } from '../generated/PlayerMapItem';
export type { PlayerMapPage } from '../generated/PlayerMapPage';
export type { PlayerHeatmapKind } from '../generated/PlayerHeatmapKind';
export type { PlayerHeatmapPoint } from '../generated/PlayerHeatmapPoint';
export type { PlayerHeatmap } from '../generated/PlayerHeatmap';
export type { PlayerComparison } from '../generated/PlayerComparison';
export type { PlayerProfile } from '../generated/PlayerProfile';
export type { AvatarCacheStatus } from '../generated/AvatarCacheStatus';
export type { AvatarCacheCleanup } from '../generated/AvatarCacheCleanup';

export type { LineupProjectionCoverage } from '../generated/LineupProjectionCoverage';
export type { LineupDirectoryItem } from '../generated/LineupDirectoryItem';
export type { LineupDirectoryPage } from '../generated/LineupDirectoryPage';

/**
 * One map a lineup played.
 *
 * `team_slot` was `string` here for as long as `crates/storage` declared the
 * column as one — the schema's `CHECK(team_slot IN ('A', 'B'))` closed the set
 * in SQLite and nowhere else, so an exhaustive client switch was unsound. It is
 * `TeamSlot` now and a switch over the two is sound.
 */
export type { TeamSlot } from '../generated/TeamSlot';
export type { LineupMapItem } from '../generated/LineupMapItem';
export type { LineupMapPage } from '../generated/LineupMapPage';
