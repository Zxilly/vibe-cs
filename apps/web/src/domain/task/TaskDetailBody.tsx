import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { ChevronRight, TriangleAlert } from 'lucide-react';
import type { ReactNode } from 'react';

import { dataErrorMessage } from '../../data/errors';
import { useAnalysisRun, useExportJob } from '../../data/tasks';
import { TableSkeleton } from '../../design/data';
import {
  Alert,
  RECORDING_STAGE_IDS,
  StageBar,
  StatusDot,
  recordingStages,
  type Stage,
  type StageState,
} from '../../design/feedback';
import { Badge, Button, cn } from '../../design/primitives';
import type {
  ActivityKind,
  AnalysisRunEvent,
  AnalysisRunEventCode,
} from '../../shared/desktop/dto';
import { stripVerbatimPaths } from '../../shared/desktop/pathDisplay';
import type { ActivityItem } from '../../shared/desktop/viewModels';
import { TaskCancelButton } from './TaskCancelButton';
import { TaskDuration } from './TaskDuration';
import { formatTaskClock, formatTaskTime } from './taskClock';
import {
  ANALYSIS_STAGE_IDS,
  RECORDING_STAGE_BY_MESSAGE,
  analysisStageLabels,
  formatTaskProgress,
  taskProgressOfActivity,
  taskStatusOfActivity,
} from './taskModel';
import { TASK_POLL_DETAIL_MS } from './taskPolling';
import {
  TASK_STATUS_BADGE_CLASS,
  TASK_STATUS_DOT,
  TASK_STATUS_TAG_TONE,
  taskFailureLabels,
  taskKindLabels,
  taskStatusLabels,
} from './taskVocabulary';
import type {
  TaskArtifact,
  TaskFact,
  TaskLink,
  TaskLogEntry,
  TaskStatus,
  TaskSummary,
} from './types';
import { useTaskActions } from './useTaskActions';

const ACTIVITY_KINDS: ReadonlySet<ActivityKind> = new Set(['recording', 'export', 'download', 'analysis']);

export interface TaskLocator {
  readonly kind: ActivityKind;
  readonly jobId: string;
}

export function parseTaskLocator(taskId: string): TaskLocator | null {
  const separator = taskId.indexOf(':');
  if (separator <= 0) return null;

  const kind = taskId.slice(0, separator);
  const jobId = taskId.slice(separator + 1);
  if (jobId === '' || !ACTIVITY_KINDS.has(kind as ActivityKind)) return null;

  return { kind: kind as ActivityKind, jobId };
}

export function taskStageStates(
  stages: readonly string[],
  stageIndex: number,
  status: TaskStatus,
): StageState[] {
  return stages.map((_stage, index) => {
    if (status === 'succeeded') return 'done';
    if (index < stageIndex) return 'done';
    if (index > stageIndex) return 'pending';
    if (status === 'failed') return 'failed';
    if (status === 'cancelled' || status === 'queued') return 'pending';
    return 'active';
  });
}

export interface TaskStageEntry {
  readonly id: string;
  readonly label: ReactNode;
  readonly state: StageState;
  readonly at?: string | undefined;
  readonly durationMs?: number | undefined;
  readonly note?: ReactNode | undefined;
}

export interface StageTimelineProps {
  readonly label: string;
  readonly stages: readonly TaskStageEntry[];
  readonly timeZone?: string | undefined;
  readonly className?: string | undefined;
}

export interface RecordingStageMeta {
  readonly state: StageState;
  readonly at?: string | undefined;
  readonly durationMs?: number | undefined;
  readonly note?: ReactNode | undefined;
}

export function recordingTaskStages(entries: readonly RecordingStageMeta[]): TaskStageEntry[] {
  return recordingStages(entries.map((entry) => entry.state)).map((stage, index) => {
    const meta = entries[index];
    return {
      id: stage.id,
      label: stage.label,
      state: stage.state,
      ...(meta?.at === undefined ? {} : { at: meta.at }),
      ...(meta?.durationMs === undefined ? {} : { durationMs: meta.durationMs }),
      ...(meta?.note === undefined ? {} : { note: meta.note }),
    };
  });
}

