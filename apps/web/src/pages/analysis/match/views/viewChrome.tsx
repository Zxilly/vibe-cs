/*
 * pages/match/views — the frame every one of these views is drawn in.
 *
 * 「补齐 · 比赛工作区子视图」 draws all six of its cells the same way: a bordered
 * block with a 40px head (`--h-panel-head`, §3.4) carrying a name and, on the
 * right, whatever that block can be walked into. Written once here so the nine
 * views cannot drift apart the way eighteen tabs did.
 *
 * ── The three states, once ────────────────────────────────────────────────
 *
 * Eight of the nine views read one query (`useMatchAnalysis`), so eight of them
 * have the same three states, and `useAnalysisGate` is those states:
 *
 *   loading   row-shaped `Skeleton`s. No percentage — §4.3 forbids a progress
 *             number without a real denominator, and `AnalysisRun` has none
 *             (§10.4 gap 10).
 *   404       **not an error.** `analysisIsMissing` reads the status off the
 *             `DesktopError`, and a demo that was never analysed gets
 *             `Empty preset="not-analysed"` with 「开始分析」 — the one
 *             action that fixes it — rather than a red box that hides it.
 *   failure   **never reaches a view.** A read that failed for any other
 *             reason is one fact about the whole workspace, and the shell
 *             (`MatchWorkspacePage`) renders `AnalysisFailure` in place of the
 *             body — one sentence, one frame, no Inspector, 「重新分析」 beside
 *             「重试」 — before any of the nine bodies mounts. Nine views each
 *             drawing their own red box drifted into four wordings and three
 *             left edges; the frame is the shell's so that cannot happen
 *             again. §4.1's `throwOnError: false` still holds: the recovery
 *             lands in the content column, next to the thing that failed.
 *
 * 「开始分析」 invokes the local Tauri host directly; an IPC error is rendered
 * by the mutation beside this recovery action.
 */

import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { useQueryClient } from '@tanstack/react-query';
import { LoaderCircle } from 'lucide-react';
import { useEffect, useRef, type ReactNode } from 'react';
import { useNavigate } from 'react-router-dom';

import { Empty, Skeleton } from '../../../../design/data';
import { Alert, StageBar, toast } from '../../../../design/feedback';
import { Button, cn } from '../../../../design/primitives';
import { useDemo, useStartDemoAnalysis } from '../../../../data/demos';
import { dataErrorMessage } from '../../../../data/errors';
import { invalidateMatch, useMatchAnalysis } from '../../../../data/match';
import { analysisRunIsActive, useAnalysisRun } from '../../../../data/tasks';
import { CS2_TICK_RATE } from '../../../../domain/match';
import { analysisStageEntries } from '../../../../domain/task/taskDetailModel';
import type { AnalysisWorkspace } from '../../../../shared/desktop/viewModels';
import { taskCenterPath } from '../../../../domain/task/useTaskActions';
import { RouteLink } from '../../../shared/navigation/RouteLink';
import type { MatchViewId } from '../viewContract';

/* ── the frame ───────────────────────────────────────────────────────────── */

export interface ViewFrameProps {
  readonly view: MatchViewId;
  /** `loading` / `empty` / `error` / `ready`, for tests and for bug reports. */
  readonly state?: string | undefined;
  /** Lock to the content column's viewport height (for single-table views like 玩家). */
  readonly fill?: boolean | undefined;
  readonly children: ReactNode;
}

/**
 * The content column of one view.
 *
 * Stacked multi-panel views grow naturally (`flex-none min-h-full`) so the
 * workspace's `[data-match-content]` container scrolls with full bottom padding
 * instead of crushing stacked `ViewPanel`s. Single viewport-filling views
 * (like the 玩家 scoreboard) pass `fill` so their one panel scrolls internally.
 */
