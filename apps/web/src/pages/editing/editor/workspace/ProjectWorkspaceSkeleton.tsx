import { Trans } from '@lingui/react/macro';
import { LoaderCircle } from 'lucide-react';

import { dataErrorMessage } from '../../../../data/errors';
import { Empty, Skeleton } from '../../../../design/data';
import { Page, Toolbar } from '../../../../design/layout';
import { Button } from '../../../../design/primitives';
import { RouteLink } from '../../../shared/navigation/RouteLink';

export function ProjectWorkspaceCreateError({
  error,
  onRetry,
}: {
  readonly error: unknown;
  readonly onRetry: () => void;
}) {
  return (
    <Page toolbar={<Toolbar title={<Trans>作品工作区</Trans>} />}>
      <div className="p-6">
        <Empty
          headingLevel={2}
          variant="error"
          title={<Trans>没有创建作品</Trans>}
          description={dataErrorMessage(error)}
          actions={(
            <>
              <Button variant="primary" onClick={onRetry}><Trans>重试</Trans></Button>
              <RouteLink to="/projects"><Trans>返回作品列表</Trans></RouteLink>
            </>
          )}
        />
      </div>
    </Page>
  );
}

export function ProjectWorkspaceLoadError({
  fetching,
  onRetry,
}: {
  readonly fetching: boolean;
  readonly onRetry: () => void;
}) {
  return (
    <Page toolbar={<Toolbar title={<Trans>作品工作区</Trans>} />}>
      <div className="p-6">
        <Empty
          headingLevel={2}
          variant="error"
          title={<Trans>无法打开作品</Trans>}
          description={<Trans>无法读取作品数据，请重新加载。</Trans>}
          actions={(
            <>
              <Button variant="primary" disabled={fetching} onClick={onRetry}><Trans>重新加载</Trans></Button>
              <RouteLink to="/projects"><Trans>返回作品列表</Trans></RouteLink>
            </>
          )}
        />
      </div>
    </Page>
  );
}

