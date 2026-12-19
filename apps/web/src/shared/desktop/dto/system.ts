/* ── service health, storage, setup ───────────────────────────────────────── */

export type { StorageStatusResponse as StorageStatus } from '../generated/StorageStatusResponse';
export type { DependencyKind } from '../generated/DependencyKind';
export type { DependencyState } from '../generated/DependencyState';
export type { DependencyCheck } from '../generated/DependencyCheck';
export type { QuickCheckResponse } from '../generated/QuickCheckResponse';
export type { Page as Paginated } from '../generated/Page';

/* ── activity feed ────────────────────────────────────────────────────────── */

export type { ActivityKind } from '../generated/ActivityKind';
export type { ActivityStatus } from '../generated/ActivityStatus';
export type { ActivityAction } from '../generated/ActivityAction';
export type { ActivityStateFilter } from '../generated/ActivityStateFilter';
export type { ActivityItem } from '../generated/ActivityItem';
export type { JobFailureCode } from '../generated/JobFailureCode';
export type { ActivityFeed } from '../generated/ActivityFeed';
export type { ActivityQuery } from '../generated/ActivityQuery';

/* ── runtime state and demo playback ──────────────────────────────────────── */

export type { RuntimeStateResponse as RuntimeState } from '../generated/RuntimeStateResponse';
export type { DiagnosticExport } from '../generated/DiagnosticExport';
export type { DemoPlaybackRequest as DemoPlaybackOptions } from '../generated/DemoPlaybackRequest';
export type { DemoPlaybackLaunch } from '../generated/DemoPlaybackLaunch';
export type { DemoPlaybackStop } from '../generated/DemoPlaybackStop';

/* ── configuration & HLAE status ──────────────────────────────────────────── */

export type { SteamConfig } from '../generated/SteamConfig';
export type { LlmConfig } from '../generated/LlmConfig';
export type { LlmParameterStyle } from '../generated/LlmParameterStyle';
export type { ConfigDto as AppConfig } from '../generated/ConfigDto';
export type { LlmTestResult } from '../generated/LlmTestResult';
export type { ManagedHlaeStatusDto as HlaeStatus } from '../generated/ManagedHlaeStatusDto';

/* ── Steam match history ──────────────────────────────────────────────────── */

export type { SteamMatchRecord as MatchHistoryItem } from '../generated/SteamMatchRecord';
export type { MatchDownloadJob } from '../generated/MatchDownloadJob';
export type { MatchHistorySyncResult } from '../generated/MatchHistorySyncResult';

/* ── Agent chat & sessions ────────────────────────────────────────────────── */

export type { DesktopAgentStatus as AgentStatus } from '../generated/DesktopAgentStatus';
export type { AgentToolCall } from '../generated/AgentToolCall';
export type { AgentToolCallStatus } from '../generated/AgentToolCallStatus';
export type { DesktopAgentToolCallStarted as AgentToolCallStarted } from '../generated/DesktopAgentToolCallStarted';
export type { DesktopAgentChatInput as AgentChatInput } from '../generated/DesktopAgentChatInput';
export type { DesktopAgentEvent as AgentEvent } from '../generated/DesktopAgentEvent';
export type { DesktopAgentChatResult as AgentChatResult } from '../generated/DesktopAgentChatResult';
export type { AgentToolDecisionKind } from '../generated/AgentToolDecisionKind';
export type { AgentSessionEntry } from '../generated/AgentSessionEntry';
export type { AgentSessionEntryDraft } from '../generated/AgentSessionEntryDraft';
export type { AgentSession } from '../generated/AgentSession';
export type { AgentSessionSummary } from '../generated/AgentSessionSummary';
export type { AgentSessionPage } from '../generated/AgentSessionPage';
export type { AgentSessionQuery } from '../generated/AgentSessionQuery';
export type { AgentSessionPurge } from '../generated/AgentSessionPurge';

export type { JsonValue } from '../generated/serde_json/JsonValue';