export function StageTimeline({ label, stages, timeZone, className }: StageTimelineProps) {
  if (stages.length === 0) return null;

  const bar: Stage[] = stages.map((stage) => ({
    id: stage.id,
    label: stage.label,
    state: stage.state,
  }));
  const notes = stages.filter((stage) => stage.note !== undefined);

  return (
    <div className={cn('flex flex-col gap-2', className)}>
      <StageBar label={label} stages={bar} />

      {stages.some((stage) => stage.at !== undefined || stage.durationMs !== undefined) ? (
        <ul className="m-0 grid list-none grid-flow-col auto-cols-fr gap-1 p-0">
          {stages.map((stage) => (
            <li
              key={stage.id}
              data-stage-meta={stage.id}
              className="flex min-w-0 flex-col gap-0.5 text-xs text-neutral-600"
            >
              <span className="sr-only">{stage.label}</span>
              {stage.at === undefined ? null : (
                <time dateTime={stage.at} className="truncate font-mono">
                  {formatTaskTime(stage.at, timeZone === undefined ? {} : { timeZone })}
                </time>
              )}
              {stage.durationMs === undefined ? null : (
                <TaskDuration
                  ms={stage.durationMs}
                  kind={stage.state === 'active' ? 'elapsed' : 'total'}
                  className="truncate"
                />
              )}
            </li>
          ))}
        </ul>
      ) : null}

      {notes.map((stage) => (
        <p
          key={stage.id}
          data-stage-note={stage.id}
          className={cn(
            'text-base leading-normal',
            stage.state === 'failed' ? 'text-fail-text' : 'text-neutral-700',
          )}
        >
          {stage.label}
          {' · '}
          {stage.note}
        </p>
      ))}
    </div>
  );
}

export function recordingStageEntries(item: ActivityItem, status: TaskStatus): TaskStageEntry[] {
  const id = item.stage === null ? undefined : RECORDING_STAGE_BY_MESSAGE[item.stage];
  const pointer = id === undefined ? -1 : (RECORDING_STAGE_IDS as readonly string[]).indexOf(id);
  return recordingTaskStages(taskStageStates(RECORDING_STAGE_IDS, pointer, status).map((state) => ({ state })));
}

export function analysisStageEntries(
  currentStage: string,
  status: TaskStatus,
  events: readonly AnalysisRunEvent[],
): TaskStageEntry[] {
  const pointer = ANALYSIS_STAGE_IDS.indexOf(currentStage as (typeof ANALYSIS_STAGE_IDS)[number]);
  const states = taskStageStates(ANALYSIS_STAGE_IDS, pointer, status);
  const labels = analysisStageLabels();

  const enteredAt = new Map<string, string>();
  for (const event of events) {
    if (!enteredAt.has(event.stage)) enteredAt.set(event.stage, event.created_at);
  }

  return ANALYSIS_STAGE_IDS.map((id, index) => {
    const at = enteredAt.get(id);
    return {
      id,
      label: labels[id] ?? id,
      state: states[index] ?? 'pending',
      ...(at === undefined ? {} : { at }),
    };
  });
}

function analysisEventLabels(): Readonly<Record<AnalysisRunEventCode, ReactNode>> {
  return {
    input_validation_started: <Trans>开始校验输入文件</Trans>,
    input_verified: <Trans>输入文件校验通过</Trans>,
    parser_started: <Trans>开始解析比赛数据</Trans>,
    projection_started: <Trans>开始准备回放</Trans>,
    completed: <Trans>分析完成</Trans>,
    failed: <Trans>分析失败</Trans>,
    interrupted: <Trans>分析被中断</Trans>,
    cancelled: <Trans>分析已取消</Trans>,
  };
}

const EMPHASISED_CODES: ReadonlySet<AnalysisRunEventCode> = new Set<AnalysisRunEventCode>([
  'failed',
  'interrupted',
  'cancelled',
]);

export function analysisLogEntries(events: readonly AnalysisRunEvent[]): TaskLogEntry[] {
  const labels = analysisEventLabels();

  return events.map((event) => ({
    id: `${event.run_id}-${String(event.sequence)}`,
    at: event.created_at,
    message:
      event.detail === null || event.detail === '' ? (
        labels[event.message_code]
      ) : (
        <>
          {labels[event.message_code]}
          {' · '}
          {stripVerbatimPaths(event.detail)}
        </>
      ),
    ...(EMPHASISED_CODES.has(event.message_code) ? { emphasis: true } : {}),
  }));
}

