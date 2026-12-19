import type {
  AgentSession,
  AgentSessionEntry,
  AgentSessionSummary,
  AgentToolCallStatus,
  JsonValue,
  OutputKind,
  ProjectChangeGroup,
} from '../../../shared/desktop/dto';
import type { ActivityItem } from '../../../shared/desktop/viewModels';

export interface ProjectAgentToolActivity {
  readonly id: string;
  readonly name: string;
  readonly input: JsonValue;
  readonly output: JsonValue | null;
  readonly status: AgentToolCallStatus | 'running';
}

export interface ProjectAgentConversation {
  readonly streaming: boolean;
  readonly draft: string;
  readonly error: string | null;
  readonly activity?: readonly ProjectAgentToolActivity[] | undefined;
  readonly cancel: () => void;
}

export type ExternalActionKind =
  | 'delete_project'
  | 'delete_demo'
  | 'delete_output'
  | 'delete_media_asset'
  | 'launch_cs2_playback'
  | 'stop_cs2_playback'
  | 'rewrite_demo_cosmetics';

export interface ProjectExecutionConfirmation {
  readonly action: 'recording' | 'export';
  readonly projectId: string;
  readonly baseRevision: number;
  readonly clipIds: string[];
  readonly summary?: string | undefined;
  readonly encoder?: string | undefined;
  readonly quality?: number | undefined;
  readonly rangeStartSeconds?: number | undefined;
  readonly rangeEndSeconds?: number | undefined;
  readonly recordAndExport?: boolean | undefined;
}

export interface AppExternalExecutionConfirmation {
  readonly action: ExternalActionKind;
  readonly summary: string;
  readonly projectId?: string | null | undefined;
  readonly baseRevision?: number | null | undefined;
  readonly demoId?: string | undefined;
  readonly assetId?: string | undefined;
  readonly outputKind?: OutputKind | undefined;
  readonly outputId?: string | undefined;
  readonly round?: number | undefined;
  readonly startTick?: number | undefined;
  readonly playerId?: string | undefined;
  readonly cosmeticPlanId?: string | undefined;
}

export type ExternalExecutionConfirmation =
  | ProjectExecutionConfirmation
  | AppExternalExecutionConfirmation;

export interface AgentCursorSummary {
  readonly projectId: string | null;
  readonly trackId: string | null;
  readonly clipId: string | null;
  readonly timeSeconds: number | null;
  readonly label: string;
}

export type ToolDecisionEntry = Extract<AgentSessionEntry, { readonly kind: 'tool_decision' }>;

export interface AgentPanelProps {
  readonly draftMessage: string;
  readonly onDraftChange: (message: string) => void;
  readonly showHeader?: boolean;
  readonly session: AgentSession | null;
  readonly sessions?: readonly AgentSessionSummary[] | undefined;
  readonly onSelectSession?: ((sessionId: string) => void) | undefined;
  readonly chat: ProjectAgentConversation;
  readonly creatingSession: boolean;
  readonly selectedClipId: string | null;
  readonly onSend: (message: string, selectedClipId: string | null) => Promise<void>;
  readonly changeGroups: readonly ProjectChangeGroup[];
  readonly agentReady: boolean;
  readonly agentStatusPending: boolean;
  readonly deliveryReady: boolean;
  readonly deliveryGatePending: boolean;
  readonly canRecordAndExport?: boolean | undefined;
  readonly externalExecutions: readonly ActivityItem[];
  readonly executionActionPending: boolean;
  readonly onCancelExecution: (execution: ActivityItem) => void | Promise<unknown>;
  readonly onRetryExecution?: ((execution: ActivityItem) => void) | undefined;
  readonly retryExecutionDisabled?: ((execution: ActivityItem) => boolean) | undefined;
  readonly onOpenOutputs: () => void;
  readonly onOpenAgentSettings: () => void;
  readonly onOpenExternalUrl: (url: string) => Promise<boolean>;
  readonly confirming: boolean;
  readonly projectId: string;
  readonly projectRevision: number;
  readonly canRevertReview?: boolean | undefined;
  readonly onRevertReview?: (() => void) | undefined;
  readonly onNewSession?: (() => void) | undefined;
  readonly agentCursor?: AgentCursorSummary | null | undefined;
  readonly followAgent?: boolean | undefined;
  readonly onToggleFollowAgent?: (() => void) | undefined;
  readonly crossLensChangeNotice?: boolean | undefined;
  readonly onSwitchToProLens?: (() => void) | undefined;
  readonly onConfirmRecording: (toolCallId: string, confirmation: ProjectExecutionConfirmation) => Promise<void>;
  readonly onConfirmExport: (toolCallId: string, confirmation: ProjectExecutionConfirmation) => Promise<void>;
  readonly onConfirmExternalExecution?: ((toolCallId: string, confirmation: AppExternalExecutionConfirmation) => Promise<void>) | undefined;
  readonly onRejectConfirmation: (toolCallId: string) => Promise<void>;
}
