/*
 * Domain layer, layer 2 of 3 — one task, as a card.
 *
 * The same shape appears twice in the reference and this component is both:
 * the 任务记录 entries of 「11 输出与任务记录」 and the 64px task rows of
 * 「01 工作台首页」. Reading the four entries the rail draws, a card is always
 *
 *   [marker] 录制 · Kael_Mirage_1v3                          #A-2481
 *            已完成 · 09:12 · 用时 6 分 41 秒 · 4 个片段
 *            ▓▓▓▓▓▓ 启动 跳转 采集 稳定 编码 发布        ← bar *or* stages
 *            查看结果 Kael_Mirage_1v3.mp4
 *
 * ── The progress rule ──────────────────────────────────────────────────────
 *
 * 「有真实分母时才用进度条，否则只给阶段名」 (「补齐 · 规范与状态」). `progress` is
 * therefore optional and its absence is a real branch, not a degraded one:
 *
 *   progress present   ProgressBar plus its readout (「62%」「2/6」「64 MB / 187 MB」)
 *   stages present     StageBar — the stage names, no number
 *   neither            nothing. A card with no denominator and no drawn stage
 *                      sequence (an export, a download) says the stage in its
 *                      status line and draws no graphic at all.
 *
 * A task that succeeded draws no bar either: the service keeps reporting the
 * final 100 (an export's ffmpeg progress, a download's byte count), but a full
 * bar under 「已完成」 says nothing the status word has not, and the cards of
 * one 已完成 group would otherwise differ in height by kind. A failed or
 * cancelled task keeps its bar — how far it got is part of the record.
 *
 * Nothing here computes a percentage from a stage index. That would be the
 * front end simulating progress, which §4.3 forbids in as many words.
 *
 * ── Actions ────────────────────────────────────────────────────────────────
 *
 * One action row, right-aligned on one baseline: navigation links first,
 * then 取消 (through `TaskCancelButton`, which confirms before it fires) and
 * the caller's 查看详情. The failed card's 重试 stays inside its Notice — that
 * is where 「每条都带一个主要恢复动作」 puts it.
 *
 * ── Failure ────────────────────────────────────────────────────────────────
 *
 * A failed task renders a `Notice`, and `Notice` requires an action; `types.ts`
 * requires a `TaskFailure` on a failed task and a `recovery` on the failure. So
 * 「每条都带一个主要恢复动作」 is checked by the compiler at the call site rather
 * than by review here.
 *
 * ── Layer ──────────────────────────────────────────────────────────────────
 *
 * Pure presentation (§2.1 rule 6): no query, no store, no `data/**`. Everything
 * it draws arrives in `task`; everything it can do arrives as a callback.
 */

import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { TriangleAlert } from 'lucide-react';
import type { ReactNode } from 'react';

import { Alert, ProgressBar, StageBar, StatusDot, type Stage } from '../../design/feedback';
import { Badge, Button, cn } from '../../design/primitives';
import { Skeleton } from '../../design/data';

import { TaskCancelButton } from './TaskCancelButton';
import { TaskDuration } from './TaskDuration';
import { taskDurationFor } from './duration';
import { formatTaskClock } from './taskClock';
import { formatTaskProgress } from './taskProgress';
import {
  TASK_STATUS_BADGE_CLASS,
  TASK_STATUS_DOT,
  taskFailureLabels,
  taskKindLabels,
  taskProgressUnitLabels,
  taskStatusLabels,
} from './taskVocabulary';
import type { TaskLink, TaskProgress, TaskSummary } from './types';

const HEADING_TAG = { 2: 'h2', 3: 'h3', 4: 'h4' } as const;

export interface TaskCardProps {
  readonly task: TaskSummary;
  /**
   * The drawn stage sequence, already labelled — build it with
   * `design/feedback`'s `recordingStages()` and `taskStageStates()`. Omitted
   * for the kinds the reference draws no bar for.
   */
  readonly stages?: readonly Stage[] | undefined;
  /** 「来源任务 #A-2481」「打开工程」 — navigation, not actions. */
  readonly links?: readonly TaskLink[] | undefined;
  /** 「取消」/「停止」. Rendered only while the task can still be stopped. */
  readonly onCancel?: (() => void | Promise<unknown>) | undefined;
  /** The cancel request is in flight; 取消 waits instead of firing twice. */
  readonly cancelPending?: boolean | undefined;
  /** 「移除」 — dismisses a terminal task from the list. */
  readonly onDismiss?: (() => void | Promise<unknown>) | undefined;
  /** The dismiss request is in flight. */
  readonly dismissPending?: boolean | undefined;
  /** 「查看详情」 — selects this task in the surface that lists it. */
  readonly onOpenDetail?: (() => void) | undefined;
  /** Lets a stamp from today drop its date. See `taskClock.ts`. */
  readonly now?: Date | undefined;
  readonly timeZone?: string | undefined;
  readonly headingLevel?: 2 | 3 | 4 | undefined;
  /** Dense summaries can omit the technical locator; detail views still carry it. */
  readonly showId?: boolean | undefined;
  /** Drawer summaries cap diagnostic prose; the detail surface keeps it complete. */
  readonly compact?: boolean | undefined;
  /**
   * How a failed task renders inside the card: `alert` draws the full danger
   * Notice inline (standalone cards), while `summary` shows a concise single
   * diagnostic line so list rows beside a detail pane or drawer don't duplicate
   * identical red error banners.
   */
  readonly inlineFailure?: 'alert' | 'summary' | undefined;
  /** Suppresses the inline recovery button when an adjacent detail pane already shows it. */
  readonly hideFailureRecovery?: boolean | undefined;
  readonly className?: string | undefined;
}

