/*
 * pages/ — 比赛历史与 Steam 下载, embedded at `/library?view=steam`.
 *
 * ── The artboard ───────────────────────────────────────────────────────────
 *
 * 「补齐 · 暗色与其余页面」 draws it as a 944 × 560 panel: a 48px head
 * (「比赛历史 · Steam · 上次同步 08-15 08:40」, then 「Steam 设置」 and
 * 「同步最近比赛」), a 42px filter strip carrying four state counts and the note
 * 「同步 Steam 竞技比赛」, the table, and an accent-100
 * selection bar with 「下载后自动分析」 and 「下载选中的 2 场」. Promoted to a route,
 * the head becomes the `Toolbar` and the strip becomes `Page`'s `bar` slot.
 *
 * ── The read ───────────────────────────────────────────────────────────────
 *
 * `data/history.ts` (`useMatchHistory` / `useActiveMatchDownloads`) and the
 * `history` namespace in `data/keys.ts`. Both were missing when this page was
 * first built, which is why it shipped with a hard-coded empty list; the seam
 * exists now and the page reads the service like every other §7 page.
 *
 * The state counts are labelled 本页. The service pages the list, so a
 *     count over the rows on screen is a count of the page — printing it as a
 *     corpus total is precisely the silent-truncation bug §10.3 rules out. The
 *     corpus total is the server's own, printed beside it and in the footer.
 */

import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { useQueryClient } from '@tanstack/react-query';
import { useEffect, useRef, useState, type ReactNode } from 'react';
import { useNavigate } from 'react-router-dom';

import { dataErrorMessage, toDataError } from '../../../../data/errors';
import {
  invalidateAfterMatchDownload,
  useActiveMatchDownloads,
  useCancelMatchDownload,
  useDownloadMatchDemo,
  useMatchHistory,
  useSyncMatchHistory,
} from '../../../../data/history';
import { Empty, Pagination, TableSkeleton } from '../../../../design/data';
import { Alert } from '../../../../design/feedback';
import { Page, SelectionBar, Toolbar } from '../../../../design/layout';
import { Button, Badge } from '../../../../design/primitives';
import type { MatchHistoryItem } from '../../../../shared/desktop/dto';
import { RouteLink } from '../../navigation/RouteLink';
import { MatchHistoryTable } from './MatchHistoryTable';
import { DEMO_RETENTION_DAYS, isDownloadable, matchHistoryCounts, matchHistoryState } from './matchHistoryRows';
import { formatSyncedAt, latestSyncedAt } from './matchHistorySync';

/** 42px rows, and the artboard's panel shows about a dozen at a time. */
const HISTORY_PAGE_SIZE = 50;

/** How often the active downloads are re-read while any is in flight. Only the
 *  job list moves at this cadence — the match table is left alone until a job
 *  actually finishes, which is what `invalidateAfterMatchDownload` is for. */
const DOWNLOAD_POLL_MS = 2_000;

export interface HistoryWorkspaceProps {
  readonly embedded?: boolean | undefined;
  readonly onReturnToLibrary?: (() => void) | undefined;
}

interface DownloadFailure {
  readonly item: MatchHistoryItem;
  readonly reason: string;
}

