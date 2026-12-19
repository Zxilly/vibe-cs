import { Trans } from '@lingui/react/macro';
import type { ReactNode } from 'react';

import type { StatusDotStatus } from '../../design/feedback';
import type { BadgeVariant } from '../../design/primitives';
import type { ActivityKind } from '../../shared/desktop/dto';

import type { TaskFailureReason, TaskProgressUnit, TaskStatus } from './types';

export function taskKindLabels(): Readonly<Record<ActivityKind, ReactNode>> {
  return {
    analysis: <Trans>分析</Trans>,
    recording: <Trans>录制</Trans>,
    export: <Trans>导出</Trans>,
    download: <Trans>下载</Trans>,
  };
}

export function taskStatusLabels(): Readonly<Record<TaskStatus, ReactNode>> {
  return {
    queued: <Trans>排队中</Trans>,
    running: <Trans>进行中</Trans>,
    cancelling: <Trans>取消中</Trans>,
    succeeded: <Trans>已完成</Trans>,
    failed: <Trans>失败</Trans>,
    cancelled: <Trans>已取消</Trans>,
  };
}

export function taskFailureLabels(): Readonly<Record<TaskFailureReason, ReactNode>> {
  return {
    'disk-space': <Trans>磁盘空间不足</Trans>,
    'game-unavailable': <Trans>录制环境未就绪</Trans>,
    'dependency-failed': <Trans>依赖组件异常</Trans>,
    'source-missing': <Trans>源文件不在原位</Trans>,
    timeout: <Trans>等待超时</Trans>,
    unknown: <Trans>未知原因</Trans>,
  };
}

export function taskProgressUnitLabels(): Readonly<Record<TaskProgressUnit, ReactNode>> {
  return {
    percent: <Trans context="task-progress">百分比</Trans>,
    stages: <Trans context="task-progress">阶段</Trans>,
    clips: <Trans context="task-progress">片段</Trans>,
    bytes: <Trans context="task-progress">字节</Trans>,
  };
}

export const TASK_STATUS_DOT: Readonly<Record<TaskStatus, StatusDotStatus>> = {
  queued: 'idle',
  running: 'running',
  cancelling: 'running',
  succeeded: 'ok',
  failed: 'fail',
  cancelled: 'idle',
};

export const TASK_STATUS_TAG_TONE: Readonly<Record<TaskStatus, BadgeVariant>> = {
  queued: 'neutral',
  running: 'accent',
  cancelling: 'neutral',
  succeeded: 'accent',
  failed: 'neutral',
  cancelled: 'neutral',
};

export const TASK_STATUS_BADGE_CLASS: Readonly<Record<TaskStatus, string>> = {
  queued: 'border-divider bg-neutral-100 text-neutral-700',
  running: 'border-accent-300 bg-accent-100 text-accent-800',
  cancelling: 'border-warn-border bg-warn-surface text-warn-text',
  succeeded: 'border-ok-border bg-ok-surface text-ok-text',
  failed: 'border-fail-border bg-fail-surface text-fail-text',
  cancelled: 'border-divider bg-neutral-100 text-neutral-700',
};
