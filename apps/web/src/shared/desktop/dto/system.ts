/* ── service health, storage, setup ───────────────────────────────────────── */

export type { StorageStatusResponse as StorageStatus } from '../generated/StorageStatusResponse';
export type { DetectedPathsResponse as DetectedPaths } from '../generated/DetectedPathsResponse';

/**
 * The quick-check pair.
 *
 * Both were hand-written unions until `routes/system.rs` grew real enums for
 * them; the guesses were `'game'` for the kind (right) and four states where
 * the probe only ever produces two (wrong — see the generated TSDoc).
 */
export type { DependencyKind } from '../generated/DependencyKind';
export type { DependencyState } from '../generated/DependencyState';
export type { DependencyCheck } from '../generated/DependencyCheck';
export type { QuickCheckResponse } from '../generated/QuickCheckResponse';

/** The generic page envelope every paginated route flattens into its response. */
export type { Page as Paginated } from '../generated/Page';

/* ── activity feed ────────────────────────────────────────────────────────── */

/**
 * The activity discriminators.
 *
 * These were the client's own unions over fields Rust typed as `&'static str`,
 * with a note that the server did not guarantee them. It does now: they are
 * serde enums in `crates/application/src/routes/activity.rs`, generated like
 * the query-side filters beside them.
 *
 * `ActivityStatus` is a superset of the three pipelines' own status enums —
 * `JobStatus` plus the transfer states — flattened for one feed.
 */
export type { ActivityKind } from '../generated/ActivityKind';
export type { ActivityStatus } from '../generated/ActivityStatus';
export type { ActivityAction } from '../generated/ActivityAction';
export type { ActivityUnit } from '../generated/ActivityUnit';

export type { ActivityKindFilter } from '../generated/ActivityKindFilter';
export type { ActivityStateFilter } from '../generated/ActivityStateFilter';
export type { ActivityItem } from '../generated/ActivityItem';
export type { ActivityFailure } from '../generated/ActivityFailure';
export type { JobFailureCode } from '../generated/JobFailureCode';
export type { ActivitySummary } from '../generated/ActivitySummary';
export type { ActivityFeed } from '../generated/ActivityFeed';
export type { ActivityQuery } from '../generated/ActivityQuery';

/* ── runtime state and demo playback ──────────────────────────────────────── */

export type { RuntimeStateResponse as RuntimeState } from '../generated/RuntimeStateResponse';
export type { DemoPlaybackRequest as DemoPlaybackOptions } from '../generated/DemoPlaybackRequest';

export type { DemoPlaybackStatus } from '../generated/DemoPlaybackStatus';
export type { DemoPlaybackPreflight } from '../generated/DemoPlaybackPreflight';
export type { DemoPlaybackLaunch } from '../generated/DemoPlaybackLaunch';
export type { DemoPlaybackStop } from '../generated/DemoPlaybackStop';

/* ── configuration ────────────────────────────────────────────────────────── */

export type { SteamConfig } from '../generated/SteamConfig';
export type { LlmConfig } from '../generated/LlmConfig';
export type { LlmParameterStyle } from '../generated/LlmParameterStyle';
export type { RecordingDefaults } from '../generated/RecordingDefaults';
export type { ConfigDto as AppConfig } from '../generated/ConfigDto';

/** `/api/llm/test`. */
export type { LlmTestResult } from '../generated/LlmTestResult';
export type { LlmCapabilities } from '../generated/LlmCapabilities';
export type { LlmProtocol } from '../generated/LlmProtocol';

/* ── HLAE integration status ──────────────────────────────────────────────── */

/**
 * `/api/hlae/status`.
 *
 * This is application's `ManagedHlaeStatusDto`, which re-nests the three
 * safety booleans under `safety_boundary`. Domain's own `HlaeStatus` — the one
 * `HlaeProposalPreview.installation_status` carries — keeps those three flat
 * at the top level and is re-exported below as `HlaeInstallationStatus`. Two
 * different shapes; do not read `safety_boundary` off the flat one.
 */
