import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { CheckCircle2, ChevronRight, CircleAlert, CircleX, LoaderCircle } from 'lucide-react';

import { toast } from '../../../design/feedback';
import { Button, Surface, cn } from '../../../design/primitives';
import type { AgentToolCall } from '../../../shared/desktop/dto';
import { confirmationOf, toolLabel, toolSummary } from './agentPanelHelpers';
import type {
  AppExternalExecutionConfirmation,
  ExternalExecutionConfirmation,
  ProjectAgentToolActivity,
  ProjectExecutionConfirmation,
  ToolDecisionEntry,
} from './types';

function isProjectExecutionConfirmation(
  confirmation: ExternalExecutionConfirmation | null,
): confirmation is ProjectExecutionConfirmation {
  return confirmation !== null && (confirmation.action === 'recording' || confirmation.action === 'export');
}

function externalConfirmationDescription(confirmation: AppExternalExecutionConfirmation): string {
  switch (confirmation.action) {
    case 'delete_project':
      return t`将移除该作品及其时间线记录，确认后立即执行。`;
    case 'delete_demo':
      return t`将从资料库移除这场 Demo 记录，确认后立即执行。`;
    case 'delete_output':
      return t`将移除该成品文件记录，确认后立即执行。`;
    case 'delete_media_asset':
      return t`将从素材库移除该媒体素材，确认后立即执行。`;
    case 'launch_cs2_playback':
      return t`将在隔离沙盒配置中通过 HLAE 启动 CS2 回放，不会改动你的全局游戏配置。`;
    case 'stop_cs2_playback':
      return t`将停止当前运行中的 CS2 游戏内回放。`;
    case 'rewrite_demo_cosmetics':
      return t`将按皮肤覆写计划生成新的 Demo 文件，不会覆盖原始比赛文件。`;
  }
}

function externalConfirmationButtonLabel(confirmation: AppExternalExecutionConfirmation): string {
  switch (confirmation.action) {
    case 'delete_project':
    case 'delete_demo':
    case 'delete_output':
    case 'delete_media_asset':
      return t`确认移除`;
    case 'launch_cs2_playback':
      return t`允许启动 CS2 回放`;
    case 'stop_cs2_playback':
      return t`允许停止回放`;
    case 'rewrite_demo_cosmetics':
      return t`允许生成新 Demo`;
  }
}

