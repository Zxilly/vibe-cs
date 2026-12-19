import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { CircleAlert } from 'lucide-react';

import { dataErrorMessage } from '../../../../data/errors';
import { Alert, Dialog, Drawer } from '../../../../design/feedback';
import { Button, Input, NativeSelect, Surface, cn } from '../../../../design/primitives';
import { formatMillisecondTimecode } from '../../../../design/timeline/timeScale';
import { CS2_TICK_RATE } from '../../../../domain/match/matchTime';
import { mediaAssetEditDuration } from '../../../../domain/editing/mediaDrag';
import { ProjectExecutionCard } from '../../../../domain/editing/ProjectExecutionCard';
import { resolveSourceMediaFit, type SourceMediaFitMode } from '../../../../domain/editing/sourceMediaEditing';
import type { CaptureIntent, PendingExportChain, Project, ProjectDeliveryGate, TimelineClip } from '../../../../shared/desktop/dto';
import type { ActivityItem } from '../../../../shared/desktop/viewModels';
import { RouteLink } from '../../../shared/navigation/RouteLink';
import type { ExternalConfirmation, PendingFitEdit, ProjectExportDraft } from './workspaceHelpers';

function recordingWallMinutes(intents: readonly CaptureIntent[]): number {
  const recordedSeconds = intents.reduce(
    (total, intent) => total + (intent.end_tick - intent.start_tick) / CS2_TICK_RATE + intent.pre_roll_seconds + intent.post_roll_seconds,
    0,
  );
  return Math.max(1, Math.ceil((60 + recordedSeconds + intents.length * 20) / 60));
}

export interface ProjectWorkspaceDialogsProps {
  readonly current: Project;
  readonly pendingFitEdit: PendingFitEdit | null;
  readonly sourceFitMode: SourceMediaFitMode;
  readonly exportRangeStart: number | null;
  readonly exportRangeEnd: number | null;
  readonly hasExportRange: boolean;
  readonly externalConfirm: ExternalConfirmation | null;
  readonly deliveryGatePending: boolean;
  readonly currentDeliveryGate: ProjectDeliveryGate | null;
  readonly exportDisabledReason: string | undefined;
  /** Missing or stale Demo clips the export confirmation records first; null when export needs no recording. */
  readonly exportRecordClips: readonly TimelineClip[] | null;
  readonly startRecordingPending: boolean;
  readonly startRecordingError: unknown;
  readonly exportProjectPending: boolean;
  readonly exportProjectError: unknown;
  readonly renameDialogOpen: boolean;
  readonly renameDraft: string;
  readonly renameDisabledReason: string | undefined;
  readonly applyPending: boolean;
  readonly applyError: unknown;
  readonly deleteDialogOpen: boolean;
  readonly deletePending: boolean;
  readonly deleteError: unknown;
  readonly taskDetailsOpen: boolean;
  readonly externalExecutions: readonly ActivityItem[];
  readonly exportChainsByRecordingJobId: ReadonlyMap<string, PendingExportChain>;
  readonly pendingExportChain: PendingExportChain | null;
  readonly cancelExportChainPending: boolean;
  readonly projectTasksPending: boolean;
  readonly projectTasksError: boolean;
  readonly cancelTaskPending: boolean;
  readonly visibleMutationError: unknown;
  readonly visibleQueryError: unknown;
  readonly onChangeSourceFitMode: (mode: SourceMediaFitMode) => void;
  readonly onConfirmFitEdit: () => void;
  readonly onCloseFitEdit: () => void;
  readonly onChangeExportDraft: (draft: ProjectExportDraft) => void;
  readonly onConfirmExport: () => void;
  readonly onCloseExport: () => void;
  readonly onDismissExportError: () => void;
  readonly onChangeRenameDraft: (value: string) => void;
  readonly onConfirmRename: () => void;
  readonly onCloseRename: () => void;
  readonly onConfirmDelete: () => void;
  readonly onCloseDelete: () => void;
  readonly onCloseTasks: () => void;
  readonly onCancelExecution: (execution: ActivityItem) => Promise<void> | undefined;
  readonly onCancelExportChain: (recordingJobId: string) => Promise<void>;
  readonly onOpenOutputs: () => void;
  readonly isRetryExecutionDisabled: (execution: ActivityItem) => boolean;
  readonly onRetryExecution: (execution: ActivityItem) => void;
  readonly onRefetchProjectTasks: () => void;
  readonly onResetMutationErrors: () => void;
  readonly onRetryFailedQueries: () => void;
  readonly onDismissQueryError: () => void;
}

