import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { useQueryClient } from '@tanstack/react-query';
import { useEffect, useRef, useState } from 'react';
import { Link } from 'react-router-dom';

import { dataErrorMessage } from '../../data/errors';
import { qk } from '../../data/keys';
import { useClearActivities, useTaskFeed } from '../../data/tasks';
import { Drawer, toast } from '../../design/feedback';
import { Button } from '../../design/primitives';
import { TaskActivityList } from './TaskActivityList';
import { TaskDetailBody } from './TaskDetailBody';
import { TASK_POLL_FEED_MS } from './taskPolling';
import { useTaskActions } from './useTaskActions';
import {
  activityStatusChanges,
  activityStatusSnapshot,
  type ActivityStatusSnapshot,
} from './activityUnread';

export interface ActivityDrawerProps {
  readonly open: boolean;
  readonly onClose: () => void;
  readonly onUnreadChange: (count: number) => void;
}

export function ActivityDrawer({ open, onClose, onUnreadChange }: ActivityDrawerProps) {
  const queryClient = useQueryClient();
  const feed = useTaskFeed({ page: 1, page_size: 50 }, { pollWhileActiveMs: TASK_POLL_FEED_MS });
  const clearActivities = useClearActivities();
  const bind = useTaskActions();
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [unread, setUnread] = useState(0);
  const previous = useRef<ActivityStatusSnapshot | null>(null);

  const items = feed.data?.items ?? [];
  const selected = items.find((item) => item.id === selectedId) ?? null;
  const summary = feed.data?.summary;
  const clearableCount = summary === undefined
    ? 0
    : summary.failed + summary.completed + summary.cancelled;

  useEffect(() => {
    if (feed.data === undefined) return;
    const hadSnapshot = previous.current !== null;
    const changes = activityStatusChanges(previous.current, feed.data.items);
    previous.current = activityStatusSnapshot(feed.data.items);
    setUnread((current) => (open ? 0 : current + changes));
    if (hadSnapshot && changes > 0) {
      void Promise.all([
        queryClient.invalidateQueries({ queryKey: qk.demos.all }),
        queryClient.invalidateQueries({ queryKey: qk.match.all }),
        queryClient.invalidateQueries({ queryKey: qk.players.all }),
        queryClient.invalidateQueries({ queryKey: qk.outputs.all }),
        queryClient.invalidateQueries({ queryKey: qk.projects.all }),
        queryClient.invalidateQueries({ queryKey: qk.history.all }),
      ]);
    }
  }, [feed.data, open, queryClient]);

  useEffect(() => {
    onUnreadChange(unread);
  }, [onUnreadChange, unread]);

  useEffect(() => {
    // oxlint-disable-next-line react/set-state-in-effect -- clears the selected activity when the drawer closes
    if (!open) setSelectedId(null);
  }, [open]);

  return (
    <Drawer
      open={open}
      title={selected === null ? <Trans>后台任务</Trans> : <Trans>任务详情</Trans>}
      onClose={onClose}
      className="border-l border-divider shadow-[var(--shadow-lg)]"
      {...(selected === null ? {} : { bodyClassName: 'p-0' })}
      footer={
        <Button asChild variant="secondary" size="sm" block>
          <Link to="/tasks" onClick={onClose} className="no-underline">
            <Trans>查看全部任务</Trans>
          </Link>
        </Button>
      }
    >
      {selected === null ? (
        <div className="flex flex-col gap-3">
          <div className="flex items-center justify-end">
            <Button
              size="sm"
              variant="ghost"
              disabled={clearableCount === 0 || clearActivities.isPending}
              disabledReason={clearActivities.isPending ? t`正在清空记录` : t`没有可清空的已结束记录`}
              onClick={() => {
                clearActivities.mutate(undefined, {
                  onSuccess: ({ cleared }) => {
                    toast.success(t`已清空 ${cleared} 条记录`);
                  },
                  onError: (error) => {
                    toast.error(t`清空记录失败`, {
                      description: dataErrorMessage(error) ?? t`请稍后重试。`,
                    });
                  },
                });
              }}
            >
              {clearActivities.isPending ? <Trans>正在清空</Trans> : <Trans>清空记录</Trans>}
            </Button>
          </div>
          <TaskActivityList
            items={items}
            total={feed.data?.total ?? 0}
            selectedId={null}
            isLoading={feed.isPending}
            error={feed.isError ? dataErrorMessage(feed.error) ?? t`读取后台任务失败。` : null}
            onReload={() => void feed.refetch()}
            bind={bind}
            onSelect={setSelectedId}
            headingLevel={3}
            showSummary
          />
        </div>
      ) : (
        <TaskDetailBody
          item={selected}
          compact
          onBack={() => setSelectedId(null)}
          backLabel={<Trans>‹ 返回后台任务</Trans>}
          onDismissed={() => setSelectedId(null)}
        />
      )}
    </Drawer>
  );
}