export function ViewFrame({ view, state = 'ready', fill = false, children }: ViewFrameProps) {
  return (
    <section
      data-match-view={view}
      data-match-view-state={state}
      className={cn(
        'flex min-w-0 flex-col gap-4 p-4 min-[1400px]:p-6',
        fill ? 'min-h-0 flex-1' : 'min-h-full flex-none',
      )}
    >
      {children}
    </section>
  );
}

export interface ViewPanelProps {
  readonly id: string;
  readonly title: ReactNode;
  /** The artboard's second line in the head — 「含人数曲线与目标事件」. */
  readonly hint?: ReactNode | undefined;
  /** Right-aligned head slot: 「查看全部 18 条」. */
  readonly actions?: ReactNode | undefined;
  readonly children: ReactNode;
  /**
   * Take the rest of the column and scroll inside it. For a view whose body is
   * one table: a fixed cap under a 「共 10 名选手」 head showed eight rows above
   * 300px of blank column, which reads as missing data — §10.4's 永远空的列和
   * 静默截断是同一个谎. Panels stacked with others keep their own caps.
   */
  readonly fill?: boolean | undefined;
  readonly className?: string | undefined;
}

export function ViewPanel({ id, title, hint, actions, children, fill = false, className }: ViewPanelProps) {
  return (
    <section
      data-match-panel={id}
      className={cn(
        'flex min-w-0 flex-col overflow-hidden rounded-lg border border-divider bg-bg',
        fill ? 'min-h-0 flex-1' : 'flex-none',
        className,
      )}
    >
      <header className="flex min-h-[var(--h-panel-head)] flex-none flex-wrap items-center gap-3 border-b border-divider bg-surface-chrome px-3.5 py-1.5">
        <h2 className="min-w-0 break-words text-sm font-medium text-text">
          {title}
        </h2>
        {hint === undefined ? null : <p className="min-w-0 text-xs leading-normal text-neutral-600">{hint}</p>}
        {actions === undefined ? null : (
          <>
            <span className="flex-1" />
            <span className="flex min-w-0 flex-wrap items-center gap-2">{actions}</span>
          </>
        )}
      </header>
      {children}
    </section>
  );
}

/**
 * 「当前 R21」.
 *
 * The §4.4 selection, printed inside the view rather than only in the context
 * bar, so a deep link that arrives with a round selected says so next to the
 * thing that is selected — and so a test can see that a view change carried the
 * selection across (`matchWorkspace.interaction.test.tsx` reads exactly this).
 */
export function SelectedRoundLine({ round }: { readonly round: number | null }) {
  if (round === null) return null;
  return (
    <p data-match-view-context="" className="flex-none text-xs text-neutral-600">
      <Trans>当前 R{round}</Trans>
    </p>
  );
}

/* ── the number strip ────────────────────────────────────────────────────── */

export interface ViewMetric {
  readonly id: string;
  readonly label: ReactNode;
  /** Already formatted. A metric with no answer is omitted, never rendered 0. */
  readonly value: ReactNode;
  /** The qualifier under the number — 「24 回合中 22 回合有击杀」. */
  readonly detail?: ReactNode | undefined;
}

/**
 * 「回合胜负 13 - 11 · 首杀差 +4 · 高光证据 18」.
 *
 * A `<dl>` because that is what it is — a list of term/value pairs — and because
 * it gives assistive technology the pairing the visual grouping carries.
 * It wraps rather than scrolls: five short pairs at 616px (the §8 fold with a
 * docked Inspector, the narrowest this column ever is) fold onto two rows.
 */
export function MetricStrip({ metrics }: { readonly metrics: readonly ViewMetric[] }) {
  if (metrics.length === 0) return null;
  return (
    <dl data-match-metrics="" className="flex flex-wrap gap-x-8 gap-y-3 p-3.5">
      {metrics.map((metric) => (
        <div key={metric.id} data-match-metric={metric.id} className="flex min-w-0 flex-col gap-0.5">
          <dt className="text-xs text-neutral-600">{metric.label}</dt>
          <dd className="flex flex-col gap-0.5">
            <span className="font-mono text-lg tabular-nums text-accent-800">{metric.value}</span>
            {metric.detail === undefined ? null : (
              <span className="text-xs text-neutral-600">{metric.detail}</span>
            )}
          </dd>
        </div>
      ))}
    </dl>
  );
}

