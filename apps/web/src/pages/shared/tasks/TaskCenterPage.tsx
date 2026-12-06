import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { X } from 'lucide-react';
import { useCallback, useEffect, useState } from 'react';
import { useSearchParams } from 'react-router-dom';

import { useDemo } from '../../../data/demos';
import { dataErrorMessage } from '../../../data/errors';
import { useClearActivities, useTaskFeed, type ClearableActivityState } from '../../../data/tasks';
import { Alert, Drawer, toast } from '../../../design/feedback';
import { clampPage, Empty, Pagination } from '../../../design/data';
import { Page, Toolbar, useCollapsed } from '../../../design/layout';
import { Button, Seg } from '../../../design/primitives';
import { TaskActivityList } from '../../../domain/task/TaskActivityList';
import { TaskDetailBody } from '../../../domain/task/TaskDetailBody';
import { TASK_POLL_FEED_MS } from '../../../domain/task/taskPolling';
import { TASK_CENTER_STATES, useTaskActions } from '../../../domain/task/useTaskActions';
import type { ActivityStateFilter } from '../../../shared/desktop/dto';
import { pickQueryValue } from '../navigation/routeQuery';

type TaskFilter = 'all' | ActivityStateFilter;

const TASK_FILTERS: readonly TaskFilter[] = ['all', ...TASK_CENTER_STATES];

/**
 * Two layouts, one detail body. Wide: the list beside a resident inspector,
 * which falls back to the first failed task so the panel is never blank.
 * Narrow (the ≤1100px fold): there is no room beside the list, so 查看详情
 * opens the same body in a right-hand overlay — the fold the workspace uses for
 * its Agent panel — and nothing opens until the reader asks.
 *
 * `?demo=` narrows the list to one Demo's analysis runs: links that start from
 * a single Demo (the library row and inspector, the match workspace) carry it,
 * so 「查看失败原因」 lands on that Demo's run and not on whatever else failed.
 * It is read through the existing feed query — `kind=analysis` plus the Demo
 * id, which the service writes into every analysis row's search text — and
 * the page says so above the list, with the way back to every task.
 */
function readTaskPage(value: string | null): number {
  if (value === null) return 1;
  const parsed = Number.parseInt(value, 10);
  return Number.isFinite(parsed) && parsed >= 1 ? parsed : 1;
}

