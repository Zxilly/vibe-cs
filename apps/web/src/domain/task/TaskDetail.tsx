/*
 * Domain layer, layer 2 of 3 — the body of a task detail.
 *
 * 「补齐 · 规范与状态」draws it as 任务详情与阶段日志: a 52px header (类型 · 目标
 * 对象, the id in mono, a state tag, the source link, 打开结果), then a two-column
 * body — stage bar over 阶段日志 on the left, a 340px rail of facts on the right
 * that ends with a collapsed 「技术细节 · 查看诊断信息」 row.
 *
 * This is that body, not the page: the route, the toolbar and the surrounding
 * `Page` belong to `pages/delivery`, and this component never assumes it is
 * alone on a screen.
 *
 * ── The rule about raw stacks ──────────────────────────────────────────────
 *
 * The artboard's own annotation on the log panel reads 「用户语言；实现细节收在
 * “技术细节”里」, and phase 1's `RouteBoundary` settled the same question for
 * errors: a stack trace is not laid out on the page, because a reader who can
 * act on it does not need it printed there.
 *
 * That is enforced structurally rather than by convention — **there is no prop
 * that takes a stack**. `technicalDetails` is a list of label/value facts
 * (进程 / tick / 编码参数, exactly what the artboard names), and the failure
 * shows a closed-set reason plus the backend's own sentence. A caller holding a
 * stack has nowhere to put it, which is the point.
 *
 * ── The three states of the log ────────────────────────────────────────────
 *
 * The header renders from `task`, which the page already has; the stage log
 * arrives separately and therefore has its own three paths, each drawn by the
 * design layer rather than by hand:
 *
 *   loading  `design/data`'s `TableSkeleton` — bars and a stage name, and no
 *            percentage (「加载中 · 表格骨架（不显示虚构百分比）」)
 *   error    `design/feedback`'s `Notice`, per §4.1's 「错误就地渲染成 Notice」
 *   empty    a short message inside the log panel
 */

import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { ChevronRight, TriangleAlert } from 'lucide-react';
import type { ReactNode } from 'react';

import { TableSkeleton } from '../../design/data';
import { Alert, StatusDot } from '../../design/feedback';
import { Button, Badge, cn } from '../../design/primitives';

import { StageTimeline, type TaskStageEntry } from './StageTimeline';
import { TaskCancelButton } from './TaskCancelButton';
import { TaskDuration } from './TaskDuration';
import { taskDurationFor } from './duration';
import { formatTaskTime } from './taskClock';
import {
  TASK_STATUS_BADGE_CLASS,
  TASK_STATUS_DOT,
  TASK_STATUS_TAG_TONE,
  taskFailureLabels,
  taskKindLabels,
  taskStatusLabels,
} from './taskVocabulary';
import type { TaskArtifact, TaskFact, TaskLink, TaskLogEntry, TaskSummary } from './types';

/** The stage log, which streams in after the task record itself. */
export type TaskLogState =
  | { readonly status: 'ready'; readonly entries: readonly TaskLogEntry[] }
  | { readonly status: 'loading'; readonly stage?: ReactNode | undefined }
  | { readonly status: 'error'; readonly message: ReactNode; readonly onRetry: () => void };

export interface TaskDetailProps {
  readonly task: TaskSummary;
  /** Concise display title when the service subject is a path or locator. */
  readonly title?: ReactNode | undefined;
  /** The route toolbar already carries the locator; compact drawer detail does not. */
  readonly showId?: boolean | undefined;
  /** The stage sequence with its per-stage facts. Empty for kinds with none. */
  readonly stages?: readonly TaskStageEntry[] | undefined;
  readonly log?: TaskLogState | undefined;
  /** 用时 / 片段 / 重试 / 来源 Demo — the rail's label/value rows. */
  readonly facts?: readonly TaskFact[] | undefined;
  /** 产物链接: 「打开结果 Kael_Mirage_1v3.mp4」. */
  readonly artifacts?: readonly TaskArtifact[] | undefined;
  /** 「来源方案 #P-118」 and friends. */
  readonly links?: readonly TaskLink[] | undefined;
  /** 查看诊断信息. Facts, never a stack — see the module note. */
  readonly technicalDetails?: readonly TaskFact[] | undefined;
  /** Export details expose their output path immediately; other kinds stay compact. */
  readonly technicalDetailsExpanded?: boolean | undefined;
  readonly onRetry?: (() => void) | undefined;
  readonly retryPending?: boolean | undefined;
  readonly onCancel?: (() => void | Promise<unknown>) | undefined;
  /** The cancel request is in flight; 取消 waits instead of firing twice. */
  readonly cancelPending?: boolean | undefined;
  /** 「移除」 — dismisses a terminal task from history. */
  readonly onDismiss?: (() => void | Promise<unknown>) | undefined;
  /** The dismiss request is in flight. */
  readonly dismissPending?: boolean | undefined;
  /** Inline back button in compact drawer headers to avoid stacked header chrome. */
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
      {/* 52px header. `--h-topbar` is 56 and `--h-panel-head` is 40; this row
          holds a 19px title and a 32px button, so it takes the panel-head token
          and lets the padding carry the difference. */}
      <header className="flex flex-none flex-wrap items-center gap-3 border-b border-divider bg-surface-chrome px-4 py-2.5">
        {onBack === undefined ? null : (
          <Button variant="ghost" size="sm" onClick={onBack} className="-ml-1.5 flex-none">
            {backLabel ?? <Trans>‹ 返回</Trans>}
          </Button>
        )}
        {/* The compact panel is 380px wide and a recording's subject carries
            its clip count at the end (「录制 · Mirage 残局集锦 · 6 镜头」), so
            it wraps to a second line rather than losing its tail; the wide
            page has the room and clips with the subject as its tooltip. */}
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
        {/* `lg:min-h-0 lg:flex-1` so the stage log's own scroll engages on wide
            split layouts while narrow stacked layouts scroll as one body without
            compressing the top pane underneath 任务概览. */}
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
                  <TaskDuration value={taskDurationFor(task.durationMs, task.status)} />
                </p>
              )}
            </section>
          )}

          {facts !== undefined && facts.length > 0 ? null : task.durationMs === undefined ? null : (
            <p className="text-sm tabular-nums">
              <TaskDuration value={taskDurationFor(task.durationMs, task.status)} />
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
        /*
         * The log scrolls inside its own panel. A recording run logs one line
         * per stage per clip — six stages over a twenty-clip run is 120 lines,
         * about 3400px — and the panel is inside a 700px-tall window, so
         * without this the detail page grew a second scrollbar and the 阶段 bar
         * above it scrolled off the top.
         */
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
                  // 54.4px on the `--spacing` base; the artboard's stamp column
                  // is 56px, and the mono digits are the same width either way.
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