export function TaskCard({
  task,
  stages,
  links,
  onCancel,
  cancelPending = false,
  onDismiss,
  dismissPending = false,
  onOpenDetail,
  now,
  timeZone,
  headingLevel = 3,
  showId = true,
  compact = false,
  inlineFailure = 'alert',
  hideFailureRecovery = false,
  className,
}: TaskCardProps) {
  const Heading = HEADING_TAG[headingLevel];
  const kindLabel = taskKindLabels()[task.kind];
  const statusLabel = taskStatusLabels()[task.status];
  const failed = task.status === 'failed';
  const duplicateDetailFallback =
    failed && onOpenDetail !== undefined && task.failure.recovery.navigatesToDetail === true;
  const showSummaryRecovery =
    failed && inlineFailure === 'summary' && !hideFailureRecovery && !duplicateDetailFallback;

  const startedAt = formatTaskClock(task.startedAt, {
    ...(now === undefined ? {} : { now }),
    ...(timeZone === undefined ? {} : { timeZone }),
  });

  /* The metadata line, in the artboard's order: 失败原因 · 阶段 · 时刻 · 耗时 · 备注. */
  const facts: ReactNode[] = [];
  if (failed) facts.push(taskFailureLabels()[task.failure.reason]);
  if (task.stage !== undefined) facts.push(<TaskStageText stage={task.stage} />);
  facts.push(<time dateTime={task.startedAt}>{startedAt}</time>);
  if (task.durationMs !== undefined) {
    facts.push(<TaskDuration value={taskDurationFor(task.durationMs, task.status)} />);
  }
  if (task.note !== undefined) facts.push(task.note);

  return (
    <article
      data-task={task.id}
      data-task-kind={task.kind}
      data-task-status={task.status}
      data-task-density={compact ? 'compact' : 'default'}
      className={cn('flex min-w-0 flex-col gap-2', className)}
    >
      <div className="flex items-center gap-2.5">
        <Badge
          variant="neutral"
          size="sm"
          className={cn(
            'flex-none gap-1.5 rounded-sm py-0.5 font-medium',
            TASK_STATUS_BADGE_CLASS[task.status],
          )}
        >
          <StatusDot status={TASK_STATUS_DOT[task.status]} size="sm" />
          {statusLabel}
        </Badge>
        <Heading className="min-w-0 flex-1 truncate text-base leading-tight font-medium text-text">
          {kindLabel}
          {' · '}
          {task.subject}
        </Heading>
        {showId ? <span className="ml-auto flex-none font-mono text-xs tabular-nums text-neutral-600">{task.id}</span> : null}
      </div>

      <p className={cn('text-xs leading-normal tabular-nums', failed ? 'text-fail-text' : 'text-neutral-600')}>
        <Separated items={facts} />
      </p>

      {task.progress === undefined || task.status === 'succeeded'
        ? stages === undefined || stages.length === 0
          ? null
          : <StageBar label={t`任务阶段`} stages={stages} />
        : <TaskProgressRow progress={task.progress} failed={failed} />}

      {task.status === 'failed' ? (
        inlineFailure === 'summary' ? (
          task.failure.detail === undefined ? null : (
            <p className="line-clamp-2 min-w-0 break-words text-xs leading-relaxed text-fail-text [overflow-wrap:anywhere]">
              {task.failure.detail}
            </p>
          )
        ) : duplicateDetailFallback ? (
          <div
            role="alert"
            className={cn(
              'flex items-start gap-2.5 rounded-md border border-fail-border bg-fail-surface px-3 py-2 text-sm text-fail-text',
              compact && 'min-w-0',
            )}
          >
            <TriangleAlert size={16} strokeWidth={1.5} aria-hidden className="mt-0.5 flex-none text-fail" />
            <div className="min-w-0 flex-1">
              <span className={cn(compact && 'line-clamp-2 min-w-0 break-words [overflow-wrap:anywhere]')}>
                {task.failure.detail ?? taskFailureLabels()[task.failure.reason]}
              </span>
              {compact || task.failure.impact === undefined ? null : (
                <p className="mt-0.5 text-xs leading-relaxed text-fail-text">{task.failure.impact}</p>
              )}
            </div>
          </div>
        ) : (
          <Alert
            variant="danger"
            action={{
              label: task.failure.recovery.label,
              onAction: task.failure.recovery.onAction,
              ...(task.failure.recovery.disabled === undefined
                ? {}
                : { disabled: task.failure.recovery.disabled }),
            }}
            {...(compact || task.failure.impact === undefined ? {} : { detail: task.failure.impact })}
            className={cn('rounded-md', compact && 'min-w-0')}
          >
            {compact ? (
              <span className="line-clamp-2 min-w-0 break-words [overflow-wrap:anywhere]">
                {task.failure.detail ?? taskFailureLabels()[task.failure.reason]}
              </span>
            ) : (
              task.failure.detail ?? taskFailureLabels()[task.failure.reason]
            )}
          </Alert>
        )
      ) : null}

      {(task.artifacts !== undefined && task.artifacts.length > 0)
        || (links !== undefined && links.length > 0)
        || onCancel !== undefined
        || onDismiss !== undefined
        || onOpenDetail !== undefined
        || showSummaryRecovery ? (
          <div className="flex flex-wrap items-center gap-2 pt-0.5">
            {task.artifacts?.map((artifact) => (
              // A missing artifact keeps its link — 「文件不在原位」 is a record
              // that still resolves to something (the relocate flow); the
              // colour is what says the file is gone.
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
            {links?.map((link) => (
              <Button key={link.id} asChild variant="ghost" size="sm">
                <a href={link.href}>{link.label}</a>
              </Button>
            ))}
            {onCancel !== undefined || onDismiss !== undefined || onOpenDetail !== undefined || showSummaryRecovery ? (
              <span className="ml-auto flex items-center gap-2">
                {showSummaryRecovery && task.status === 'failed' ? (
                  <Button
                    variant="secondary"
                    size="sm"
                    disabled={task.failure.recovery.disabled ?? false}
                    onClick={task.failure.recovery.onAction}
                  >
                    {task.failure.recovery.label}
                  </Button>
                ) : null}
                {onCancel !== undefined ? (
                  <TaskCancelButton task={task} onConfirm={onCancel} pending={cancelPending} />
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
                {onOpenDetail !== undefined ? (
                  <Button variant="ghost" size="sm" onClick={onOpenDetail}>
                    <Trans>查看详情</Trans>
                  </Button>
                ) : null}
              </span>
            ) : null}
          </div>
        ) : null}
    </article>
  );
}

/** 「阶段 3/5 准备回放」, or just the stage name when there is no count. */
function TaskStageText({ stage }: { stage: NonNullable<TaskSummary['stage']> }) {
  const label = stage.label;

  if (stage.index === undefined || stage.count === undefined) return <>{label}</>;

  const index = stage.index;
  const count = stage.count;
  return <Trans>阶段 {index}/{count} {label}</Trans>;
}

/**
 * The bar plus its right-aligned mono readout, as drawn on the home artboard.
 * A failed task keeps the bar at the point it stopped, in the fail tone: an
 * accent bar would still read as work in progress.
 */
function TaskProgressRow({ progress, failed }: { progress: TaskProgress; failed: boolean }) {
  const readout = formatTaskProgress(progress);
  const unitLabel = taskProgressUnitLabels()[progress.unit];

  return (
    <div className="flex items-center gap-4">
      <ProgressBar
        value={progress.completed}
        max={progress.total}
        label={t`任务进度`}
        valueText={readout}
        tone={failed ? 'fail' : 'accent'}
        className="flex-1"
      />
      <span className="flex-none text-end font-mono text-sm tabular-nums">
        {readout}
        <span className="sr-only"> {unitLabel}</span>
      </span>
    </div>
  );
}

/** Joins the status line with the artboard's 「 · 」 separator. */
function Separated({ items }: { items: readonly ReactNode[] }) {
  return (
    <>
      {items.map((item, index) => (
        // The index is the identity here: these are positional fragments of one
        // sentence, not a list of things that can be reordered.
        // oxlint-disable-next-line react/no-array-index-key -- a static, never-reordered list; the position is the identity
        <span key={index}>
          {index === 0 ? null : ' · '}
          {item}
        </span>
      ))}
    </>
  );
}

/**
 * The loading row of the 任务记录 rail. `design/data`'s `Skeleton` bars, no
 * percentage — 「加载中 · 表格骨架（不显示虚构百分比）」 applies to a task list as
 * much as to a table, and a task whose record has not arrived has no stage to
 * name either.
 */
export function TaskCardSkeleton({ className }: { readonly className?: string | undefined }) {
  return (
    <div
      role="status"
      aria-busy="true"
      aria-label={t`加载后台任务`}
      className={cn(
        'flex min-w-0 flex-col gap-2.5 rounded-lg border border-divider bg-bg p-4',
        className,
      )}
    >
      <div className="flex items-center gap-2.5">
        <Skeleton width="4.25rem" className="h-5 flex-none rounded-sm" />
        <Skeleton width="46%" className="h-3.5" />
      </div>
      <Skeleton width="72%" />
    </div>
  );
}