export type { ManagedHlaeStatusDto as HlaeStatus } from '../generated/ManagedHlaeStatusDto';
export type { HlaeSafetyBoundaryDto } from '../generated/HlaeSafetyBoundaryDto';
export type { ManagedHlaeReleaseStatus } from '../generated/ManagedHlaeReleaseStatus';

/** Domain's flat installation status, as embedded in an HLAE proposal preview. */
export type { HlaeStatus as HlaeInstallationStatus } from '../generated/HlaeStatus';

/* ── Steam match history ──────────────────────────────────────────────────── */

export type { MatchHistoryResult } from '../generated/MatchHistoryResult';
export type { MatchDemoStatus } from '../generated/MatchDemoStatus';
export type { SteamMatchRecord as MatchHistoryItem } from '../generated/SteamMatchRecord';
export type { MatchDownloadStatus } from '../generated/MatchDownloadStatus';
export type { MatchDownloadJob } from '../generated/MatchDownloadJob';

/** The share-code sync summary. */
export type { MatchHistorySyncResult } from '../generated/MatchHistorySyncResult';

/**
 * The crash-recovery marker.
 *
 * Note that `crates/platform-windows/src/backup.rs` has a `RecoveryStatus` of
 * its own with a different shape and no `Serialize`; this is not it.
 */
export type { RecoveryStatus } from '../generated/RecoveryStatus';

/* ── errors ───────────────────────────────────────────────────────────────── */

/**
 * The error envelope every route answers with.
 *
 * All three fields are always present and `detail` is a plain string or null.
 * `ApiProblem` is the historical name for it.
 */
export type { ErrorBody } from '../generated/ErrorBody';
export type { ErrorBody as ApiProblem } from '../generated/ErrorBody';

/* ── the streaming Agent chat command ─────────────────────────────────────── */

export type { DesktopAgentStatus as AgentStatus } from '../generated/DesktopAgentStatus';
export type { AgentToolCall } from '../generated/AgentToolCall';
export type { AgentToolCallStatus } from '../generated/AgentToolCallStatus';
export type { DesktopAgentToolCallStarted as AgentToolCallStarted } from '../generated/DesktopAgentToolCallStarted';
export type { DesktopAgentChatInput as AgentChatInput } from '../generated/DesktopAgentChatInput';
export type { DesktopAgentWorkspaceContext as AgentWorkspaceContext } from '../generated/DesktopAgentWorkspaceContext';
export type { DesktopAgentEvent as AgentEvent } from '../generated/DesktopAgentEvent';
export type { DesktopAgentChatResult as AgentChatResult } from '../generated/DesktopAgentChatResult';
export type { DesktopAgentCommandError as AgentCommandError } from '../generated/DesktopAgentCommandError';

/* ── the Agent session layer (spec §4.6) ──────────────────────────────────── */

export type { AgentTurnStatus } from '../generated/AgentTurnStatus';
export type { AgentTurnMetadata } from '../generated/AgentTurnMetadata';
export type { AgentToolDecisionKind } from '../generated/AgentToolDecisionKind';

export type { AgentSessionEntry } from '../generated/AgentSessionEntry';
export type { AgentSessionEntryDraft } from '../generated/AgentSessionEntryDraft';
export type { AgentSession } from '../generated/AgentSession';
export type { AgentSessionSummary } from '../generated/AgentSessionSummary';
export type { AgentSessionPage } from '../generated/AgentSessionPage';
export type { AgentSessionQuery } from '../generated/AgentSessionQuery';

export type { AgentSessionRetention } from '../generated/AgentSessionRetention';
export type { AgentWorkspaceSettings } from '../generated/AgentWorkspaceSettings';
export type { CommentaryTone } from '../generated/CommentaryTone';
export type { AgentSessionStorageStats } from '../generated/AgentSessionStorageStats';
export type { AgentSessionExport } from '../generated/AgentSessionExport';
export type { AgentSessionPurge } from '../generated/AgentSessionPurge';

/* ── the raw JSON value ───────────────────────────────────────────────────── */

/** What ts-rs emits for `serde_json::Value`. Strictly narrower than `unknown`. */
export type { JsonValue } from '../generated/serde_json/JsonValue';
