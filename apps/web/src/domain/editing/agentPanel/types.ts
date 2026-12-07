import type {
  AgentSession,
  AgentSessionEntry,
  AgentToolCallStatus,
  JsonValue,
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

export interface ExternalExecutionConfirmation {
  readonly action: 'recording' | 'export';
  readonly projectId: string;
  readonly baseRevision: number;
  readonly clipIds: string[];
}

export type ToolDecisionEntry = Extract<AgentSessionEntry, { readonly kind: 'tool_decision' }>;

export interface AgentPanelProps {
  readonly draftMessage: string;
  readonly onDraftChange: (message: string) => void;
  readonly showHeader?: boolean;
  readonly session: AgentSession | null;
  readonly chat: ProjectAgentConversation;
  readonly creatingSession: boolean;
  readonly selectedClipId: string | null;
  readonly onSend: (message: string, selectedClipId: string | null) => Promise<void>;
  readonly changeGroups: readonly ProjectChangeGroup[];
  readonly readOnly: boolean;
  readonly agentReady: boolean;
  readonly agentStatusPending: boolean;
  readonly deliveryReady: boolean;
  readonly deliveryGatePending: boolean;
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
  readonly onConfirmRecording: (toolCallId: string, confirmation: ExternalExecutionConfirmation) => Promise<void>;
  readonly onConfirmExport: (toolCallId: string, confirmation: ExternalExecutionConfirmation) => Promise<void>;
  readonly onRejectConfirmation: (toolCallId: string) => Promise<void>;
  readonly onAcceptDelivery: (changeGroupId: string) => Promise<void>;
  readonly onReturnDelivery: (
    changeGroupId: string,
    feedback: string,
    selectedClipId: string | null,
  ) => Promise<void>;
  readonly onDirectEdit: (changeGroupId: string, selectedClipId: string | null) => void | Promise<void>;
}