export function HistoryWorkspace({ embedded = false, onReturnToLibrary }: HistoryWorkspaceProps) {
  const navigate = useNavigate();
  const queryClient = useQueryClient();

  /* Selection is genuinely page-local: it is a staging area for one download
     batch, not an address anybody would share. Compare `/players`, where the
     compared pair *is* shareable and therefore lives in the URL. */
  const [selected, setSelected] = useState<ReadonlySet<string>>(new Set());
  const [page, setPage] = useState(1);
  const [pendingMatchIds, setPendingMatchIds] = useState<ReadonlySet<string>>(new Set());
  const [downloadFailures, setDownloadFailures] = useState<readonly DownloadFailure[]>([]);

  const history = useMatchHistory({ page, page_size: HISTORY_PAGE_SIZE });
  const rows: readonly MatchHistoryItem[] = history.data?.items ?? [];
  const total = history.data?.total ?? 0;

  /* The job list is polled while anything is in flight and left alone
     otherwise; the match table is never on this cadence. */
  const downloads = useActiveMatchDownloads({ pollWhileActiveMs: DOWNLOAD_POLL_MS });
  const active = downloads.data ?? [];
  const activeCount = active.length;

  const sync = useSyncMatchHistory();
  const download = useDownloadMatchDemo();
  const cancel = useCancelMatchDownload();

  useDownloadCompletion(activeCount, () => void invalidateAfterMatchDownload(queryClient));

  // oxlint-disable-next-line react/purity -- relative dates read the clock at render, as they always have
  const stateOptions = { now: new Date() };
  const counts = matchHistoryCounts(rows, stateOptions);
  const syncedAt = latestSyncedAt(rows);

  /* The download actions are blocked by the same thing every other write on
     every other page is blocked by, and they say so with the same sentence. */
  const selectedRows = rows.filter((row) => selected.has(row.id) && isDownloadable(matchHistoryState(row, stateOptions)));
  const selectedIds = new Set(selectedRows.map((row) => row.id));

  /**
   * Queues one download per match via `Promise.allSettled` so no batch error is
   * overwritten by a later settlement, and guards each row against duplicate clicks.
   */
  const startDownloads = (items: readonly MatchHistoryItem[], clearSelection = false): void => {
    const targets = items.filter((item) => !pendingMatchIds.has(item.match_id));
    if (targets.length === 0) return;

    sync.reset();
    cancel.reset();
    download.reset();
    setDownloadFailures((current) =>
      current.filter((entry) => !targets.some((target) => target.match_id === entry.item.match_id)),
    );
    if (clearSelection) setSelected(new Set());

    const targetIds = new Set(targets.map((item) => item.match_id));
    setPendingMatchIds((current) => new Set([...current, ...targetIds]));

    void Promise.allSettled(
      targets.map(async (item) => {
        await download.mutateAsync(item.match_id);
        return item;
      }),
    ).then((results) => {
      const failures: DownloadFailure[] = [];
      results.forEach((result, index) => {
        if (result.status === 'rejected') {
          const item = targets[index];
          if (item !== undefined) {
            failures.push({
              item,
              reason: dataErrorMessage(result.reason) ?? t`下载请求失败`,
            });
          }
        }
      });
      if (failures.length > 0) {
        setDownloadFailures((current) => {
          const remaining = current.filter(
            (entry) => !failures.some((failure) => failure.item.match_id === entry.item.match_id),
          );
          return [...remaining, ...failures];
        });
      }
      setPendingMatchIds((current) => {
        const next = new Set(current);
        for (const id of targetIds) next.delete(id);
        return next;
      });
    });
  };

  /* `MatchHistoryItem` carries no job id, so 「取消」 has to find the job that
     belongs to the row. When the active list has not arrived yet there is no id
     to cancel with, and the button says that rather than sending a guess. */
  const jobIdFor = (item: MatchHistoryItem): string | undefined =>
    active.find((job) => job.match_record_id === item.id)?.id;

  const readFailure = toDataError(history.error, t`比赛历史读取失败`);
  const steamConfigurationMissing = readFailure?.code === 'dependency_unavailable';
  const syncError = dataErrorMessage(sync.error);
  const cancelError = dataErrorMessage(cancel.error);
  const writeError = syncError ?? cancelError;

  const triggerSync = () => {
    cancel.reset();
    download.reset();
    setDownloadFailures([]);
    sync.mutate();
  };

  const toolbarActions = [
    ...(embedded && onReturnToLibrary !== undefined
      ? [{
          id: 'library',
          label: <Trans>返回 Demo 资料库</Trans>,
          onSelect: onReturnToLibrary,
          control: <Button variant="ghost" onClick={onReturnToLibrary}><Trans>返回 Demo 资料库</Trans></Button>,
        }]
      : []),
    {
      id: 'steam-settings',
      label: <Trans>Steam 设置</Trans>,
      onSelect: () => void navigate('/settings?section=files&item=steam'),
      control: (
        <Button asChild variant="ghost">
          <RouteLink to="/settings?section=files&item=steam" className="no-underline">
            <Trans>Steam 设置</Trans>
          </RouteLink>
        </Button>
      ),
    },
  ];

  return (
    <HistoryFrame
      embedded={embedded && onReturnToLibrary === undefined}
      scroll={false}
      toolbar={
        <Toolbar
          height={embedded && onReturnToLibrary === undefined ? 'bar' : 'topbar'}
          title={embedded && onReturnToLibrary !== undefined ? <Trans>Steam 下载</Trans> : <Trans>比赛历史</Trans>}
          meta={
            syncedAt === null ? null : (
              <Trans>Steam · 上次同步 {formatSyncedAt(syncedAt)}</Trans>
            )
          }
          inlineActionsWhenCollapsed={1}
          actions={toolbarActions}
          primary={
            <Button
              variant={selectedRows.length === 0 ? 'primary' : 'secondary'}
              onClick={triggerSync}
              {...(sync.isPending ? { disabled: true } : {})}
            >
              {sync.isPending ? <Trans>正在同步…</Trans> : <Trans>同步最近比赛</Trans>}
            </Button>
          }
        />
      }
      bar={
        <div className="flex flex-wrap items-center gap-2.5 border-b border-divider bg-surface px-6 py-2.5">
          {/* Tallies, so every one is `neutral`: an accent chip in the bar
              slot reads as the selected item of a filter row. Only 「下载中」
              below is a live state and keeps the accent. */}
          {history.data === undefined ? null : (
            <>
              <Badge variant="neutral">
                <Trans>全部 {total}</Trans>
              </Badge>
              <Badge variant="neutral">
                <Trans>本页未下载 {counts.available}</Trans>
              </Badge>
              <Badge variant="neutral">
                <Trans>本页已入库 {counts.downloaded}</Trans>
              </Badge>
              <Badge variant="neutral">
                <Trans>本页已过期 {counts.expired}</Trans>
              </Badge>
            </>
          )}
          {activeCount === 0 ? null : (
            <Badge variant="accent">
              <Trans>下载中 {activeCount}</Trans>
            </Badge>
          )}
        </div>
      }
      footer={
        selectedRows.length > 0 ? (
          <SelectionBar
            summary={<Trans>已选 {selectedRows.length} 场</Trans>}
            primary={
              <Button
                variant="primary"
                size="sm"
                onClick={() => startDownloads(selectedRows, true)}
              >
                <Trans>下载选中的 {selectedRows.length} 场</Trans>
              </Button>
            }
          >
            <Button variant="ghost" size="sm" onClick={() => setSelected(new Set())}>
              <Trans>取消选择</Trans>
            </Button>
          </SelectionBar>
        ) : history.data === undefined ? null : (
          <Pagination
            page={page}
            pageSize={HISTORY_PAGE_SIZE}
            total={total}
            onPageChange={(next) => { setSelected(new Set()); setPage(next); }}
            summary={<Trans>共 {total} 场对局</Trans>}
          />
        )
      }
    >
      <div data-steam-library={embedded ? '' : undefined} className="flex min-h-0 min-w-0 flex-1 flex-col gap-5 p-6">
        {readFailure === null ? null : (
          <Alert
            variant="danger"
            action={
              steamConfigurationMissing
                ? {
                    label: <Trans>打开 Steam 设置</Trans>,
                    onAction: () => void navigate('/settings?section=files&item=steam'),
                  }
                : { label: <Trans>重试</Trans>, onAction: () => void history.refetch() }
            }
            detail={
              steamConfigurationMissing
                ? <Trans>填写 Steam ID、API 密钥、验证码和最近分享代码后再同步。</Trans>
                : <Trans>请重试，或检查 Steam 连接设置。</Trans>
            }
          >
            {steamConfigurationMissing
              ? <Trans>还没有配置 Steam 比赛历史。</Trans>
              : <Trans>比赛历史没能读出来：{readFailure.message}</Trans>}
          </Alert>
        )}

        {writeError === null ? null : (
          <Alert
            variant="danger"
            onDismiss={() => {
              sync.reset();
              cancel.reset();
            }}
            action={{
              label: <Trans>去设置检查 Steam 连接</Trans>,
              onAction: () => void navigate('/settings?section=files&item=steam'),
            }}
            detail={<Trans>请重试；若仍失败，请检查 Steam 连接设置。</Trans>}
          >
            <Trans>这次操作没有成功：{writeError}</Trans>
          </Alert>
        )}

        {downloadFailures.length === 0 ? null : (
          <Alert
            variant="danger"
            onDismiss={() => setDownloadFailures([])}
            action={{
              label: <Trans>重试失败项</Trans>,
              disabled: pendingMatchIds.size > 0,
              onAction: () => startDownloads(downloadFailures.map((entry) => entry.item)),
            }}
            {...(downloadFailures.length > 1
              ? {
                  detail: (
                    <ul className="mt-1 flex flex-col gap-0.5 text-xs">
                      {downloadFailures.map((entry) => (
                        <li key={entry.item.match_id}>
                          {entry.item.map_name ?? entry.item.match_id}：{entry.reason}
                        </li>
                      ))}
                    </ul>
                  ),
                }
              : {})}
          >
            {downloadFailures.length === 1
              ? <Trans>下载没有成功：{downloadFailures[0]!.reason}</Trans>
              : <Trans>有 {downloadFailures.length} 场对局未能加入下载队列。</Trans>}
          </Alert>
        )}

        <MatchHistoryTable
          rows={rows}
          stateOptions={stateOptions}
          selected={selectedIds}
          onSelectedChange={setSelected}
          pendingMatchIds={pendingMatchIds}
          onDownload={(item) => startDownloads([item])}
          onCancel={(item) => {
            const jobId = jobIdFor(item);
            if (jobId !== undefined) {
              sync.reset();
              setDownloadFailures([]);
              cancel.mutate(jobId);
            }
          }}
          cancelDisabledReason={(item) => {
            if (cancel.isPending && cancel.variables === jobIdFor(item)) return t`正在取消下载`;
            if (downloads.isPending) return t`正在读取下载任务`;
            if (downloads.isError) return t`下载任务读取失败，请到任务中心重试`;
            if (jobIdFor(item) === undefined) return t`下载状态已变化，请同步比赛后重试`;
            return undefined;
          }}
          loading={history.isPending}
          skeleton={<TableSkeleton rows={8} stage={t`正在读取比赛历史`} className="m-4" />}
          empty={readFailure !== null ? null : (
            <Empty
              className="m-4"
              title={<Trans>还没有可显示的对局</Trans>}
              description={
                <Trans>
                  同步后，这里会列出账号最近的竞技对局。Valve 只保留大约 {DEMO_RETENTION_DAYS} 天内的回放；
                  过期对局仍会显示，但不能再下载。
                </Trans>
              }
              actions={
                <>
                  <Button variant="primary" size="sm" disabled={sync.isPending} onClick={triggerSync}>
                    {sync.isPending ? <Trans>正在同步…</Trans> : <Trans>同步最近比赛</Trans>}
                  </Button>
                  <Button asChild variant="secondary" size="sm">
                    <RouteLink to="/settings?section=files&item=steam" className="no-underline">
                      <Trans>Steam 设置</Trans>
                    </RouteLink>
                  </Button>
                </>
              }
            />
          )}
        />
      </div>
    </HistoryFrame>
  );
}

