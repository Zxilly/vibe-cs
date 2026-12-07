/*
 * pages/library — the card half, `?view=card`.
 *
 * 「补齐 · 暗色与其余页面」 draws it: a three-column grid, each card carrying the
 * match name and the score on one baseline, 「Mirage · 08-14 · 24 回合」 under it,
 * the status tags, and a summary line. The selected card takes the accent
 * border and the accent-100 ground the table's active row takes.
 *
 * Three of the drawn card's lines cannot be filled from `DemoSummary` and are
 * therefore absent rather than faked: 「Kael 27-14 · 7 条高光」 needs per-player
 * stats and a highlight count, and 「分析中 62%」 needs a denominator
 * `AnalysisRun` does not have (§4.3: 前端不模拟进度). What the card does show —
 * name, score, map, date, rounds, status — is on the wire.
 *
 * Density: the grid is `auto-fill` at a `--w-panel` minimum, so it is three
 * columns at 1920 and one or two at the 996px fold, and the *page body* scrolls
 * — the grid never grows its own horizontal scrollbar (§10.3: 横向滚动必须发生
 * 在容器内部).
 */

import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { MoreHorizontal } from 'lucide-react';
import type { ReactNode } from 'react';

import { Pagination, Skeleton } from '../../../design/data';
import { Alert } from '../../../design/feedback';
import { CARD_LIST_GAP_CLASS, Blueprint, OverflowMenu, type OverflowMenuItem } from '../../../design/layout';
import { Surface, cn } from '../../../design/primitives';
import type { Paginated } from '../../../shared/desktop/dto';
import type { DemoSummary } from '../../../shared/desktop/viewModels';
import { DemoStatusMark } from './DemoStatusMark';
import { LibraryEmpty } from './LibraryEmpty';
import {
  formatMapName,
  formatMatchDate,
  formatRounds,
  formatScore,
  isDemoAnalysable,
  EMPTY_CELL,
} from './libraryFormat';
import { LIBRARY_PAGE_SIZE } from './libraryQuery';

export interface LibraryCardsProps {
  readonly page: Paginated<DemoSummary> | undefined;
  readonly loading: boolean;
  readonly error: string | null;
  readonly onRetry: () => void;
  readonly activeDemoId: string | null;
  readonly onActivate: (demo: DemoSummary) => void;
  readonly onOpenWorkspace?: ((demo: DemoSummary) => void) | undefined;
  readonly currentPage: number;
  readonly onPageChange: (nextPage: number) => void;
  readonly filtered: boolean;
  readonly onClearFilters: () => void;
  readonly emptyActions: ReactNode;
  readonly cardMenuItems?: ((demo: DemoSummary) => readonly OverflowMenuItem[]) | undefined;
}

export function LibraryCards({
  page,
  loading,
  error,
  onRetry,
  activeDemoId,
  onActivate,
  onOpenWorkspace,
  currentPage,
  onPageChange,
  filtered,
  onClearFilters,
  emptyActions,
  cardMenuItems,
}: LibraryCardsProps) {
  const rows = page?.items ?? [];
  const total = page?.total ?? 0;

  return (
    <div data-library-cards className="flex min-h-0 min-w-0 flex-1 flex-col">
      <div className="min-h-0 flex-1 overflow-y-auto p-6">
        {error === null ? null : (
          <Alert
            className="mb-3"
            variant="danger"
            action={{ label: <Trans>重试</Trans>, onAction: onRetry }}
          >
            {error}
          </Alert>
        )}

        {loading ? (
          <div
            data-library-cards-loading
            role="region"
            aria-label={t`Demo 资料库 · 卡片视图`}
            aria-busy="true"
            className="flex flex-col gap-3"
          >
            <p role="status" className="text-xs text-neutral-600">
              <Trans>正在读取资料库</Trans>
            </p>
            <div
              aria-hidden="true"
              className={cn(
                'grid grid-cols-[repeat(auto-fill,minmax(min(100%,var(--w-panel)),1fr))]',
                CARD_LIST_GAP_CLASS,
              )}
            >
              {CARD_SKELETON_WIDTHS.map((titleWidth, index) => (
                // oxlint-disable-next-line react/no-array-index-key -- a static, never-reordered list; the position is the identity
                <DemoCardSkeleton key={index} titleWidth={titleWidth} />
              ))}
            </div>
          </div>
        ) : null}

        {!loading && error === null && rows.length === 0 ? (
          <LibraryEmpty filtered={filtered} onClearFilters={onClearFilters} emptyActions={emptyActions} />
        ) : null}

        {/* The grid's accessible name is what tells a screen-reader user which
            of the two §7 views they are in; the table's equivalent is
            `DataTable`'s visually hidden `<caption>`. */}
        {loading ? null : (
          <ul
            aria-label={t`Demo 资料库 · 卡片视图`}
            className={cn('grid grid-cols-[repeat(auto-fill,minmax(min(100%,var(--w-panel)),1fr))]', CARD_LIST_GAP_CLASS)}
          >
            {rows.map((demo) => (
              <li key={demo.id}>
                <DemoCard
                  demo={demo}
                  active={demo.id === activeDemoId}
                  onActivate={() => {
                    onActivate(demo);
                  }}
                  onOpenWorkspace={
                    onOpenWorkspace !== undefined && isDemoAnalysable(demo)
                      ? () => onOpenWorkspace(demo)
                      : undefined
                  }
                  menuItems={cardMenuItems?.(demo)}
                />
              </li>
            ))}
          </ul>
        )}
      </div>

      <Pagination
        page={currentPage}
        pageSize={LIBRARY_PAGE_SIZE}
        total={total}
        loading={loading}
        onPageChange={onPageChange}
      />
    </div>
  );
}

