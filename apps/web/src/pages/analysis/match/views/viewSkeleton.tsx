import { Trans } from '@lingui/react/macro';
import { LoaderCircle } from 'lucide-react';

import { Skeleton } from '../../../../design/data';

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
