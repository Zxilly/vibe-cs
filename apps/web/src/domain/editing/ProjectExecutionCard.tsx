import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { CheckCircle2, CircleAlert, CircleSlash, LoaderCircle } from 'lucide-react';

import { Button, Surface } from '../../design/primitives';
import type { PendingExportChain } from '../../shared/desktop/dto';
import type { ActivityItem } from '../../shared/desktop/viewModels';
import { TaskCancelButton } from '../task/TaskCancelButton';
import { toTaskSummary } from '../task/taskModel';

export function executionStatusLabel(execution: ActivityItem): string {
  const recording = execution.kind === 'recording';
  switch (execution.status) {
    case 'completed': return recording ? t`录制完成` : t`导出完成`;
    case 'failed': return recording ? t`录制失败` : t`导出失败`;
    case 'cancelled': return recording ? t`录制已取消` : t`导出已取消`;
    case 'cancelling': return t`正在取消`;
    case 'queued': return t`等待执行`;
    default: return recording ? t`正在录制` : t`正在导出`;
  }
}

/** One presentation of the host task, shared by the toolbar and conversation. */
export function ProjectExecutionCard({
  execution,
  pending,
  exportChain,
  cancelChainPending = false,
  onCancel,
  onCancelExportChain,
  onOpenOutputs,
  onRetry,
  retryDisabled = false,
  retryDisabledReason,
}: {
  readonly execution: ActivityItem;
  readonly pending: boolean;
  readonly exportChain?: PendingExportChain | undefined;
  readonly cancelChainPending?: boolean;
  readonly onCancel: (execution: ActivityItem) => void | Promise<unknown>;
  readonly onCancelExportChain?: ((recordingJobId: string) => void | Promise<unknown>) | undefined;
  readonly onOpenOutputs: () => void;
  readonly onRetry?: ((execution: ActivityItem) => void) | undefined;
  readonly retryDisabled?: boolean;
  readonly retryDisabledReason?: string | undefined;
}) {
  const failed = execution.status === 'failed';
  const completed = execution.status === 'completed';
  const cancelled = execution.status === 'cancelled';
  const cancelTaskSummary = execution.job_id === null || !execution.available_actions.includes('cancel')
    ? null
    : toTaskSummary(execution, { recovery: { label: '', onAction: () => undefined } });
  return (
    <Surface asChild padding="md">
      <section className="min-w-0 space-y-3 rounded-sm" aria-label={executionStatusLabel(execution)} data-project-execution={execution.id}>
      <div className="flex flex-wrap items-center gap-2 text-sm font-medium" role="status">
        {completed ? <CheckCircle2 className="size-4 flex-none text-ok" aria-hidden="true" />
          : failed ? <CircleAlert className="size-4 flex-none text-fail-text" aria-hidden="true" />
            : cancelled ? <CircleSlash className="size-4 flex-none text-neutral-600" aria-hidden="true" />
              : <LoaderCircle className="size-4 flex-none animate-spin text-accent-700" aria-hidden="true" />}
        <span>{executionStatusLabel(execution)}</span>
        {execution.progress_percent === null || cancelled || failed ? null : <span className="ml-auto font-mono text-xs text-neutral-600">{execution.progress_percent}%</span>}
      </div>
      {execution.subject === null ? null : execution.kind === 'export'
        ? <details className="text-sm text-neutral-600"><summary className="cursor-pointer"><Trans>文件信息</Trans></summary><p className="mt-2 break-all font-mono text-xs">{execution.subject}</p></details>
        : <p className="break-words text-base">{execution.subject}</p>}
      {execution.error === null ? null : <p className="break-words text-base text-fail-text">{execution.error}</p>}
      {execution.kind === 'recording' && exportChain !== undefined ? (
        <div
          className="flex flex-wrap items-center justify-between gap-2 rounded-sm border border-divider bg-surface-chrome px-2.5 py-1.5 text-xs"
          data-export-chain-status={exportChain.status}
        >
          <span className={exportChain.status === 'failed' ? 'text-fail-text' : 'text-neutral-600'}>
            {exportChain.status === 'waiting_for_recording' ? (
              <Trans>录制完成后将自动导出</Trans>
            ) : exportChain.status === 'export_started' ? (
              <Trans>已自动启动导出</Trans>
            ) : exportChain.status === 'cancelled' ? (
              <Trans>自动导出已取消</Trans>
            ) : (
              <Trans>自动导出未启动</Trans>
            )}
          </span>
          {exportChain.status === 'waiting_for_recording' && onCancelExportChain !== undefined ? (
            <Button
              size="xs"
              variant="secondary"
              disabled={cancelChainPending}
              onClick={() => void onCancelExportChain(exportChain.recording_job_id)}
            >
              <Trans>取消自动导出</Trans>
            </Button>
          ) : null}
          {exportChain.status === 'failed' && exportChain.error != null && exportChain.error !== '' ? (
            <p className="w-full break-words text-fail-text">{exportChain.error}</p>
          ) : null}
        </div>
      ) : null}
      <div className="flex flex-wrap gap-2">
        {cancelTaskSummary === null ? null : (
          <TaskCancelButton
            task={cancelTaskSummary}
            variant="secondary"
            pending={pending}
            ariaLabel={execution.kind === 'recording' ? t`取消录制任务` : t`取消导出任务`}
            onConfirm={() => onCancel(execution)}
          />
        )}
        {!execution.available_actions.includes('open_outputs') ? null : <Button size="sm" variant="secondary" onClick={onOpenOutputs}><Trans>查看成品</Trans></Button>}
        {onRetry === undefined || (!failed && !cancelled) ? null : (
          <Button
            size="sm"
            variant="secondary"
            disabled={retryDisabled || pending}
            disabledReason={pending ? t`正在处理上一个请求` : retryDisabledReason}
            onClick={() => onRetry(execution)}
          >
            {execution.kind === 'recording' ? <Trans>重新录制</Trans> : <Trans>返回导出设置</Trans>}
          </Button>
        )}
      </div>
      </section>
    </Surface>
  );
}