export type TaskLogState =
  | { readonly status: 'ready'; readonly entries: readonly TaskLogEntry[] }
  | { readonly status: 'loading'; readonly stage?: ReactNode | undefined }
  | { readonly status: 'error'; readonly message: ReactNode; readonly onRetry: () => void };

export interface TaskDetailProps {
  readonly task: TaskSummary;
  readonly title?: ReactNode | undefined;
  readonly showId?: boolean | undefined;
  readonly stages?: readonly TaskStageEntry[] | undefined;
  readonly log?: TaskLogState | undefined;
  readonly facts?: readonly TaskFact[] | undefined;
  readonly artifacts?: readonly TaskArtifact[] | undefined;
  readonly links?: readonly TaskLink[] | undefined;
  readonly technicalDetails?: readonly TaskFact[] | undefined;
  readonly technicalDetailsExpanded?: boolean | undefined;
  readonly onRetry?: (() => void) | undefined;
  readonly retryPending?: boolean | undefined;
  readonly onCancel?: (() => void | Promise<unknown>) | undefined;
  readonly cancelPending?: boolean | undefined;
  readonly onDismiss?: (() => void | Promise<unknown>) | undefined;
  readonly dismissPending?: boolean | undefined;
  readonly onBack?: (() => void) | undefined;
  readonly backLabel?: ReactNode | undefined;
  readonly timeZone?: string | undefined;
  readonly className?: string | undefined;
  readonly compact?: boolean | undefined;
}