/* ── loading / empty / failed ────────────────────────────────────────────── */

export type ViewSkeletonLayout = 'rows' | 'overview' | 'split';

const SKELETON_ROW_WIDTHS = ['100%', '92%', '96%', '88%', '94%'] as const;

/** Layout-aware placeholders with a visible stage caption. No percentage: there is no denominator (§4.3). */
export function ViewSkeleton({
  rows = 5,
  layout = 'rows',
}: {
  readonly rows?: number;
  readonly layout?: ViewSkeletonLayout;
}) {
  const stage = (
    <p role="status" aria-busy="true" className="flex items-center gap-2 text-xs text-neutral-600">
      <LoaderCircle className="size-3.5 animate-spin text-accent" aria-hidden="true" />
      <Trans>正在读取比赛分析</Trans>
    </p>
  );

  if (layout === 'overview') {
    return (
      <div data-match-view-skeleton="" data-skeleton-layout="overview" className="flex flex-col gap-4 p-3.5">
        {stage}
        <div className="grid grid-cols-2 gap-4 sm:grid-cols-4">
          {Array.from({ length: 4 }, (_, index) => (
            <div key={index} className="flex flex-col gap-2 rounded-md border border-divider p-3">
              <Skeleton width="45%" />
              <Skeleton width="65%" className="h-5" />
              <Skeleton width="80%" />
            </div>
          ))}
        </div>
        <div className="flex flex-col gap-2 rounded-md border border-divider p-3">
          <Skeleton width="7rem" className="h-3.5" />
          <div className="grid grid-cols-6 gap-1 sm:grid-cols-12">
            {Array.from({ length: 12 }, (_, index) => (
              <Skeleton key={index} className="h-[var(--h-row)]" />
            ))}
          </div>
        </div>
        <div className="flex flex-col gap-2">
          {Array.from({ length: 3 }, (_, index) => (
            <Skeleton key={index} width={SKELETON_ROW_WIDTHS[index % SKELETON_ROW_WIDTHS.length]} className="h-[var(--h-row)]" />
          ))}
        </div>
      </div>
    );
  }

  if (layout === 'split') {
    return (
      <div data-match-view-skeleton="" data-skeleton-layout="split" className="flex flex-col gap-4 p-3.5">
        {stage}
        <div className="grid grid-cols-1 gap-4 xl:grid-cols-2">
          {Array.from({ length: 2 }, (_, index) => (
            <div key={index} className="flex flex-col gap-3 rounded-md border border-divider p-4">
              <Skeleton width="35%" className="h-3.5" />
              <Skeleton width="100%" className="h-24" />
              <Skeleton width="85%" />
              <Skeleton width="72%" />
            </div>
          ))}
        </div>
        <div className="flex flex-col gap-2">
          {Array.from({ length: 3 }, (_, index) => (
            <Skeleton key={index} width={SKELETON_ROW_WIDTHS[index % SKELETON_ROW_WIDTHS.length]} className="h-[var(--h-row)]" />
          ))}
        </div>
      </div>
    );
  }

  return (
    <div data-match-view-skeleton="" data-skeleton-layout="rows" className="flex flex-col gap-2.5 p-3.5">
      {stage}
      <Skeleton width="32%" className="h-3.5" />
      {Array.from({ length: rows }, (_, index) => (
        <Skeleton key={index} width={SKELETON_ROW_WIDTHS[index % SKELETON_ROW_WIDTHS.length]} className="h-[var(--h-row)]" />
      ))}
    </div>
  );
}

/* ── the 404 recovery ────────────────────────────────────────────────────── */