export function TaskCenterPage() {
  /* The filter and page live in `?state=` and `?page=` so links from the
     library, the match workspace and the workbench open the list on the
     records they mean, and navigating into a task detail and back restores
     both filter and page. */
  const [searchParams, setSearchParams] = useSearchParams();
  const state = pickQueryValue(searchParams.get('state'), TASK_FILTERS, 'all');
  const demoId = searchParams.get('demo') || null;
  const page = readTaskPage(searchParams.get('page'));
  const demo = useDemo(demoId);
  const demoName = demo.data?.display_name ?? null;
  const setPage = useCallback((next: number, replace = false) => {
    setSearchParams((current) => {
      const params = new URLSearchParams(current);
      if (next <= 1) params.delete('page');
      else params.set('page', String(next));
      return params;
    }, { replace });
  }, [setSearchParams]);
  const setState = (next: TaskFilter) => {
    setSearchParams((current) => {
      const params = new URLSearchParams(current);
      if (next === 'all') params.delete('state');
      else params.set('state', next);
      params.delete('page');
      return params;
    }, { replace: true });
  };
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [detailDismissed, setDetailDismissed] = useState(false);
  const collapsed = useCollapsed(undefined);
  const feed = useTaskFeed({
    page,
    page_size: 20,
    ...(state === 'all' ? {} : { state }),
    ...(demoId === null ? {} : { kind: 'analysis' as const, search: demoId }),
  }, {
    pollWhileActiveMs: TASK_POLL_FEED_MS,
  });
  const bind = useTaskActions();
  const clearActivities = useClearActivities();
  const items = feed.data?.items ?? [];
  const summary = feed.data?.summary;
  const clearableState: ClearableActivityState | undefined =
    state === 'failed' || state === 'completed' || state === 'cancelled' ? state : undefined;
  const clearableCount = summary === undefined || state === 'active'
    ? 0
    : clearableState === undefined
      ? summary.failed + summary.completed + summary.cancelled
      : summary[clearableState];
  const chosen = items.find((item) => item.id === selectedId) ?? null;
  const selected = chosen ?? (collapsed || detailDismissed ? null : items.find((item) => item.status === 'failed') ?? null);
  const showAll = () => { setState('all'); setSelectedId(null); setDetailDismissed(false); };
  const showAllTasks = () => { setSearchParams(new URLSearchParams()); setSelectedId(null); setDetailDismissed(false); };
  const validPage = feed.isSuccess ? clampPage(page, feed.data.total, 20) : page;
  useEffect(() => {
    if (validPage === page) return;
    setPage(validPage, true);
    // oxlint-disable-next-line react/set-state-in-effect -- drops the selection when clamping an out-of-range page
    setSelectedId(null);
  }, [page, setPage, validPage]);

  return (
    <Page scroll={false} toolbar={<Toolbar title={<Trans>任务中心</Trans>} />} bar={
      <div className="flex flex-none flex-wrap items-center justify-between gap-3 border-b border-divider bg-surface-chrome px-4 py-2">
        <Seg<TaskFilter>
          name="task-state"
          aria-label={t`任务状态`}
          value={state}
          onChange={(next) => { setState(next); setSelectedId(null); setDetailDismissed(false); }}
          options={[
            { value: 'all', label: <Trans>全部</Trans> },
            { value: 'active', label: <Trans>进行中</Trans> },
            { value: 'failed', label: <Trans>失败</Trans> },
            { value: 'completed', label: <Trans>已完成</Trans> },
            { value: 'cancelled', label: <Trans>已取消</Trans> },
          ]}
        />
        <div className="flex items-center gap-2">
          <Button
            size="sm"
            variant="ghost"
            disabled={clearableCount === 0 || clearActivities.isPending}
            disabledReason={clearActivities.isPending ? t`正在清空记录` : t`没有可清空的已结束记录`}
            onClick={() => {
              clearActivities.mutate(clearableState, {
                onSuccess: ({ cleared }) => {
                  setSelectedId(null);
                  toast.success(t`已清空 ${cleared} 条任务记录`);
                },
                onError: (error) => {
                  toast.error(t`清空任务记录失败`, {
                    description: dataErrorMessage(error) ?? t`请稍后重试。`,
                  });
                },
              });
            }}
          >
            {clearActivities.isPending
              ? <Trans>正在清空</Trans>
              : state === 'failed'
                ? <Trans>清空失败记录</Trans>
                : <Trans>清空记录</Trans>}
          </Button>
          <Button size="sm" variant="ghost" disabled={feed.isFetching} onClick={() => void feed.refetch()}>
            {feed.isFetching ? <Trans>正在刷新</Trans> : <Trans>刷新</Trans>}
          </Button>
        </div>
      </div>
    } footer={
      feed.isPending ? null : <Pagination page={page} pageSize={20} total={feed.data?.total ?? 0}
        onPageChange={(next) => { setPage(next); setSelectedId(null); }} />
    }>
      <div className="flex min-h-0 min-w-0 flex-1 gap-4 p-4" data-task-center>
        <div className="flex min-h-0 min-w-0 flex-1 flex-col gap-3 overflow-y-auto">
          {demoId === null ? null : (
            <Alert variant="info" action={{ label: <Trans>查看全部任务</Trans>, onAction: showAllTasks }}>
              {demoName === null
                ? <Trans>只显示这个 Demo 的分析任务。</Trans>
                : <Trans>只显示「{demoName}」的分析任务。</Trans>}
            </Alert>
          )}
          <TaskActivityList
            items={items}
            total={feed.data?.total ?? 0}
            firstItem={(page - 1) * 20 + 1}
            selectedId={selected?.id ?? null}
            isLoading={feed.isPending || validPage !== page}
            error={feed.isError ? dataErrorMessage(feed.error) ?? t`读取任务失败` : null}
            onReload={() => void feed.refetch()}
            bind={bind}
            onSelect={(id) => {
              setSelectedId(id);
              setDetailDismissed(false);
            }}
            hasSideDetail={!collapsed && selected !== null}
            {...(state === 'all' ? {} : { filter: { state, onClear: showAll } })}
            {...(demoId === null ? {} : {
              empty: (
                <Empty
                  title={state === 'all'
                    ? <Trans>这个 Demo 还没有分析任务</Trans>
                    : <Trans>这个 Demo 没有符合当前状态的分析任务</Trans>}
                  actions={
                    <Button variant="secondary" size="sm" onClick={showAllTasks}>
                      <Trans>查看全部任务</Trans>
                    </Button>
                  }
                />
              ),
            })}
          />
        </div>
        {collapsed ? (
          <Drawer
            open={chosen !== null}
            title={<Trans>任务详情</Trans>}
            onClose={() => setSelectedId(null)}
            width="wide"
            bodyClassName="p-0"
          >
            {chosen === null ? null : (
              <TaskDetailBody item={chosen} compact onDismissed={() => setSelectedId(null)} />
            )}
          </Drawer>
        ) : selected === null ? null : (
          <aside className="flex w-[var(--w-inspector)] flex-none flex-col overflow-hidden rounded-lg border border-divider bg-bg" aria-label={t`任务详情`}>
            <div className="flex h-[var(--h-panel-head)] flex-none items-center justify-between border-b border-divider bg-surface-chrome px-3">
              <span className="font-heading text-sm font-medium text-text">
                <Trans>任务详情</Trans>
              </span>
              <Button
                size="sm"
                variant="ghost"
                icon
                aria-label={t`关闭任务详情`}
                onClick={() => {
                  setSelectedId(null);
                  setDetailDismissed(true);
                }}
              >
                <X className="size-4" aria-hidden="true" />
              </Button>
            </div>
            <div className="min-h-0 flex-1 overflow-y-auto">
              <TaskDetailBody item={selected} compact onDismissed={() => setSelectedId(null)} />
            </div>
          </aside>
        )}
      </div>
    </Page>
  );
}