export function TaskDetail({
  task,
  title,
  showId = true,
  stages,
  log,
  facts,
  artifacts,
  links,
  technicalDetails,
  technicalDetailsExpanded = false,
  onRetry,
  retryPending = false,
  onCancel,
  cancelPending = false,
  onDismiss,
  dismissPending = false,
  onBack,
  backLabel,
  timeZone,
  className,
  compact = false,
}: TaskDetailProps) {
  const kindLabel = taskKindLabels()[task.kind];
  const hasMainBody = (stages !== undefined && stages.length > 0) || task.status === 'failed' || log !== undefined;

  return (
    <section
      data-task={task.id}
      data-task-kind={task.kind}
      data-task-status={task.status}
      aria-label={t`任务详情`}
      className={cn('flex min-h-0 flex-col bg-bg', !compact && 'overflow-hidden rounded-lg border border-divider', className)}
    >
      <header className="flex flex-none flex-wrap items-center gap-3 border-b border-divider bg-surface-chrome px-4 py-2.5">
        {onBack === undefined ? null : (
          <Button variant="ghost" size="sm" onClick={onBack} className="-ml-1.5 flex-none">
            {backLabel ?? <Trans>‹ 返回</Trans>}
          </Button>
        )}
        <h2
          className={cn('min-w-0 text-lg font-medium leading-tight text-text', compact ? 'line-clamp-2 break-words' : 'truncate')}
          {...(compact || title !== undefined ? {} : { title: task.subject })}
        >
          {title ?? (
            <>
              {kindLabel}
              {' · '}
              {task.subject}
            </>
          )}
        </h2>
        {showId ? <span className="font-mono text-xs tabular-nums text-neutral-600">{task.id}</span> : null}
        <Badge
          variant={TASK_STATUS_TAG_TONE[task.status]}
          size="sm"
          className={cn('gap-1.5 rounded-sm py-0.5 font-medium', TASK_STATUS_BADGE_CLASS[task.status])}
        >
          <StatusDot status={TASK_STATUS_DOT[task.status]} size="sm" />
          {taskStatusLabels()[task.status]}
        </Badge>

        <div className="ml-auto flex flex-wrap items-center gap-3">
          {links?.map((link) => (
            <Button key={link.id} asChild variant="ghost" size="sm">
              <a href={link.href}>{link.label}</a>
            </Button>
          ))}
          {artifacts?.map((artifact) => (
            <Button
              key={artifact.id}
              asChild
              variant="ghost"
              size="sm"
              className={cn(artifact.missing === true && 'text-fail-text')}
            >
              <a href={artifact.href}>{artifact.label}</a>
            </Button>
          ))}
          {onCancel !== undefined ? (
            <TaskCancelButton task={task} onConfirm={onCancel} pending={cancelPending} variant="secondary" />
          ) : null}
          {onDismiss !== undefined ? (
            <Button
              variant="ghost"
              size="sm"
              disabled={dismissPending}
              onClick={() => void onDismiss()}
            >
              <Trans>移除</Trans>
            </Button>
          ) : null}
          {onRetry !== undefined ? (
            <Button
              variant="primary"
              size="sm"
              disabled={retryPending}
              {...(retryPending ? { disabledReason: t`正在重新发起这条任务` } : {})}
              onClick={onRetry}
            >
              {task.status === 'cancelled' ? <Trans>重新发起</Trans> : <Trans>重试</Trans>}
            </Button>
          ) : null}
        </div>
      </header>

      <div className={cn('flex min-h-0 flex-1 flex-col overflow-y-auto', !compact && hasMainBody && 'lg:flex-row lg:overflow-hidden')}>
        {hasMainBody ? (
          <div className={cn('flex min-w-0 flex-col gap-3 p-4', !compact && 'lg:min-h-0 lg:flex-1 lg:border-r lg:border-divider')}>
            <StageTimeline
              label={t`任务阶段`}
              stages={stages ?? []}
              {...(timeZone === undefined ? {} : { timeZone })}
            />

            {task.status === 'failed' ? (
              task.failure.recovery.navigatesToDetail === true ? (
                <div
                  role="alert"
                  className="flex items-start gap-2.5 rounded-md border border-fail-border bg-fail-surface px-3.5 py-2.5 text-fail-text"
                >
                  <TriangleAlert size={18} strokeWidth={1.5} aria-hidden className="mt-0.5 flex-none text-fail" />
                  <div className="flex min-w-0 flex-1 flex-col gap-0.5 text-sm">
                    <span className="font-medium">{taskFailureLabels()[task.failure.reason]}</span>
                    {task.failure.detail === undefined ? null : (
                      <span className="break-words text-xs leading-relaxed text-fail-text [overflow-wrap:anywhere]">
                        {task.failure.detail}
                      </span>
                    )}
                    {task.failure.impact === undefined ? null : (
                      <span className="text-xs leading-relaxed text-fail-text">{task.failure.impact}</span>
                    )}
                  </div>
                </div>
              ) : (
                <Alert
                  variant="danger"
                  className="rounded-md"
                  action={{
                    label: <span className="whitespace-nowrap font-medium">{task.failure.recovery.label}</span>,
                    onAction: task.failure.recovery.onAction,
                    ...(task.failure.recovery.disabled === undefined
                      ? {}
                      : { disabled: task.failure.recovery.disabled }),
                  }}
                  {...(task.failure.impact === undefined ? {} : { detail: task.failure.impact })}
                >
                  <div className="flex flex-col gap-0.5 text-sm">
                    <span className="font-medium">{taskFailureLabels()[task.failure.reason]}</span>
                    {task.failure.detail === undefined ? null : (
                      <span className="break-words text-xs leading-relaxed text-fail-text [overflow-wrap:anywhere]">
                        {task.failure.detail}
                      </span>
                    )}
                  </div>
                </Alert>
              )
            ) : null}

            {log === undefined ? null : <StageLog log={log} {...(timeZone === undefined ? {} : { timeZone })} />}
          </div>
        ) : null}

        <div className={cn('flex w-full flex-none flex-col gap-3 p-4', !compact && hasMainBody && 'lg:min-h-0 lg:w-[var(--w-inspector-wide)] lg:overflow-y-auto')}>
          {facts === undefined || facts.length === 0 ? null : (
            <section className="flex flex-col gap-3 rounded-md border border-divider bg-bg p-3.5">
              <h3 className="font-heading text-sm font-medium text-text"><Trans>任务概览</Trans></h3>
              <dl className="m-0 flex flex-col gap-2 text-sm">
                {facts.map((fact) => (
                  <div key={fact.id} className="flex items-baseline justify-between gap-3">
                    <dt className="text-neutral-600">{fact.label}</dt>
                    <dd className="m-0 min-w-0 truncate text-end font-mono text-xs tabular-nums text-text">{fact.value}</dd>
                  </div>
                ))}
              </dl>
              {task.durationMs === undefined ? null : (
                <p className="border-t border-divider pt-2 text-xs tabular-nums text-neutral-700">
                  <TaskDuration ms={task.durationMs} status={task.status} />
                </p>
              )}
            </section>
          )}

          {facts !== undefined && facts.length > 0 ? null : task.durationMs === undefined ? null : (
            <p className="text-sm tabular-nums">
              <TaskDuration ms={task.durationMs} status={task.status} />
            </p>
          )}

          {technicalDetails === undefined || technicalDetails.length === 0 ? null : (
            <details
              open={technicalDetailsExpanded || undefined}
              className="group mt-auto flex-none overflow-hidden rounded-md border border-divider bg-neutral-100"
            >
              <summary className="flex cursor-pointer list-none items-center gap-2 px-3 py-2 text-sm transition-colors hover:bg-action-hover">
                <ChevronRight
                  size={14}
                  strokeWidth={1.5}
                  aria-hidden
                  className="flex-none transition-transform group-open:rotate-90"
                />
                <span className="font-medium text-text"><Trans>技术细节</Trans></span>
                <span className="text-xs text-neutral-600">
                  <Trans>查看诊断信息</Trans>
                </span>
              </summary>
              <dl className="m-0 flex flex-col gap-2.5 border-t border-divider px-3 py-2.5 text-xs">
                {technicalDetails.map((fact) => (
                  <div key={fact.id} className="grid grid-cols-[5rem_minmax(0,1fr)] items-start gap-3">
                    <dt className="text-neutral-600">{fact.label}</dt>
                    <dd className="m-0 min-w-0 break-all font-mono leading-normal">{fact.value}</dd>
                  </div>
                ))}
              </dl>
            </details>
          )}
        </div>
      </div>
    </section>
  );
}