function HistoryFrame({
  embedded,
  toolbar,
  bar,
  footer,
  children,
}: {
  readonly embedded: boolean;
  readonly scroll: false;
  readonly toolbar: ReactNode;
  readonly bar: ReactNode;
  readonly footer: ReactNode;
  readonly children: ReactNode;
}) {
  if (embedded) {
    return (
      <section data-steam-library className="flex min-h-0 flex-1 flex-col">
        {toolbar}
        {bar}
        <div className="flex min-h-0 flex-1 flex-col overflow-hidden">{children}</div>
        {footer}
      </section>
    );
  }
  return <Page scroll={false} toolbar={toolbar} bar={bar} footer={footer}>{children}</Page>;
}

/**
 * Fires once when the last download leaves the active list.
 *
 * A finished job is the moment three things changed at once — the row is 已入库,
 * the task record is 已完成, and the library has a demo it did not have — and
 * nothing else tells the page about it: the completion is the *absence* of a
 * job, so there is no mutation whose `onSuccess` could carry the invalidation.
 * `data/history.ts` owns which keys that sweeps.
 */
function useDownloadCompletion(activeCount: number, onDrained: () => void): void {
  const previous = useRef(activeCount);
  /* `onDrained` is kept in a ref rather than in the dependency list: it is a
     fresh closure on every render, and the effect must run when the *count*
     changes, not when the page re-renders for an unrelated reason. */
  const handler = useRef(onDrained);
  // oxlint-disable-next-line react/refs -- latest-value ref for handlers and effects; render does not read it
  handler.current = onDrained;

  useEffect(() => {
    if (previous.current > 0 && activeCount === 0) handler.current();
    previous.current = activeCount;
  }, [activeCount]);
}