/**
 * 「这场比赛还没有分析」 and the way out of it.
 *
 * A component rather than a branch inside `useAnalysisGate` because three of the
 * nine views (回放 / 高光 / Review) are full-bleed and cannot take the gate's
 * panel framing, but must still offer the same recovery. They had each grown a
 * bare 「回到资料库开始分析」 link, which sends the user to another page to press
 * a button this page can press itself — six views offered 「开始分析」 in place
 * and three did not. One component, so that cannot drift again.
 *
 * The primary action invokes the local host and shows any mutation failure in
 * this view.
 */
export function NotAnalysedState({ demoId }: { readonly demoId: string }) {
  const navigate = useNavigate();
  const queryClient = useQueryClient();
  const tracker = useAnalysisRunTracker({
    demoId,
    isRerun: false,
    onCompleted: () => {
      void invalidateMatch(queryClient, demoId);
    },
  });
  const submitted = tracker.start.isSuccess
    && !tracker.runFailed
    && !tracker.running
    && tracker.run?.status !== 'completed';
  const busyOrSubmitted = tracker.start.isPending || tracker.running || submitted;

  const startDisabledReason = tracker.running || submitted
    ? t`正在分析，完成后这里会自动刷新`
    : tracker.lifecycle === 'missing'
      ? t`Demo 源文件缺失，请先恢复文件或在资料库重新导入`
      : undefined;

  return (
    <div className="flex flex-col gap-3 p-3.5">
      <Empty
        preset="not-analysed"
        headingLevel={3}
        actions={
          <>
            <Button
              variant="primary"
              disabled={busyOrSubmitted || tracker.lifecycle === 'missing'}
              {...(startDisabledReason === undefined ? {} : { disabledReason: startDisabledReason })}
              onClick={() => tracker.start.mutate([demoId])}
            >
              {tracker.showProgress ? (
                <LoaderCircle aria-hidden="true" className="size-3.5 shrink-0 animate-spin" />
              ) : null}
              {tracker.start.isPending
                ? <Trans>正在提交…</Trans>
                : tracker.running
                  ? <Trans>正在分析…</Trans>
                  : submitted
                    ? <Trans>分析已提交</Trans>
                    : <Trans>开始分析</Trans>}
            </Button>
            <RouteLink to={tracker.showProgress || submitted ? taskCenterPath({ demoId }) : '/library'}>
              {tracker.showProgress || submitted ? <Trans>查看分析进度</Trans> : <Trans>回到资料库</Trans>}
            </RouteLink>
          </>
        }
      />
      {submitted && !tracker.showProgress ? (
        <p role="status" className="text-base leading-normal text-neutral-700">
          <Trans>分析任务已提交，可在后台任务中查看进度。</Trans>
        </p>
      ) : null}
      <AnalysisRunFeedback demoId={demoId} tracker={tracker} isRerun={false} onGoLibrary={() => void navigate('/library')} onGoTasks={() => void navigate(taskCenterPath({ demoId }))} />
    </div>
  );
}

/* ── the shared read ─────────────────────────────────────────────────────── */

export interface AnalysisGate {
  /** Present only when the view can actually draw. */
  readonly analysis: AnalysisWorkspace | undefined;
  /** Non-null when it cannot: render this instead of the view's body. */
  readonly fallback: ReactNode | null;
  /** `loading` / `empty` / `ready`, for `ViewFrame`'s `state`. */
  readonly state: string;
  /** The match's own rate, or the CS2 default — stated, never assumed silently. */
  readonly tickRate: number;
}

/**
 * The analysis document plus the three states, for a view that needs nothing
 * else. Call it unconditionally at the top of a `Body`.
 */