export function ToolCallCard({
  call,
  decision = null,
  confirmationActive = false,
  confirming = false,
  deliveryReady = false,
  deliveryGatePending = false,
  canRecordAndExport = false,
  onConfirmRecording,
  onConfirmExport,
  onConfirmExternalExecution,
  onRejectConfirmation,
  projectId,
  projectRevision,
}: {
  readonly call: AgentToolCall | ProjectAgentToolActivity;
  readonly decision?: ToolDecisionEntry | null | undefined;
  readonly confirmationActive?: boolean | undefined;
  readonly confirming?: boolean | undefined;
  readonly deliveryReady?: boolean | undefined;
  readonly deliveryGatePending?: boolean | undefined;
  readonly canRecordAndExport?: boolean | undefined;
  readonly onConfirmRecording?: ((toolCallId: string, confirmation: ProjectExecutionConfirmation) => Promise<void>) | undefined;
  readonly onConfirmExport?: ((toolCallId: string, confirmation: ProjectExecutionConfirmation) => Promise<void>) | undefined;
  readonly onConfirmExternalExecution?: ((toolCallId: string, confirmation: AppExternalExecutionConfirmation) => Promise<void>) | undefined;
  readonly onRejectConfirmation?: ((toolCallId: string) => Promise<void>) | undefined;
  readonly projectId: string | null;
  readonly projectRevision: number;
}) {
  const confirmation = confirmationOf(call);
  const isProjectConfirmation = isProjectExecutionConfirmation(confirmation);
  const confirmationStale = isProjectConfirmation
    && projectId !== null
    && projectRevision > 0
    && (confirmation.projectId !== projectId || confirmation.baseRevision !== projectRevision);
  const running = call.status === 'running';
  const failed = call.status === 'failed';
  const awaitingDecision = confirmation !== null && decision === null;
  const rejected = decision?.decision === 'rejected';
  const approved = decision?.decision === 'approved';
  const wantsRecordAndExport = isProjectConfirmation
    && confirmation.action === 'export'
    && !deliveryReady
    && (confirmation.recordAndExport === true || canRecordAndExport);
  const exportBlocked = awaitingDecision
    && isProjectConfirmation
    && confirmation.action === 'export'
    && (deliveryGatePending || (!deliveryReady && !wantsRecordAndExport));
  return (
    <Surface asChild>
      <article
        className={cn(
          'mt-2 min-w-0 rounded-md px-3 py-2 text-xs',
          awaitingDecision && 'border-warn-border',
        )}
        data-tool-call-id={call.id}
        data-tool-call-status={decision?.decision ?? call.status}
        data-tool-call-decision={decision?.decision}
      >
        <details className="group">
          <summary className="flex cursor-pointer list-none select-none items-center gap-2 [&>svg]:shrink-0 [&::-webkit-details-marker]:hidden" title={t`查看工具详情`}>
            {rejected
              ? <CircleX className="size-4 text-neutral-500" aria-hidden="true" />
              : awaitingDecision
                ? <CircleAlert className="size-4 text-warn-text" aria-hidden="true" />
                : failed
                  ? <CircleAlert className="size-4 text-fail-text" aria-hidden="true" />
                  : running
                    ? <LoaderCircle className="size-4 animate-spin text-accent-700" aria-hidden="true" />
                    : <CheckCircle2 className="size-4 text-ok" aria-hidden="true" />}
            <span className="min-w-0 flex-1 truncate text-sm font-medium" title={toolLabel(call)}>{toolLabel(call)}</span>
            <span className={cn('ml-auto shrink-0 text-xs', awaitingDecision ? 'text-warn-text' : failed ? 'text-fail-text' : running ? 'text-accent-700' : 'text-neutral-500')}>
              {rejected ? <Trans>已拒绝</Trans>
                : approved ? <Trans>已允许</Trans>
                  : awaitingDecision
                    ? confirmationActive ? <Trans>等待你确认</Trans> : <Trans>等待确认</Trans>
                    : failed ? <Trans>执行失败</Trans> : running ? <Trans>执行中</Trans> : <Trans>已完成</Trans>}
            </span>
            <ChevronRight className="size-3 text-neutral-400 transition-transform group-open:rotate-90" aria-hidden="true" />
          </summary>
          <pre className="mt-2 max-h-48 overflow-auto break-words whitespace-pre-wrap bg-neutral-50 p-2 font-mono text-xs">{JSON.stringify({ input: call.input, output: call.output, decision }, null, 2)}</pre>
        </details>
        {failed || running || awaitingDecision || decision !== null ? <p className="mt-2 text-base text-neutral-600">{decision?.content ?? toolSummary(call)}</p> : null}
        {!awaitingDecision || !confirmationActive || confirmation === null ? null : (
          <div className="mt-2 border-t border-divider pt-2 text-base">
            <p className="font-medium"><Trans>需要你的确认</Trans></p>
            {!isProjectExecutionConfirmation(confirmation) ? (
              <>
                <p className="mt-1 font-medium text-text">{confirmation.summary}</p>
                <p className="mt-1 text-neutral-600">{externalConfirmationDescription(confirmation)}</p>
              </>
            ) : (
              <p className="mt-1 text-neutral-600">
                {confirmation.action === 'recording'
                  ? <Trans>缺失片段已排好录制任务，确认后开始录制。</Trans>
                  : wantsRecordAndExport
                    ? <Trans>将先自动录制缺失片段，录制完成后立即导出 MP4。</Trans>
                    : <Trans>成片已准备好导出，确认后开始写出 MP4。</Trans>}
              </p>
            )}
            {!confirmationStale ? null : (
              <p className="mt-2 text-warn-text">
                <Trans>作品版本已变化，这次请求已经过期。请拒绝后让 Agent 重新请求。</Trans>
              </p>
            )}
            {!exportBlocked ? null : (
              <p className="mt-2 text-warn-text">
                {deliveryGatePending
                  ? <Trans>正在检查当前作品能否交付。</Trans>
                  : <Trans>时间线仍有未就绪素材；先录制、重录或重新链接后才能允许导出。</Trans>}
              </p>
            )}
            <div className="mt-2 flex flex-wrap gap-2">
              <Button
                size="sm"
                variant="primary"
                disabled={confirming || exportBlocked || confirmationStale}
                disabledReason={confirmationStale
                  ? t`作品版本已变化，请拒绝后让 Agent 重新请求`
                  : exportBlocked
                    ? (deliveryGatePending ? t`正在检查交付状态` : t`时间线仍有未就绪素材`)
                    : confirming
                      ? t`正在处理确认请求`
                      : undefined}
                onClick={() => void (isProjectExecutionConfirmation(confirmation)
                  ? (confirmation.action === 'recording'
                    ? onConfirmRecording?.(call.id, confirmation)
                    : onConfirmExport?.(call.id, confirmation))
                  : onConfirmExternalExecution?.(call.id, confirmation))?.catch((cause: unknown) => {
                    const detail = cause instanceof Error && cause.message.trim() !== '' ? cause.message : String(cause);
                    toast.error(
                      isProjectExecutionConfirmation(confirmation)
                        ? (confirmation.action === 'recording' ? t`启动录制失败` : t`启动导出失败`)
                        : t`执行确认操作失败`,
                      { description: detail },
                    );
                  })}
              >
                {isProjectExecutionConfirmation(confirmation)
                  ? (confirmation.action === 'recording'
                    ? <Trans>允许录制</Trans>
                    : wantsRecordAndExport
                      ? <Trans>允许录制并导出</Trans>
                      : <Trans>允许导出</Trans>)
                  : externalConfirmationButtonLabel(confirmation)}
              </Button>
              <Button
                size="sm"
                variant="ghost"
                disabled={confirming}
                onClick={() => void onRejectConfirmation?.(call.id)?.catch((cause: unknown) => {
                  const detail = cause instanceof Error && cause.message.trim() !== '' ? cause.message : String(cause);
                  toast.error(t`没能记录拒绝决定`, { description: detail });
                })}
              >
                <Trans>拒绝</Trans>
              </Button>
            </div>
          </div>
        )}
      </article>
    </Surface>
  );
}
