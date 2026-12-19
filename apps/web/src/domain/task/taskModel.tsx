import { Trans } from '@lingui/react/macro';
import type { ReactNode } from 'react';

import { RECORDING_STAGE_IDS } from '../../design/feedback';
import type { ActivityStatus, JobFailureCode } from '../../shared/desktop/dto';
import { stripVerbatimPaths } from '../../shared/desktop/pathDisplay';
import type { ActivityItem } from '../../shared/desktop/viewModels';
import { formatBytes } from '../media/outputModel';
import type {
  TaskArtifact,
  TaskFailureReason,
  TaskLink,
  TaskProgress,
  TaskProgressUnit,
  TaskRecoveryAction,
  TaskStagePosition,
  TaskStatus,
  TaskSummary,
} from './types';

export const ANALYSIS_STAGE_IDS = [
  'validating_input',
  'parser_queued',
  'parser_running',
  'projecting',
] as const;

export const ACTIVITY_STATUS_TO_TASK_STATUS: Readonly<Record<ActivityStatus, TaskStatus>> = {
  queued: 'queued',
  preparing: 'queued',
  running: 'running',
  downloading: 'running',
  decompressing: 'running',
  importing: 'running',
  cancelling: 'cancelling',
  completed: 'succeeded',
  failed: 'failed',
  cancelled: 'cancelled',
};

export function taskStatusOfActivity(status: ActivityStatus): TaskStatus {
  return ACTIVITY_STATUS_TO_TASK_STATUS[status];
}

export function taskProgressOfActivity(item: ActivityItem): TaskProgress | undefined {
  const { completed_units: completed, total_units: total, unit } = item;
  if (completed !== null && total !== null && total > 0 && unit !== null) {
    const normalizedTotal =
      item.kind === 'recording' && unit === 'stages' && total < RECORDING_STAGE_IDS.length
        ? RECORDING_STAGE_IDS.length
        : total;
    return { completed, total: normalizedTotal, unit };
  }
  if (item.progress_percent !== null) {
    return { completed: item.progress_percent, total: 100, unit: 'percent' };
  }
  return undefined;
}

const PROGRESS_READOUT: Readonly<Record<TaskProgressUnit, (progress: TaskProgress) => string>> = {
  percent: (progress) => `${String(progress.completed)}%`,
  stages: (progress) => `${String(progress.completed)}/${String(progress.total)}`,
  clips: (progress) => `${String(progress.completed)}/${String(progress.total)}`,
  bytes: (progress) => `${bytesReadout(progress.completed)} / ${bytesReadout(progress.total)}`,
};

export function formatTaskProgress(progress: TaskProgress): string {
  return PROGRESS_READOUT[progress.unit](progress);
}

function bytesReadout(bytes: number): string {
  return formatBytes(bytes) ?? String(bytes);
}

export const RECORDING_STAGE_BY_MESSAGE: Readonly<Record<string, string>> = {
  'recording.stage.launching': 'launch',
  'recording.stage.seeking': 'seek',
  'recording.stage.capturing': 'capture',
  'recording.stage.stabilizing': 'settle',
  'recording.stage.encoding': 'encode',
};

export function analysisStageLabels(): Readonly<Record<string, ReactNode>> {
  return {
    validating_input: <Trans>校验输入</Trans>,
    parser_queued: <Trans>排队等待解析</Trans>,
    parser_running: <Trans>解析比赛数据</Trans>,
    projecting: <Trans>准备回放</Trans>,
  };
}

export function taskStagePositionOf(item: ActivityItem): TaskStagePosition | undefined {
  if (item.stage === null) return undefined;

  if (item.kind === 'recording') {
    const id = RECORDING_STAGE_BY_MESSAGE[item.stage];
    if (id === undefined) return undefined;
    return { id, label: recordingStageLabelTable()[id] ?? id };
  }

  if (item.kind === 'analysis') {
    const index = ANALYSIS_STAGE_IDS.indexOf(item.stage as (typeof ANALYSIS_STAGE_IDS)[number]);
    if (index < 0) return undefined;
    const label = analysisStageLabels()[item.stage];
    return {
      id: item.stage,
      label: label ?? item.stage,
      index: index + 1,
      count: ANALYSIS_STAGE_IDS.length,
    };
  }

  return undefined;
}

function recordingStageLabelTable(): Readonly<Record<string, ReactNode>> {
  return {
    launch: <Trans>启动</Trans>,
    seek: <Trans context="recording-stage">跳转</Trans>,
    capture: <Trans>采集</Trans>,
    settle: <Trans>稳定</Trans>,
    encode: <Trans>编码</Trans>,
    publish: <Trans>发布</Trans>,
  };
}

export interface TaskSummaryOptions {
  readonly recovery: TaskRecoveryAction;
  readonly impact?: ReactNode | undefined;
  readonly artifacts?: readonly TaskArtifact[] | undefined;
  readonly links?: readonly TaskLink[] | undefined;
  readonly note?: ReactNode | undefined;
  readonly now?: Date | undefined;
}

export function toTaskSummary(item: ActivityItem, options: TaskSummaryOptions): TaskSummary {
  const status = taskStatusOfActivity(item.status);
  const stage = taskStagePositionOf(item);
  const progress = taskProgressOfActivity(item);

  const base = {
    id: item.id,
    kind: item.kind,
    subject: stripVerbatimPaths(item.subject ?? item.id),
    startedAt: item.created_at,
    ...(stage === undefined ? {} : { stage }),
    ...(progress === undefined ? {} : { progress }),
    ...(options.note === undefined ? {} : { note: options.note }),
    ...(options.artifacts === undefined ? {} : { artifacts: options.artifacts }),
    ...durationOf(item, status, options.now),
  } as const;

  if (status !== 'failed') return { ...base, status };

  return {
    ...base,
    status,
    failure: {
      reason: failureReasonOf(item),
      ...(item.error === null ? {} : { detail: stripVerbatimPaths(item.error) }),
      ...(options.impact === undefined ? {} : { impact: options.impact }),
      recovery: options.recovery,
    },
  };
}

function failureReasonOf(item: ActivityItem): TaskFailureReason {
  if (item.failure === null) return 'unknown';
  const { code } = item.failure;
  if (code === 'dependency_missing' || code === 'dependency_failed') {
    return item.kind === 'recording' ? 'game-unavailable' : 'dependency-failed';
  }
  return FAILURE_REASON[code];
}

const FAILURE_REASON: Readonly<Record<JobFailureCode, TaskFailureReason>> = {
  cancelled: 'unknown',
  interrupted: 'unknown',
  disk_full: 'disk-space',
  input_missing: 'source-missing',
  permission_denied: 'unknown',
  dependency_missing: 'game-unavailable',
  dependency_failed: 'game-unavailable',
  invalid_input: 'unknown',
  timeout: 'timeout',
  unknown: 'unknown',
};

function durationOf(
  item: ActivityItem,
  status: TaskStatus,
  now: Date | undefined,
): { durationMs?: number } {
  const started = Date.parse(item.created_at);
  if (!Number.isFinite(started)) return {};

  const terminal = status === 'succeeded' || status === 'failed' || status === 'cancelled';
  const end = terminal ? Date.parse(item.updated_at) : now?.getTime();
  if (end === undefined || !Number.isFinite(end)) return {};

  const span = end - started;
  return span < 0 ? {} : { durationMs: span };
}