export function ProjectWorkspaceDialogs({
  current,
  pendingFitEdit,
  sourceFitMode,
  exportRangeStart,
  exportRangeEnd,
  hasExportRange,
  externalConfirm,
  deliveryGatePending,
  currentDeliveryGate,
  exportDisabledReason,
  exportRecordClips,
  startRecordingPending,
  startRecordingError,
  exportProjectPending,
  exportProjectError,
  renameDialogOpen,
  renameDraft,
  renameDisabledReason,
  applyPending,
  applyError,
  deleteDialogOpen,
  deletePending,
  deleteError,
  taskDetailsOpen,
  externalExecutions,
  exportChainsByRecordingJobId,
  pendingExportChain,
  cancelExportChainPending,
  projectTasksPending,
  projectTasksError,
  cancelTaskPending,
  visibleMutationError,
  visibleQueryError,
  onChangeSourceFitMode,
  onConfirmFitEdit,
  onCloseFitEdit,
  onChangeExportDraft,
  onConfirmExport,
  onCloseExport,
  onDismissExportError,
  onChangeRenameDraft,
  onConfirmRename,
  onCloseRename,
  onConfirmDelete,
  onCloseDelete,
  onCloseTasks,
  onCancelExecution,
  onCancelExportChain,
  onOpenOutputs,
  isRetryExecutionDisabled,
  onRetryExecution,
  onRefetchProjectTasks,
  onResetMutationErrors,
  onRetryFailedQueries,
  onDismissQueryError,
}: ProjectWorkspaceDialogsProps) {
  const pendingFitResolution = pendingFitEdit === null || exportRangeStart === null || exportRangeEnd === null
    ? null
    : resolveSourceMediaFit({
        sourceRange: pendingFitEdit.sourceRange,
        sequenceRange: { start: exportRangeStart, end: exportRangeEnd },
        mediaDuration: mediaAssetEditDuration(pendingFitEdit.asset) ?? 0,
        mode: sourceFitMode,
      });
  const mutationErrorDetail = dataErrorMessage(visibleMutationError);
  const queryErrorDetail = dataErrorMessage(visibleQueryError);
  const exportRecordCount = exportRecordClips?.length ?? 0;
  const exportRecordMinutes = exportRecordClips === null
    ? 0
    : recordingWallMinutes(exportRecordClips.flatMap((clip) => clip.capture_intent ?? []));
  const exportBlockedReason = exportRecordClips === null
    ? (currentDeliveryGate?.ready !== true ? t`时间线仍有未就绪素材` : undefined)
    : exportDisabledReason;

  return (
    <>
      <Dialog
        open={pendingFitEdit !== null}
        title={<Trans>两个选段时长不同</Trans>}
        confirmLabel={<Trans>应用四点编辑</Trans>}
        confirmDisabled={pendingFitResolution === null}
        onConfirm={onConfirmFitEdit}
        onClose={onCloseFitEdit}
      >
        <p className="mb-3"><Trans>素材选段与时间线选段长度不同，请选择处理方式。</Trans></p>
        <div className="space-y-2">
          {([
            ['fit_to_fill', t`更改片段速度（Fit to Fill）`],
            ['trim_head', t`裁切片段头部（左侧）`],
            ['trim_tail', t`裁切片段尾部（右侧）`],
            ['ignore_sequence_in', t`忽略时间线入点`],
            ['ignore_sequence_out', t`忽略时间线出点`],
          ] as const).map(([mode, label]) => {
            const available = pendingFitEdit !== null && exportRangeStart !== null && exportRangeEnd !== null
              && resolveSourceMediaFit({
                sourceRange: pendingFitEdit.sourceRange,
                sequenceRange: { start: exportRangeStart, end: exportRangeEnd },
                mediaDuration: mediaAssetEditDuration(pendingFitEdit.asset) ?? 0,
                mode,
              }) !== null;
            const selected = sourceFitMode === mode;
            return (
              <Surface key={mode} asChild interactive={available} selected={selected}>
                <label
                  className={cn(
                    'flex items-center gap-2 rounded-sm px-3 py-2 text-xs focus-within:outline focus-within:outline-2 focus-within:outline-accent',
                    !available && 'cursor-not-allowed opacity-45',
                  )}
                >
                  <input
                    type="radio"
                    name="source-fit-mode"
                    value={mode}
                    checked={selected}
                    disabled={!available}
                    className="sr-only"
                    onChange={() => onChangeSourceFitMode(mode)}
                  />
                  <span
                    aria-hidden="true"
                    className={cn(
                      'grid size-3.5 flex-none place-items-center rounded-full border',
                      selected ? 'border-accent' : 'border-neutral-400',
                    )}
                  >
                    {selected ? <span className="size-2 rounded-full bg-accent" /> : null}
                  </span>
                  <span>{label}</span>
                </label>
              </Surface>
            );
          })}
        </div>
      </Dialog>
      <Dialog
        open={externalConfirm?.kind === 'export'}
        title={<Trans>导出设置</Trans>}
        confirmLabel={exportRecordClips === null ? <Trans>开始导出</Trans> : <Trans>录制并导出</Trans>}
        busy={exportProjectPending || (exportRecordClips !== null && startRecordingPending)}
        confirmDisabled={deliveryGatePending
          || exportBlockedReason !== undefined
          || externalConfirm?.kind !== 'export'
          || (externalConfirm.draft.sourceRange === 'in_out' && !hasExportRange)
          || exportProjectPending
          || startRecordingPending}
        confirmDisabledReason={deliveryGatePending
          ? t`正在检查交付状态`
          : exportBlockedReason !== undefined
            ? exportBlockedReason
            : externalConfirm?.kind === 'export' && externalConfirm.draft.sourceRange === 'in_out' && !hasExportRange
              ? t`请先在时间轴上设置有效的入点和出点`
              : undefined}
        onConfirm={onConfirmExport}
        onClose={onCloseExport}
      >
        {externalConfirm?.kind !== 'export' ? <span /> : (
          <div className="space-y-4 text-sm">
            {exportRecordClips === null ? null : (
              <section className="space-y-2 border-b border-divider pb-4" data-export-recording>
                <p><Trans>导出前会先录制 {exportRecordCount} 个缺失或过期的片段（约 {exportRecordMinutes} 分钟），录制完成后自动开始导出。</Trans></p>
                <p className="flex items-start gap-2 text-base text-warn-text">
                  <CircleAlert className="mt-0.5 size-4 flex-none" aria-hidden="true" />
                  <span><Trans>录制期间 CS2 会占用屏幕和声音，请不要操作电脑。可在「作品任务」里查看进度或取消录制。</Trans></span>
                </p>
                {startRecordingError === null ? null : (
                  <Alert variant="danger" onDismiss={onDismissExportError}>
                    {dataErrorMessage(startRecordingError) ?? t`启动录制失败，请检查录制环境后重试。`}
                  </Alert>
                )}
              </section>
            )}
            <section className="grid grid-cols-[112px_minmax(0,1fr)] gap-x-3 gap-y-2 border-b border-divider pb-4">
              <span className="text-neutral-500"><Trans>格式</Trans></span>
              <strong className="font-medium">H.264 · MP4</strong>
              <span className="text-neutral-500"><Trans>序列</Trans></span>
              <span className="font-mono">{current.document.width}×{current.document.height} · {current.document.fps} fps</span>
            </section>
            <label className="grid grid-cols-[112px_minmax(0,1fr)] items-center gap-3">
              <Trans>编码性能</Trans>
              <NativeSelect
                aria-label={t`编码性能`}
                disabled={exportProjectPending}
                value={externalConfirm.draft.encoder}
                onChange={(event) => onChangeExportDraft({
                  ...externalConfirm.draft,
                  encoder: event.currentTarget.value as ProjectExportDraft['encoder'],
                })}
              >
                <option value="auto"><Trans>自动（硬件优先，软件回退）</Trans></option>
                <option value="libopenh264"><Trans>软件编码</Trans></option>
              </NativeSelect>
            </label>
            <label className="grid grid-cols-[112px_minmax(0,1fr)_44px] items-center gap-3">
              <Trans>质量</Trans>
              <input
                type="range"
                min={1}
                max={100}
                step={1}
                disabled={exportProjectPending}
                className="min-w-0 accent-accent"
                aria-label={t`导出质量`}
                aria-describedby="export-quality-help"
                value={externalConfirm.draft.quality}
                onChange={(event) => onChangeExportDraft({
                  ...externalConfirm.draft,
                  quality: event.currentTarget.valueAsNumber,
                })}
              />
              <span className="text-right font-mono">{externalConfirm.draft.quality}</span>
            </label>
            <label className="grid grid-cols-[112px_minmax(0,1fr)] items-center gap-3">
              <Trans>源范围</Trans>
              <NativeSelect
                aria-label={t`导出源范围`}
                aria-describedby={!hasExportRange ? 'export-range-help' : undefined}
                disabled={exportProjectPending}
                value={externalConfirm.draft.sourceRange}
                onChange={(event) => onChangeExportDraft({
                  ...externalConfirm.draft,
                  sourceRange: event.currentTarget.value as ProjectExportDraft['sourceRange'],
                })}
              >
                <option value="sequence"><Trans>完整序列</Trans> · {formatMillisecondTimecode(current.document.duration_seconds)}</option>
                <option value="in_out" disabled={!hasExportRange}>
                  <Trans>序列入点到出点</Trans>{!hasExportRange || exportRangeStart === null || exportRangeEnd === null
                    ? ''
                    : ` · ${formatMillisecondTimecode(exportRangeStart)}–${formatMillisecondTimecode(exportRangeEnd)}`}
                </option>
              </NativeSelect>
            </label>
            {!hasExportRange ? <p id="export-range-help" className="text-base text-neutral-600"><Trans>要导出部分序列，请先在时间轴上用 I 和 O 设置入点、出点。</Trans></p> : null}
            <p id="export-quality-help" className="text-base text-neutral-600"><Trans>质量越高，画质越好，文件通常越大。</Trans></p>
            {exportProjectError === null ? null : (
              <Alert variant="danger" onDismiss={onDismissExportError}>
                {dataErrorMessage(exportProjectError) ?? t`启动导出失败，请检查编码环境和交付状态后重试。`}
              </Alert>
            )}
          </div>
        )}
      </Dialog>
      <Dialog
        open={renameDialogOpen}
        title={<Trans>重命名作品</Trans>}
        confirmLabel={<Trans>保存名称</Trans>}
        busy={applyPending}
        confirmDisabled={renameDisabledReason !== undefined}
        confirmDisabledReason={renameDisabledReason}
        onConfirm={onConfirmRename}
        onClose={onCloseRename}
      >
        <div className="flex flex-col gap-3">
          <label className="flex flex-col gap-1.5 text-sm">
            <span className="text-xs text-neutral-600"><Trans>作品名称</Trans></span>
            <Input
              autoFocus
              size="md"
              ground="bg"
              maxLength={120}
              disabled={applyPending}
              aria-label={t`作品名称`}
              value={renameDraft}
              onChange={(event) => onChangeRenameDraft(event.currentTarget.value)}
              onKeyDown={(event) => {
                if (event.key === 'Enter' && !event.nativeEvent.isComposing) {
                  event.preventDefault();
                  onConfirmRename();
                }
              }}
            />
          </label>
          {applyError === null ? null : (
            <Alert variant="danger" action={{ label: <Trans>重试</Trans>, onAction: onConfirmRename, disabled: applyPending }}>
              {dataErrorMessage(applyError) ?? t`没能重命名作品，请重试。`}
            </Alert>
          )}
        </div>
      </Dialog>
      <Dialog
        open={deleteDialogOpen}
        tone="destructive"
        title={<Trans>删除这个作品？</Trans>}
        confirmLabel={<Trans>删除作品</Trans>}
        busy={deletePending}
        onConfirm={onConfirmDelete}
        onClose={onCloseDelete}
      >
        <div className="flex flex-col gap-3">
          <p className="break-words leading-normal">
            <Trans>「{current.name}」及其时间轴编辑记录会被永久删除，无法恢复。</Trans>
          </p>
          {deleteError === null ? null : (
            <Alert variant="danger" action={{ label: <Trans>重试</Trans>, onAction: onConfirmDelete, disabled: deletePending }}>
              {dataErrorMessage(deleteError) ?? t`没能删除作品，请重试。`}
            </Alert>
          )}
        </div>
      </Dialog>
      <Drawer
        open={taskDetailsOpen}
        title={<Trans>作品任务</Trans>}
        description={current.name}
        width="standard"
        onClose={onCloseTasks}
        footer={
          <Button asChild variant="secondary" size="sm" block>
            <RouteLink to="/tasks" className="no-underline" onClick={onCloseTasks}>
              <Trans>查看全部任务</Trans>
            </RouteLink>
          </Button>
        }
      >
        <div className="space-y-4">
          {pendingExportChain !== null
            && !externalExecutions.some((execution) => execution.kind === 'recording' && execution.job_id === pendingExportChain.recording_job_id) ? (
              <Surface asChild padding="md">
                <section
                  className="min-w-0 space-y-3 rounded-sm"
                  aria-label={t`等待自动导出`}
                  data-export-chain-status={pendingExportChain.status}
                >
                  <p className="text-sm font-medium"><Trans>录制完成后将自动导出</Trans></p>
                  <Button
                    size="sm"
                    variant="secondary"
                    disabled={cancelExportChainPending}
                    onClick={() => void onCancelExportChain(pendingExportChain.recording_job_id)}
                  >
                    <Trans>取消自动导出</Trans>
                  </Button>
                </section>
              </Surface>
            ) : null}
          {externalExecutions.map((execution) => (
            <ProjectExecutionCard
              key={execution.id}
              execution={execution}
              pending={cancelTaskPending}
              exportChain={execution.kind === 'recording' && execution.job_id !== null
                ? exportChainsByRecordingJobId.get(execution.job_id)
                : undefined}
              cancelChainPending={cancelExportChainPending}
              onCancel={onCancelExecution}
              onCancelExportChain={onCancelExportChain}
              onOpenOutputs={onOpenOutputs}
              retryDisabled={isRetryExecutionDisabled(execution)}
              retryDisabledReason={exportDisabledReason}
              onRetry={onRetryExecution}
            />
          ))}
          {projectTasksError ? <Alert variant="danger" action={{ label: <Trans>重新加载</Trans>, onAction: onRefetchProjectTasks }}><Trans>无法读取作品任务。</Trans></Alert>
            : externalExecutions.length === 0 && pendingExportChain === null ? <p className="text-sm text-neutral-600">{projectTasksPending ? <Trans>正在读取任务…</Trans> : <Trans>此作品尚无录制或导出任务。</Trans>}</p> : null}
        </div>
      </Drawer>
      {visibleMutationError === null ? null : (
        <Alert
          /* Floats over the dock so a failed edit never reflows the timeline
             the user is working in. */
          className="fixed left-1/2 top-[calc(var(--h-titlebar)+var(--h-topbar)+0.5rem)] z-30 w-[min(40rem,calc(100%-2rem))] -translate-x-1/2 shadow-[var(--shadow-lg)]"
          variant="danger"
          detail={mutationErrorDetail ?? <Trans>检查作品版本、录制环境和交付状态后重试。</Trans>}
          onDismiss={onResetMutationErrors}
        >
          <Trans>操作没有完成</Trans>
        </Alert>
      )}
      {visibleMutationError !== null || visibleQueryError === null ? null : (
        <Alert
          className="fixed left-1/2 top-[calc(var(--h-titlebar)+var(--h-topbar)+0.5rem)] z-30 w-[min(40rem,calc(100%-2rem))] -translate-x-1/2 shadow-[var(--shadow-lg)]"
          variant="warning"
          detail={queryErrorDetail ?? <Trans>部分作品状态暂时无法读取，可以重试加载。</Trans>}
          action={{ label: <Trans>重新加载</Trans>, onAction: onRetryFailedQueries }}
          onDismiss={onDismissQueryError}
        >
          <Trans>作品状态读取失败</Trans>
        </Alert>
      )}
    </>
  );
}