export function ProjectWorkspaceSkeleton({ creating }: { readonly creating: boolean }) {
  const stageCaption = creating ? <Trans>正在创建作品…</Trans> : <Trans>正在加载作品…</Trans>;
  return (
    <Page className="review-workbench" scroll={false} toolbar={<Toolbar title={<Trans>作品工作区</Trans>} />}>
      <div
        className="flex min-h-0 flex-1 flex-col overflow-hidden bg-surface-chrome"
        role="status"
        aria-busy="true"
        data-project-workspace-skeleton
      >
        <div className="flex h-[var(--h-panel-head)] flex-none items-center justify-between gap-3 border-b border-divider bg-bg px-3" aria-hidden="true">
          <div className="flex items-center gap-2">
            <Skeleton width="6rem" className="h-4" />
            <Skeleton width="4rem" className="h-3" />
          </div>
          <div className="flex items-center gap-2">
            <Skeleton width="4.5rem" className="h-[var(--h-ctl-sm)] rounded-md" />
            <Skeleton width="4.5rem" className="h-[var(--h-ctl-sm)] rounded-md" />
          </div>
        </div>

        <div className="grid min-h-0 flex-1 grid-rows-[minmax(0,3fr)_minmax(0,2fr)] gap-1 bg-divider p-1">
          {/* Upper 60%: balanced 3-column NLE top row (Media | Monitor | Inspector) */}
          <div className="grid min-h-0 grid-cols-1 gap-1 md:grid-cols-[minmax(13rem,0.24fr)_minmax(0,0.52fr)_minmax(13rem,0.24fr)]">
            <div className="hidden min-h-0 flex-col overflow-hidden rounded-sm border border-divider bg-bg md:flex" aria-hidden="true">
              <div className="flex h-[var(--h-panel-head)] flex-none items-center gap-2 border-b border-divider bg-surface-chrome px-3">
                <Skeleton width="4.5rem" className="h-3" />
              </div>
              <div className="flex flex-none flex-col gap-2 border-b border-divider px-3 py-2">
                <div className="flex items-center gap-2">
                  <Skeleton width="4.5rem" className="h-[var(--h-ctl-sm)] rounded-md" />
                  <Skeleton width="3.5rem" className="h-[var(--h-ctl-sm)] rounded-md" />
                </div>
                <Skeleton className="h-[var(--h-ctl-sm)] w-full rounded-md" />
              </div>
              <div className="flex min-h-0 flex-1 flex-col divide-y divide-divider">
                {[0, 1, 2, 3].map((index) => (
                  <div key={index} className="grid h-[var(--h-row-compact)] grid-cols-[1rem_minmax(0,1fr)_auto] items-center gap-2 px-3">
                    <Skeleton className="size-3.5 rounded-sm" />
                    <Skeleton width={index % 2 === 0 ? '72%' : '56%'} className="h-3" />
                    <Skeleton width="2.25rem" className="h-3" />
                  </div>
                ))}
              </div>
            </div>

            <div className="flex min-h-0 flex-col overflow-hidden rounded-sm border border-divider bg-bg">
              <div className="flex h-[var(--h-panel-head)] flex-none items-center gap-2 border-b border-divider bg-surface-chrome px-3" aria-hidden="true">
                <Skeleton width="4.5rem" className="h-3" />
                <Skeleton width="3.5rem" className="h-3" />
              </div>
              <div className="flex min-h-0 flex-1 items-center justify-center bg-media p-4">
                <div className="flex aspect-video max-h-full w-full max-w-2xl items-center justify-center rounded-sm border border-media-divider bg-media/80 px-4">
                  <span className="inline-flex items-center gap-2 rounded-full border border-media-divider bg-media/90 px-3 py-1.5 text-xs text-on-media">
                    <LoaderCircle className="size-3.5 animate-spin" aria-hidden="true" />
                    {stageCaption}
                  </span>
                </div>
              </div>
              <div className="grid h-[var(--h-bar)] flex-none grid-cols-[minmax(0,1fr)_auto_minmax(0,1fr)] items-center gap-2 border-t border-divider bg-surface-chrome/60 px-3" aria-hidden="true">
                <div className="flex items-center gap-2">
                  <Skeleton width="4.5rem" className="h-5 rounded-sm" />
                  <Skeleton width="40%" className="h-3" />
                </div>
                <div className="flex items-center gap-1">
                  {[0, 1, 2, 3, 4].map((index) => <Skeleton key={index} className={index === 2 ? 'size-7 rounded-md' : 'size-6 rounded-sm'} />)}
                </div>
                <div className="ml-auto flex items-center gap-2">
                  <Skeleton width="5rem" className="h-5 rounded-sm" />
                </div>
              </div>
            </div>

            <div className="hidden min-h-0 flex-col overflow-hidden rounded-sm border border-divider bg-bg md:flex" aria-hidden="true">
              <div className="flex h-[var(--h-panel-head)] flex-none items-center gap-2 border-b border-divider bg-surface-chrome px-3">
                <Skeleton width="4.5rem" className="h-3" />
              </div>
              <div className="flex min-h-0 flex-1 flex-col gap-3 p-3">
                <Skeleton width="55%" className="h-4" />
                <Skeleton className="h-8 w-full rounded-md" />
                <Skeleton className="h-8 w-full rounded-md" />
                <Skeleton width="70%" className="h-3" />
              </div>
            </div>
          </div>

          {/* Lower 40%: Timeline toolbar, ruler, track headers, and clip strips */}
          <div className="flex min-h-0 flex-col overflow-hidden rounded-sm border border-divider bg-bg" aria-hidden="true">
            <div className="flex h-[var(--h-panel-head)] flex-none items-center justify-between gap-2 border-b border-divider bg-surface-chrome px-3">
              <div className="flex items-center gap-1.5">
                {[0, 1, 2, 3].map((index) => <Skeleton key={index} className="size-6 rounded-sm" />)}
              </div>
              <div className="flex items-center gap-2">
                <Skeleton width="5.5rem" className="h-3" />
                <Skeleton width="3.5rem" className="h-5 rounded-sm" />
              </div>
            </div>
            <div className="grid h-7 flex-none grid-cols-[10rem_minmax(0,1fr)] border-b border-divider bg-surface-chrome/60">
              <div className="flex items-center border-r border-divider px-3">
                <Skeleton width="4rem" className="h-3" />
              </div>
              <div className="flex items-center justify-between px-4">
                {[0, 1, 2, 3, 4].map((index) => <Skeleton key={index} width="2.5rem" className="h-2.5" />)}
              </div>
            </div>
            <div className="flex min-h-0 flex-1 flex-col divide-y divide-divider">
              <div className="grid min-h-14 flex-1 grid-cols-[10rem_minmax(0,1fr)]">
                <div className="flex items-center gap-2 border-r border-divider bg-surface-chrome/40 px-3">
                  <Skeleton width="2rem" className="h-5 rounded-sm" />
                  <Skeleton width="4.5rem" className="h-3" />
                </div>
                <div className="flex items-center gap-1.5 px-3 py-2">
                  <Skeleton width="24%" className="h-8 rounded-sm" />
                  <Skeleton width="30%" className="h-8 rounded-sm" />
                  <Skeleton width="18%" className="h-8 rounded-sm" />
                </div>
              </div>
              <div className="grid min-h-14 flex-1 grid-cols-[10rem_minmax(0,1fr)]">
                <div className="flex items-center gap-2 border-r border-divider bg-surface-chrome/40 px-3">
                  <Skeleton width="2rem" className="h-5 rounded-sm" />
                  <Skeleton width="4rem" className="h-3" />
                </div>
                <div className="flex items-center gap-2 px-3 py-2">
                  <Skeleton width="22%" className="ml-12 h-8 rounded-sm" />
                  <Skeleton width="16%" className="h-8 rounded-sm" />
                </div>
              </div>
              <div className="grid min-h-14 flex-1 grid-cols-[10rem_minmax(0,1fr)]">
                <div className="flex items-center gap-2 border-r border-divider bg-surface-chrome/40 px-3">
                  <Skeleton width="2rem" className="h-5 rounded-sm" />
                  <Skeleton width="3.5rem" className="h-3" />
                </div>
                <div className="flex items-center gap-1.5 px-3 py-2">
                  <Skeleton width="38%" className="h-8 rounded-sm" />
                  <Skeleton width="26%" className="h-8 rounded-sm" />
                </div>
              </div>
            </div>
          </div>
        </div>
      </div>
    </Page>
  );
}