function StageLog({ log, timeZone }: { readonly log: TaskLogState; readonly timeZone?: string | undefined }) {
  if (log.status === 'loading') {
    return (
      <TableSkeleton
        rows={5}
        {...(log.stage === undefined ? {} : { stage: log.stage })}
        className="min-h-0 flex-1"
      />
    );
  }

  if (log.status === 'error') {
    return (
      <Alert variant="danger" className="rounded-md" action={{ label: <Trans>重新加载</Trans>, onAction: log.onRetry }}>
        {log.message}
      </Alert>
    );
  }

  return (
    <div className={cn(
      'flex min-h-0 flex-col overflow-hidden rounded-md border border-divider bg-bg',
      log.entries.length === 0 ? 'flex-none' : 'flex-1',
    )}>
      <div className="flex h-[var(--h-thead)] flex-none items-center gap-2.5 border-b border-divider bg-surface-chrome px-3 font-heading text-xs font-medium tracking-caps text-neutral-700">
        <Trans>阶段日志</Trans>
      </div>

      {log.entries.length === 0 ? (
        <p className="px-3.5 py-4 text-sm text-neutral-600"><Trans>还没有阶段日志</Trans></p>
      ) : (
        <ol className="m-0 flex min-h-0 flex-1 list-none flex-col gap-0.5 overflow-y-auto px-1.5 py-2 font-mono text-xs leading-relaxed">
          {log.entries.map((entry) => (
            <li
              key={entry.id}
              data-emphasis={entry.emphasis === true ? 'true' : undefined}
              className={cn(
                'flex gap-3 rounded-sm px-2.5 py-1.5 transition-colors',
                entry.emphasis === true ? 'bg-accent-100 text-accent-900' : 'hover:bg-neutral-100',
              )}
            >
              <time
                dateTime={entry.at}
                className={cn(
                  'w-16 flex-none font-mono text-xs tabular-nums',
                  entry.emphasis === true ? 'text-accent-800' : 'text-neutral-600',
                )}
              >
                {formatTaskTime(entry.at, timeZone === undefined ? {} : { timeZone })}
              </time>
              <span className="min-w-0 flex-1 break-words [overflow-wrap:anywhere]">{entry.message}</span>
            </li>
          ))}
        </ol>
      )}
    </div>
  );
}

export interface TaskDetailBodyProps {
  readonly item: ActivityItem;
  readonly now?: Date | undefined;
  readonly compact?: boolean | undefined;
  readonly onBack?: (() => void) | undefined;
  readonly backLabel?: ReactNode | undefined;
  readonly onDismissed?: (() => void) | undefined;
}

