import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { LoaderCircle } from 'lucide-react';
import { useEffect, useRef } from 'react';

import { Alert, StageBar, toast } from '../../../../design/feedback';
import { useDemo, useStartDemoAnalysis } from '../../../../data/demos';
import { dataErrorMessage } from '../../../../data/errors';
import { analysisRunIsActive, useAnalysisRun } from '../../../../data/tasks';
import { analysisStageEntries } from '../../../../domain/task/taskDetailModel';

/** How often the demo record is re-read while a run started here is on. */
const REANALYSIS_POLL_MS = 2_000;
/** Faster stage polling for the exact run started from this panel. */
const REANALYSIS_STAGE_POLL_MS = 1_000;

export function useAnalysisRunTracker({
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

export function AnalysisRunFeedback({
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
