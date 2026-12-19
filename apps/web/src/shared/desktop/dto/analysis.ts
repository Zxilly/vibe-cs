/* ── demo library ─────────────────────────────────────────────────────────── */

export type { DemoStatus as DemoLifecycleStatus } from '../generated/DemoStatus';
export type { DemoSummaryDto as DemoRecord } from '../generated/DemoSummaryDto';
export type { DemoSort } from '../generated/DemoSort';
export type { DemoQuery } from '../generated/DemoQuery';
export type { DemoPatch as DemoUpdate } from '../generated/DemoPatch';
export type { DemoMatchSource } from '../generated/DemoMatchSource';
export type { ScanResult } from '../generated/ScanResult';
export type { DemoWatchStatus } from '../generated/DemoWatchStatus';

/* ── review metadata & cosmetics ──────────────────────────────────────────── */

export type { ReviewTag } from '../generated/ReviewTag';
export type { ReviewTagCreate } from '../generated/ReviewTagCreate';
export type { ReviewMetadataUpdate } from '../generated/ReviewMetadataUpdate';
export type { DemoMetadata } from '../generated/DemoMetadata';
export type { DemoMetadataBatchUpdate } from '../generated/DemoMetadataBatchUpdate';
export type { RoundReviewMetadata } from '../generated/RoundReviewMetadata';

export type { CosmeticPatch } from '../generated/CosmeticPatch';
export type { CosmeticRewriteBody as CosmeticRewriteRequest } from '../generated/CosmeticRewriteBody';
export type { CosmeticRewriteResponse } from '../generated/CosmeticRewriteResponse';
export type { CosmeticPlan } from '../generated/CosmeticPlan';

/* ── match analysis ───────────────────────────────────────────────────────── */

export type { TeamSummary } from '../generated/TeamSummary';
export type { TimelineEvent } from '../generated/TimelineEvent';
export type { RoundSummary as AnalysisRoundRecord } from '../generated/RoundSummary';
export type { Highlight as AnalysisHighlightRecord } from '../generated/Highlight';
export type { InsightCapability as InsightCapabilityRecord } from '../generated/InsightCapability';
export type { CountedItem as CountedItemRecord } from '../generated/CountedItem';
export type { TeamPurchaseInsight as TeamPurchaseInsightRecord } from '../generated/TeamPurchaseInsight';
export type { RoundEconomyInsight as RoundEconomyInsightRecord } from '../generated/RoundEconomyInsight';
export type { PlayerUtilityInsight as PlayerUtilityInsightRecord } from '../generated/PlayerUtilityInsight';
export type { PlayerMatchupInsight as PlayerMatchupInsightRecord } from '../generated/PlayerMatchupInsight';
export type { AnalysisInsights as AnalysisInsightsRecord } from '../generated/AnalysisInsights';
export type { MatchAnalysis as MatchAnalysisRecord } from '../generated/MatchAnalysis';

export type { AnalysisRunStatus } from '../generated/AnalysisRunStatus';
export type { AnalysisRunEventCode } from '../generated/AnalysisRunEventCode';
export type { AnalysisRun } from '../generated/AnalysisRun';
export type { AnalysisRunEvent } from '../generated/AnalysisRunEvent';
export type { AnalysisRunDetail } from '../generated/AnalysisRunDetail';

export type { LlmReviewRequest } from '../generated/LlmReviewRequest';
export type { LlmReviewResult } from '../generated/LlmReviewResult';

/* ── replay, heat points, radar ───────────────────────────────────────────── */

export type { ReplayInputState } from '../generated/ReplayInputState';
export type { ReplayPaint } from '../generated/ReplayPaint';
export type { ReplaySide } from '../generated/ReplaySide';
export type { ReplayPlayer as ReplayPlayerRecord } from '../generated/ReplayPlayer';
export type { ReplayProjectile as ReplayProjectileRecord } from '../generated/ReplayProjectile';
export type { ReplayFrame as ReplayFrameRecord } from '../generated/ReplayFrame';
export type { ReplayCacheMetadata } from '../generated/ReplayCacheMetadata';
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
export type { HeatPoint as HeatPointRecord } from '../generated/HeatPoint';

export type { RadarMetadataResponse as RadarOverviewRecord } from '../generated/RadarMetadataResponse';
export type { RadarTransformResponse } from '../generated/RadarTransformResponse';
export type { MapGeometryCacheSummary } from '../generated/MapGeometryCacheSummary';

/* ── players ──────────────────────────────────────────────────────────────── */

export type { PlayerAggregateStats } from '../generated/PlayerAggregateStats';
export type { PlayerDirectoryItem } from '../generated/PlayerDirectoryItem';
export type { PlayerMatch } from '../generated/PlayerMatch';
export type { PlayerDirectoryPage } from '../generated/PlayerDirectoryPage';
export type { PlayerMatchPage } from '../generated/PlayerMatchPage';
export type { PlayerMapItem } from '../generated/PlayerMapItem';
export type { PlayerMapPage } from '../generated/PlayerMapPage';
export type { PlayerHeatmapPoint } from '../generated/PlayerHeatmapPoint';
export type { PlayerHeatmap } from '../generated/PlayerHeatmap';
export type { PlayerProfile } from '../generated/PlayerProfile';