export function useAnalysisGate(
  demoId: string,
  options?: { readonly layout?: ViewSkeletonLayout | undefined },
): AnalysisGate {
  const id = demoId === '' ? null : demoId;
  const query = useMatchAnalysis(id);

  const tickRate = query.data?.tick_rate ?? CS2_TICK_RATE;

  if (query.data !== undefined) {
    return { analysis: query.data, fallback: null, state: 'ready', tickRate };
  }

  if (query.isPending) {
    return {
      analysis: undefined,
      fallback: <ViewSkeleton layout={options?.layout ?? 'rows'} />,
      state: 'loading',
      tickRate,
    };
  }

  /* Any other rejection was rendered by the shell before this body mounted
     (`AnalysisFailure`), so what remains here is the 404. */
  return {
    analysis: undefined,
    state: 'empty',
    tickRate,
    fallback: <NotAnalysedState demoId={demoId} />,
  };
}

/* ── the failed read ─────────────────────────────────────────────────────── */

/** How often the demo record is re-read while a run started here is on. */
const REANALYSIS_POLL_MS = 2_000;
/** Faster stage polling for the exact run started from this panel. */
const REANALYSIS_STAGE_POLL_MS = 1_000;

export interface AnalysisFailureProps {
  /** The view the address selected; the frame is drawn under its name. */
  readonly view: MatchViewId;
  readonly title: ReactNode;
  readonly demoId: string;
  /** The rejection `useMatchAnalysis` settled on. Never a 404 — see the gate. */
  readonly error: unknown;
  readonly onRetry: () => void;
  /** True while a manual retry refetch is in flight. */
  readonly retrying?: boolean | undefined;
}

function useAnalysisRunTracker({
  demoId,
  isRerun,
  onCompleted,
}: {
  readonly demoId: string;
  readonly isRerun: boolean;
  readonly onCompleted: () => void;
}) {
  const start = useStartDemoAnalysis();
  const startedRun = start.data?.[0];
  const startedRunId = startedRun?.id ?? null;
  const runQuery = useAnalysisRun(startedRunId, { pollWhileActiveMs: REANALYSIS_STAGE_POLL_MS });
  const run = runQuery.data?.run;
  const runActive = run !== undefined
    ? analysisRunIsActive(run.status)
    : startedRun !== undefined && analysisRunIsActive(startedRun.status) && runQuery.data === undefined;
  const runFailed = run !== undefined && (run.status === 'failed' || run.status === 'interrupted');
  const demo = useDemo(demoId, {
    pollMs: (start.isSuccess && !runFailed) ? REANALYSIS_POLL_MS : false,
  });
  const lifecycle = demo.data?.lifecycle_status;
  const running = runActive || lifecycle === 'analyzing' || lifecycle === 'indexing';
  const showProgress = start.isPending || running;
  const currentStage = run?.stage ?? startedRun?.stage ?? 'validating_input';
  const progressStages = showProgress
    ? analysisStageEntries(
      currentStage,
      start.isPending || run?.status === 'queued' || (run === undefined && startedRun?.status === 'queued')
        ? 'queued'
        : 'running',
      runQuery.data?.events ?? [],
    )
    : [];
  const activeStageLabel = progressStages.find((stage) => stage.state === 'active')?.label;
  const missingSource = lifecycle === 'missing' || run?.error_code === 'input_missing';
  const startError = dataErrorMessage(start.error);

  // Re-read once per completed run (or arrival at 「已就绪」 when no run id was returned).
  const rereadFor = useRef<string | undefined>(undefined);
  const wasRunning = useRef(false);
  useEffect(() => {
    if (running) wasRunning.current = true;
    if (!start.isSuccess && !wasRunning.current) return;
    if (startedRunId !== null) {
      if (run?.status !== 'completed') return;
      if (rereadFor.current === startedRunId) return;
      rereadFor.current = startedRunId;
      onCompleted();
      return;
    }
    if (lifecycle === undefined) return;
    if (lifecycle !== 'ready') {
      rereadFor.current = undefined;
      return;
    }
    if (rereadFor.current === lifecycle) return;
    rereadFor.current = lifecycle;
    onCompleted();
  }, [lifecycle, onCompleted, run?.status, running, start.isSuccess, startedRunId]);

  const toastedRunId = useRef<string | undefined>(undefined);
  useEffect(() => {
    if (!runFailed || startedRunId === null) return;
    if (toastedRunId.current === startedRunId) return;
    toastedRunId.current = startedRunId;
    if (missingSource) {
      toast.error(
        isRerun ? t`重新分析失败：Demo 源文件不存在或已被移动` : t`分析失败：Demo 源文件不存在或已被移动`,
        { description: run.error ?? t`请恢复原位置的 Demo 文件，或在资料库重新导入。` },
      );
    } else {
      toast.error(
        isRerun ? t`重新分析未能完成` : t`分析未能完成`,
        { description: run.error ?? t`请到后台任务查看失败原因。` },
      );
    }
  }, [isRerun, missingSource, run?.error, runFailed, startedRunId]);

  const toastedStartError = useRef<unknown>(null);
  useEffect(() => {
    if (startError === null) {
      toastedStartError.current = null;
      return;
    }
    if (toastedStartError.current === start.error) return;
    toastedStartError.current = start.error;
    toast.error(isRerun ? t`没能开始重新分析` : t`没能开始分析`, { description: startError });
  }, [isRerun, start.error, startError]);

  return {
    start,
    run,
    runFailed,
    lifecycle,
    running,
    showProgress,
    progressStages,
    activeStageLabel,
    missingSource,
    startError,
  };
}

