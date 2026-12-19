import type { ReactNode } from 'react';

import type { ActivityKind } from '../../shared/desktop/dto';

export type TaskStatus =
  | 'queued'
  | 'running'
  | 'cancelling'
  | 'succeeded'
  | 'failed'
  | 'cancelled';

export type TaskFailureReason =
  | 'disk-space'
  | 'game-unavailable'
  | 'dependency-failed'
  | 'source-missing'
  | 'timeout'
  | 'unknown';

export type TaskProgressUnit = 'percent' | 'stages' | 'clips' | 'bytes';

export interface TaskProgress {
  readonly completed: number;
  readonly total: number;
  readonly unit: TaskProgressUnit;
}

export interface TaskStagePosition {
  readonly id: string;
  readonly label: ReactNode;
  readonly index?: number | undefined;
  readonly count?: number | undefined;
}

export interface TaskRecoveryAction {
  readonly label: ReactNode;
  readonly onAction: () => void;
  readonly disabled?: boolean | undefined;
  readonly navigatesToDetail?: boolean | undefined;
}

export interface TaskFailure {
  readonly reason: TaskFailureReason;
  readonly impact?: ReactNode | undefined;
  readonly detail?: ReactNode | undefined;
  readonly recovery: TaskRecoveryAction;
}

export interface TaskArtifact {
  readonly id: string;
  readonly label: ReactNode;
  readonly href: string;
  readonly missing?: boolean | undefined;
}

export interface TaskLink {
  readonly id: string;
  readonly label: ReactNode;
  readonly href: string;
}

interface TaskSummaryBase {
  readonly id: string;
  readonly kind: ActivityKind;
  readonly subject: string;
  readonly startedAt: string;
  readonly durationMs?: number | undefined;
  readonly stage?: TaskStagePosition | undefined;
  readonly progress?: TaskProgress | undefined;
  readonly note?: ReactNode | undefined;
  readonly artifacts?: readonly TaskArtifact[] | undefined;
}

export type TaskSummary =
  | (TaskSummaryBase & {
    readonly status: Exclude<TaskStatus, 'failed'>;
    readonly failure?: undefined;
  })
  | (TaskSummaryBase & {
    readonly status: 'failed';
    readonly failure: TaskFailure;
  });


export interface TaskLogEntry {
  readonly id: string;
  readonly at: string;
  readonly message: ReactNode;
  readonly emphasis?: boolean | undefined;
}

export interface TaskFact {
  readonly id: string;
  readonly label: ReactNode;
  readonly value: ReactNode;
}