export function TaskDetailBody({ item, now, compact = false, onBack, backLabel, onDismissed }: TaskDetailBodyProps) {
  const isAnalysis = item.kind === 'analysis';
  const analysis = useAnalysisRun(isAnalysis ? item.job_id : null, {
    pollWhileActiveMs: TASK_POLL_DETAIL_MS,
  });
  const exportJob = useExportJob(item.kind === 'export' ? item.job_id : null);

  const bind = useTaskActions(now === undefined ? {} : { now });
  const bound = bind(item);
  const status = taskStatusOfActivity(item.status);

  const stages =
    item.kind === 'recording'
      ? recordingStageEntries(item, status)
      : isAnalysis
        ? analysisStageEntries(
          analysis.data?.run.stage ?? item.stage ?? '',
          status,
          analysis.data?.events ?? [],
        )
        : [];

  return (
    <TaskDetail
      className={compact ? 'min-h-0 flex-1' : 'm-6 min-h-0 flex-1'}
      task={bound.summary}
      {...(item.kind === 'export' ? { title: <Trans>成片导出</Trans> } : {})}
      showId={false}
      stages={stages}
      links={bound.links.flatMap((link: TaskLink): TaskLink[] =>
        link.id !== 'detail' ? [link] : compact ? [{ ...link, label: <Trans>打开任务页</Trans> }] : [])}
      facts={detailFacts(item)}
      technicalDetails={technicalDetails(item, exportJob.data?.job.output_path ?? null)}
      technicalDetailsExpanded={item.kind === 'export'}
      compact={compact}
      {...(onBack === undefined ? {} : { onBack, backLabel })}
      {...(isAnalysis
        ? {
            log: analysis.isError
              ? {
                  status: 'error' as const,
                  message: dataErrorMessage(analysis.error) ?? t`读取阶段日志失败。`,
                  onRetry: () => void analysis.refetch(),
                }
              : analysis.data === undefined
                ? { status: 'loading' as const }
                : { status: 'ready' as const, entries: analysisLogEntries(analysis.data.events) },
          }
        : {})}
      {...(bound.onCancel === undefined ? {} : { onCancel: bound.onCancel })}
      cancelPending={bound.cancelPending}
      {...(bound.onDismiss === undefined
        ? {}
        : {
            onDismiss: () => {
              const runDismiss = bound.onDismiss;
              if (runDismiss === undefined) return;
              void runDismiss().then(() => onDismissed?.()).catch(() => undefined);
            },
          })}
      dismissPending={bound.dismissPending}
      {...(bound.restart?.label === 'restart'
        ? { onRetry: bound.restart.run, retryPending: bound.retryPending }
        : {})}
    />
  );
}

function detailFacts(item: ActivityItem): readonly TaskFact[] {
  const facts: TaskFact[] = [
    { id: 'started', label: <Trans>开始</Trans>, value: formatTaskClock(item.created_at) },
    { id: 'updated', label: <Trans>最近更新</Trans>, value: formatTaskClock(item.updated_at) },
  ];

  const progress = taskProgressOfActivity(item);
  if (progress !== undefined && progress.unit !== 'percent') {
    facts.push({ id: 'units', label: <Trans>进度</Trans>, value: formatTaskProgress(progress) });
  }
  return facts;
}

function technicalDetails(item: ActivityItem, outputPath: string | null): readonly TaskFact[] {
  const facts: TaskFact[] = [
    { id: 'locator', label: <Trans>任务编号</Trans>, value: item.id },
    {
      id: 'kind',
      label: <Trans>类型</Trans>,
      value: item.subtype === null ? item.kind : `${item.kind} · ${item.subtype}`,
    },
  ];
  if (item.job_id !== null) {
    facts.push({ id: 'job', label: <Trans>作业编号</Trans>, value: item.job_id });
  }
  if (item.context_id !== null) {
    facts.push({ id: 'context', label: <Trans>来源对象</Trans>, value: item.context_id });
  }
  if (outputPath !== null && outputPath.trim() !== '') {
    facts.push({ id: 'output-path', label: <Trans>文件路径</Trans>, value: stripVerbatimPaths(outputPath) });
  }
  return facts;
}