function AnalysisRunFeedback({
  demoId,
  tracker,
  isRerun,
  onGoLibrary,
  onGoTasks,
}: {
  readonly demoId: string;
  readonly tracker: ReturnType<typeof useAnalysisRunTracker>;
  readonly isRerun: boolean;
  readonly onGoLibrary: () => void;
  readonly onGoTasks: () => void;
}) {
  return (
    <>
      {tracker.showProgress ? (
        <div
          role="status"
          data-reanalysis-progress=""
          className="flex flex-col gap-2.5 rounded-md border border-accent-300 bg-accent-100/50 p-3.5"
        >
          <div className="flex items-center justify-between gap-2 text-sm">
            <span className="inline-flex items-center gap-2 font-medium text-text">
              <LoaderCircle aria-hidden="true" className="size-4 shrink-0 animate-spin text-accent" />
              {tracker.start.isPending ? (
                isRerun ? <Trans>正在提交重新分析…</Trans> : <Trans>正在提交分析…</Trans>
              ) : (
                isRerun ? <Trans>正在重新分析，完成后将自动刷新…</Trans> : <Trans>正在分析，完成后将自动刷新…</Trans>
              )}
            </span>
            {tracker.activeStageLabel === undefined ? null : (
              <span className="text-xs text-neutral-600">{tracker.activeStageLabel}</span>
            )}
          </div>
          <StageBar stages={tracker.progressStages} label={t`分析阶段`} />
        </div>
      ) : null}
      {tracker.startError === null ? null : (
        <Alert
          variant="danger"
          action={{ label: <Trans>重试</Trans>, onAction: () => tracker.start.mutate([demoId]), disabled: tracker.start.isPending }}
        >
          {isRerun
            ? <Trans>没能开始重新分析：{tracker.startError}</Trans>
            : <Trans>没能开始分析：{tracker.startError}</Trans>}
        </Alert>
      )}
      {tracker.runFailed ? (
        tracker.missingSource ? (
          <Alert
            variant="danger"
            detail={tracker.run?.error ?? t`请恢复原位置的 Demo 文件，或在资料库重新导入。`}
            action={{ label: <Trans>回到资料库</Trans>, onAction: onGoLibrary }}
          >
            {isRerun
              ? <Trans>重新分析失败：Demo 源文件不存在或已被移动。</Trans>
              : <Trans>分析失败：Demo 源文件不存在或已被移动。</Trans>}
          </Alert>
        ) : (
          <Alert
            variant="danger"
            {...(tracker.run?.error == null ? {} : { detail: tracker.run.error })}
            action={{
              label: <Trans>查看失败详情</Trans>,
              onAction: onGoTasks,
            }}
          >
            {isRerun
              ? <Trans>重新分析未能完成，请查看任务详情或重试。</Trans>
              : <Trans>分析未能完成，请查看任务详情或重试。</Trans>}
          </Alert>
        )
      ) : !tracker.running && tracker.lifecycle === 'failed' ? (
        <Alert
          variant="warning"
          action={{
            label: <Trans>查看失败详情</Trans>,
            onAction: onGoTasks,
          }}
        >
          {isRerun
            ? <Trans>上次重新分析未能完成，可查看失败原因或再次尝试。</Trans>
            : <Trans>上次分析未能完成，可查看失败原因或再次尝试。</Trans>}
        </Alert>
      ) : null}
    </>
  );
}