const CARD_SKELETON_WIDTHS = ['64%', '56%', '70%', '58%', '66%', '52%'] as const;

function DemoCardSkeleton({ titleWidth }: { titleWidth: string }) {
  return (
    <Surface
      data-demo-card-skeleton
      padding="md"
      className="flex w-full flex-col gap-2.5"
    >
      <div className="flex items-baseline justify-between gap-3">
        <Skeleton width={titleWidth} className="h-4" />
        <Skeleton width="3.5rem" className="h-3.5 flex-none" />
      </div>
      <div className="flex items-center gap-2">
        <Skeleton width="74%" />
      </div>
      <div className="flex items-center gap-2 pt-0.5">
        <Skeleton width="4.5rem" className="h-5 rounded-sm" />
      </div>
    </Surface>
  );
}

function DemoCard({
  demo,
  active,
  onActivate,
  onOpenWorkspace,
  menuItems,
}: {
  demo: DemoSummary;
  active: boolean;
  onActivate: () => void;
  onOpenWorkspace?: (() => void) | undefined;
  menuItems?: readonly OverflowMenuItem[] | undefined;
}) {
  const score = formatScore(demo);
  const mapLabel = formatMapName(demo.map_name);

  return (
    <Surface
      asChild
      interactive
      selected={active}
      padding="md"
      className={cn(
        'relative flex w-full flex-col gap-2.5 text-left',
        active ? 'ring-1 ring-accent/25' : 'hover:border-neutral-500',
      )}
    >
      <Blueprint as="div">
        <button
          type="button"
          data-demo-card={demo.id}
          aria-current={active ? 'true' : undefined}
          aria-label={t`打开 ${demo.display_name} 的详情`}
          onClick={onActivate}
          onDoubleClick={onOpenWorkspace}
          className="flex w-full flex-col gap-2.5 text-left focus-visible:outline-none after:absolute after:inset-0 after:rounded-lg"
        >
          <span className={cn('flex items-baseline justify-between gap-2.5', menuItems !== undefined && menuItems.length > 0 && 'pr-9')}>
            <span className="min-w-0 truncate font-heading text-base font-medium text-text" title={demo.display_name}>
              {demo.display_name}
            </span>
            {score === EMPTY_CELL ? (
              <span className="flex-none font-mono text-xs tabular-nums text-neutral-500">
                {score}
              </span>
            ) : (
              <span
                className={cn(
                  'flex-none rounded-sm border px-1.5 py-0.5 font-mono text-xs font-medium tabular-nums',
                  active
                    ? 'border-accent-300 bg-bg/80 text-accent-800'
                    : 'border-divider/80 bg-surface-chrome text-text',
                )}
              >
                {score}
              </span>
            )}
          </span>

          <span className="flex flex-wrap items-center gap-x-1.5 gap-y-0.5 text-xs tabular-nums text-neutral-600">
            <span className="font-medium text-neutral-700" title={demo.map_name}>{mapLabel}</span>
            <span>·</span>
            <span>{formatMatchDate(demo.match_date)}</span>
            {demo.total_rounds > 0 ? (
              <>
                <span>·</span>
                <span><Trans>{formatRounds(demo.total_rounds)} 回合</Trans></span>
              </>
            ) : null}
          </span>

          <span className="flex items-center gap-2 border-t border-divider/50 pt-2">
            <DemoStatusMark demo={demo} />
          </span>
        </button>

        {menuItems !== undefined && menuItems.length > 0 ? (
          <span
            className="absolute top-2.5 right-2.5 z-10"
            onClick={(event) => event.stopPropagation()}
            onKeyDown={(event) => event.stopPropagation()}
          >
            <OverflowMenu
              label={t`更多操作：${demo.display_name}`}
              iconOnly
              triggerLabel={<MoreHorizontal className="size-4" aria-hidden="true" />}
              triggerClassName="rounded-md hover:bg-action-hover"
              items={menuItems}
            />
          </span>
        ) : null}
      </Blueprint>
    </Surface>
  );
}
