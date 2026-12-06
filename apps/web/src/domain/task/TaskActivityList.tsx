import { Trans } from '@lingui/react/macro';
import { useId, type ReactNode } from 'react';

import { Empty } from '../../design/data';
import { Alert } from '../../design/feedback';
import { Button, Surface, cn } from '../../design/primitives';
import type { ActivityStateFilter } from '../../shared/desktop/dto';
import type { ActivityItem } from '../../shared/desktop/viewModels';
import { TaskCard } from './TaskCard';
import { TaskCardSkeleton } from './TaskCard';
import type { useTaskActions } from './useTaskActions';

const GROUPS = [
  { id: 'active', label: <Trans>进行中</Trans>, includes: (item: ActivityItem) => !['completed', 'failed', 'cancelled'].includes(item.status) },
  { id: 'failed', label: <Trans>失败</Trans>, includes: (item: ActivityItem) => item.status === 'failed' },
  { id: 'completed', label: <Trans>已完成</Trans>, includes: (item: ActivityItem) => item.status === 'completed' },
  { id: 'cancelled', label: <Trans>已取消</Trans>, includes: (item: ActivityItem) => item.status === 'cancelled' },
] as const;

/** 「没有进行中的任务」 — the empty state names the filter that emptied it. */
function filteredEmptyTitle(filter: ActivityStateFilter) {
  switch (filter) {
    case 'active': return <Trans>没有进行中的任务</Trans>;
    case 'failed': return <Trans>没有失败的任务</Trans>;
    case 'completed': return <Trans>没有已完成的任务</Trans>;
    case 'cancelled': return <Trans>没有已取消的任务</Trans>;
  }
}

interface TaskActivityListProps {
  readonly items: readonly ActivityItem[];
  readonly total: number;
  readonly firstItem?: number;
  readonly selectedId?: string | null;
  readonly isLoading: boolean;
  readonly error: string | null;
  readonly onReload: () => void;
  readonly bind: ReturnType<typeof useTaskActions>;
  readonly onSelect: (id: string) => void;
  readonly headingLevel?: 2 | 3;
  /** True when a side detail pane is docked beside this list (suppresses duplicate retry/detail CTA on the focused row). */
  readonly hasSideDetail?: boolean | undefined;
  /** Renders an inline count line below the list. Omit when the host page already draws Pagination. */
  readonly showSummary?: boolean | undefined;
  /**
   * The state filter the list was fetched under, with the way back to 全部.
   * Absent on a surface that always shows everything (the shell drawer).
   */
  readonly filter?: { readonly state: ActivityStateFilter; readonly onClear: () => void } | undefined;
  /** Replaces the empty state when the caller's scope is narrower than a state filter (one Demo). */
  readonly empty?: ReactNode | undefined;
}

export function TaskActivityList({ items, total, firstItem = 1, selectedId, isLoading, error, onReload, bind, onSelect, filter, empty, headingLevel = 2, hasSideDetail = false, showSummary = false }: TaskActivityListProps) {
  const baseId = useId();
  const Heading = headingLevel === 2 ? 'h2' : 'h3';
  if (error !== null) {
    return <Alert variant="danger" action={{ label: <Trans>重新加载</Trans>, onAction: onReload }}>{error}</Alert>;
  }
  if (isLoading) {
    return <div className="flex flex-col gap-3">{[0, 1, 2, 3].map((index) => <TaskCardSkeleton key={index} />)}</div>;
  }
  if (items.length === 0) {
    if (empty !== undefined) return empty;
    return filter === undefined ? (
      <Empty
        title={<Trans>还没有后台任务</Trans>}
        description={<Trans>录制、导出、下载和分析开始后会出现在这里。</Trans>}
        /* Nothing to recover from: a task is started from its own workspace,
           not from the list that will later show it. */
        actions={null}
      />
    ) : (
      <Empty
        title={filteredEmptyTitle(filter.state)}
        description={<Trans>当前只显示这一状态的后台任务。</Trans>}
        actions={
          <Button variant="secondary" size="sm" onClick={filter.onClear}>
            <Trans>查看全部</Trans>
          </Button>
        }
      />
    );
  }

  return (
    <div className="flex min-w-0 flex-none flex-col gap-4 overflow-x-hidden">
      {GROUPS.map((group) => {
        const grouped = items.filter(group.includes);
        if (grouped.length === 0) return null;
        const headingId = `${baseId}-activity-group-${group.id}`;
        return (
          <Surface asChild key={group.id} className="flex flex-none flex-col overflow-hidden">
            <section aria-labelledby={headingId}>
              <Heading id={headingId} className="border-b border-divider bg-surface-chrome px-3.5 py-2 font-heading text-xs font-medium tabular-nums text-neutral-700">
                {group.label} · {grouped.length}
              </Heading>
              <ul className="m-0 list-none p-0">
                {grouped.map((item) => {
                  const bound = bind(item);
                  const focused = selectedId != null && selectedId === item.id;
                  return (
                    <Surface
                      asChild
                      key={item.id}
                      selected={focused}
                      className={cn(
                        'rounded-none border-0 border-b border-divider p-3.5 transition-colors last:border-b-0',
                        focused ? 'shadow-[inset_2px_0_0_var(--color-accent)]' : 'hover:bg-neutral-100',
                      )}
                    >
                      <li data-activity-focused={focused ? 'true' : undefined}>
                        <TaskCard
                          task={bound.summary}
                          headingLevel={headingLevel === 2 ? 3 : 4}
                          compact
                          inlineFailure="summary"
                          hideFailureRecovery={hasSideDetail && focused}
                          showId={false}
                          links={bound.links.filter((link) => link.id !== 'detail')}
                          {...(bound.onCancel === undefined ? {} : { onCancel: bound.onCancel })}
                          cancelPending={bound.cancelPending}
                          {...(bound.onDismiss === undefined ? {} : { onDismiss: bound.onDismiss })}
                          dismissPending={bound.dismissPending}
                          {...(hasSideDetail && focused ? {} : { onOpenDetail: () => onSelect(item.id) })}
                        />
                      </li>
                    </Surface>
                  );
                })}
              </ul>
            </section>
          </Surface>
        );
      })}
      {showSummary ? (
        <p className="text-xs tabular-nums text-neutral-600">
          <Trans>共 {total} 条 · 第 {firstItem}–{firstItem + items.length - 1} 条</Trans>
        </p>
      ) : null}
    </div>
  );
}