export function AnalysisFailure({ view, title, demoId, error, onRetry, retrying = false }: AnalysisFailureProps) {
  const navigate = useNavigate();
  const tracker = useAnalysisRunTracker({ demoId, isRerun: true, onCompleted: onRetry });
  const diagnostic = dataErrorMessage(error);

  const rerunDisabledReason = tracker.running
    ? t`正在重新分析，完成后这里会自动刷新`
    : tracker.lifecycle === 'missing'
      ? t`Demo 源文件缺失，请先恢复文件或在资料库重新导入`
      : undefined;

  return (
    <ViewFrame view={view} state="error">
      <ViewPanel id="analysis-failure" title={title}>
        <div className="flex flex-col gap-3 p-3.5">
          <Empty
            preset="error"
            headingLevel={3}
            title={<Trans>这场比赛的分析结果没能打开</Trans>}
            description={
              <>
                <Trans>
                  Demo 文件和资料库记录没有改动。重新分析会用当前版本重新生成结果并覆盖旧结果；如果只是暂时读不到，重试即可。反复失败时，到
                  <RouteLink to="/settings?section=advanced&item=diagnostics">设置与诊断</RouteLink>
                  导出诊断包。
                </Trans>
                {diagnostic === null ? null : (
                  <span className="mt-2 block font-mono text-neutral-600">{diagnostic}</span>
                )}
              </>
            }
            actions={
              <>
                <Button
                  variant="primary"
                  disabled={tracker.start.isPending || tracker.running || tracker.lifecycle === 'missing'}
                  {...(rerunDisabledReason === undefined ? {} : { disabledReason: rerunDisabledReason })}
                  onClick={() => tracker.start.mutate([demoId])}
                >
                  {tracker.showProgress ? (
                    <LoaderCircle aria-hidden="true" className="size-3.5 shrink-0 animate-spin" />
                  ) : null}
                  <Trans>重新分析</Trans>
                </Button>
                <Button
                  disabled={retrying}
                  {...(retrying ? { disabledReason: t`正在重新读取分析结果` } : {})}
                  onClick={onRetry}
                >
                  {retrying ? <LoaderCircle aria-hidden="true" className="size-3.5 shrink-0 animate-spin" /> : null}
                  {retrying ? <Trans>正在重试…</Trans> : <Trans>重试</Trans>}
                </Button>
                <RouteLink to={tracker.showProgress ? taskCenterPath({ demoId }) : '/library'}>
                  {tracker.showProgress ? <Trans>查看分析进度</Trans> : <Trans>回到资料库</Trans>}
                </RouteLink>
              </>
            }
          />
          <AnalysisRunFeedback
            demoId={demoId}
            tracker={tracker}
            isRerun
            onGoLibrary={() => void navigate('/library')}
            onGoTasks={() => void navigate(taskCenterPath({ demoId }))}
          />
        </div>
      </ViewPanel>
    </ViewFrame>
  );
}
