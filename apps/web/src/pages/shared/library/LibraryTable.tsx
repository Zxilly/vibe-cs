/*
 * pages/library — the table half of 「02 Demo 资料库」.
 *
 * `design/data`'s `DataTable` does the drawing; this file is the wiring plus
 * the three states the brief requires of every page:
 *
 *   loading  `TableSkeleton` — bars, no invented percentage
 *   empty    `LibraryEmpty` — 「还没有比赛」 or 「没有匹配的比赛」 depending on
 *            whether a filter is what emptied it. Both carry a real recovery
 *            action, which is why `Empty.actions` is a required prop.
 *   error    a `Notice` in place, with 重试 — never a Toast (「补齐 · 规范与
 *            状态」: 「不用 Toast 承载错误」)
 *
 * ## Paging, and why the footer count is not decoration
 *
 * §10.3: 「248 行资料库分页后表里 20 行且页脚印『共 248 条』」, and 「静默截断是
 * bug」. `Pagination` prints 「共 248 条 · 第 1–20 条」 off `total`, which is the
 * *server's* count, not `rows.length` — a page that printed the length of what
 * it received would say 「共 20 条」 and be exactly the silent truncation the
 * rule is about.
 *
 * The selection bar replaces the pager while rows are selected, which is what
 * the artboard draws (it shows the accent strip, not both). The count is still
 * reachable: the toolbar's meta line carries 「248 场」.
 */

import { t } from '@lingui/core/macro';
import { Plural, Trans } from '@lingui/react/macro';
import { useEffect, useMemo, useRef, useState, type MouseEvent, type ReactNode } from 'react';

import {
  DataTable,
  Pagination,
  TableSkeleton,
  type DataTableColumn,
  type SortState,
} from '../../../design/data';
import { Alert } from '../../../design/feedback';
import type { Paginated } from '../../../shared/desktop/dto';
import type { DemoSummary } from '../../../shared/desktop/viewModels';
import { LibraryEmpty } from './LibraryEmpty';
import { isDemoAnalysable } from './libraryFormat';
import { DEMO_SELECTION_LIMIT, LIBRARY_PAGE_SIZE } from './libraryQuery';

export interface LibraryTableProps {
  readonly columns: readonly DataTableColumn<DemoSummary>[];
  readonly page: Paginated<DemoSummary> | undefined;
  readonly loading: boolean;
  readonly error: string | null;
  readonly onRetry: () => void;

  readonly hiddenColumns: ReadonlySet<string>;
  readonly sort: SortState | null;
  readonly onSortChange: (next: SortState | null) => void;

  readonly selected: ReadonlySet<string>;
  readonly onSelectedChange: (next: Set<string>) => void;

  readonly activeDemoId: string | null;
  readonly onRowActivate: (demo: DemoSummary) => void;
  /** Double-clicking a ready row opens its match workspace directly. */
  readonly onRowOpenWorkspace?: ((demo: DemoSummary) => void) | undefined;

  readonly currentPage: number;
  readonly onPageChange: (page: number) => void;

  /** Whether a filter is what emptied the table — picks the empty state. */
  readonly filtered: boolean;
  readonly onClearFilters: () => void;
  readonly emptyActions: ReactNode;
  /** `SelectionBar`, rendered instead of the pager while rows are selected. */
  readonly selectionBar: ReactNode;
}

/**
 * Container-width floors where lower-priority columns step aside so `状态` and
 * `行操作` stay visible without clipping at 1280px (684px table pane beside the
 * docked Inspector) and 768px (712px folded table pane).
 */
const HIDE_SECONDARY_COLUMNS_BELOW_PX = 760;
const HIDE_ROUNDS_COLUMN_BELOW_PX = 640;

export function LibraryTable({
  columns,
  page,
  loading,
  error,
  onRetry,
  hiddenColumns,
  sort,
  onSortChange,
  selected,
  onSelectedChange,
  activeDemoId,
  onRowActivate,
  onRowOpenWorkspace,
  currentPage,
  onPageChange,
  filtered,
  onClearFilters,
  emptyActions,
  selectionBar,
}: LibraryTableProps) {
  const containerRef = useRef<HTMLDivElement>(null);
  const [containerWidth, setContainerWidth] = useState<number | null>(null);

  useEffect(() => {
    const node = containerRef.current;
    if (node === null || typeof ResizeObserver === 'undefined') return;
    const measure = (width: number) => {
      const rounded = Math.round(width);
      if (rounded > 0) setContainerWidth((prev) => (prev === rounded ? prev : rounded));
    };
    measure(node.getBoundingClientRect().width);
    const observer = new ResizeObserver((entries) => {
      const width = entries[0]?.contentRect.width;
      if (width !== undefined) measure(width);
    });
    observer.observe(node);
    return () => {
      observer.disconnect();
    };
  }, []);

  const effectiveHiddenColumns = useMemo(() => {
    if (containerWidth === null || containerWidth >= HIDE_SECONDARY_COLUMNS_BELOW_PX) {
      return hiddenColumns;
    }
    const next = new Set(hiddenColumns);
    next.add('source');
    next.add('duration');
    if (containerWidth < HIDE_ROUNDS_COLUMN_BELOW_PX) {
      next.add('rounds');
    }
    return next;
  }, [containerWidth, hiddenColumns]);

  const rows = page?.items ?? [];
  const total = page?.total ?? 0;

  const handleTableDoubleClick = (event: MouseEvent<HTMLDivElement>) => {
    if (onRowOpenWorkspace === undefined) return;
    if (
      !(event.target instanceof Element) ||
      event.target.closest('a,button,input,label,select,textarea,[data-selection-cell]') !== null
    ) {
      return;
    }
    const rowId = event.target.closest<HTMLTableRowElement>('tr[data-row-id]')?.getAttribute('data-row-id');
    if (rowId === null || rowId === undefined) return;
    const demo = rows.find((item) => item.id === rowId);
    if (demo !== undefined && isDemoAnalysable(demo)) {
      onRowOpenWorkspace(demo);
    }
  };

  return (
    <div
      ref={containerRef}
      data-library-table
      onDoubleClick={handleTableDoubleClick}
      className="flex min-h-0 min-w-0 flex-1 flex-col"
    >
      {error === null ? null : (
        <Alert
          className="m-4"
          variant="danger"
          action={{ label: <Trans>重试</Trans>, onAction: onRetry }}
        >
          {error}
        </Alert>
      )}

      <DataTable<DemoSummary>
        className="min-h-0 flex-1 [&_tbody_tr[data-active='true']]:bg-accent-100/80 [&_tbody_tr[data-active='true']]:shadow-[inset_3px_0_0_var(--color-accent)] [&_tbody_tr[data-active='true']]:hover:bg-accent-100"
        caption={<Trans>Demo 资料库 · 表格视图</Trans>}
        columns={columns}
        rows={rows}
        rowId={(demo) => demo.id}
        rowLabel={(demo) => t`选择 ${demo.display_name}`}
        hiddenColumns={effectiveHiddenColumns}
        sort={sort}
        onSortChange={onSortChange}
        selectable
        selected={selected}
        onSelectedChange={onSelectedChange}
        selectionLimit={DEMO_SELECTION_LIMIT}
        activeRowId={activeDemoId}
        onRowActivate={(_id, demo) => {
          onRowActivate(demo);
        }}
        loading={loading}
        skeleton={<TableSkeleton rows={8} stage={<Trans>正在读取资料库</Trans>} />}
        empty={
          error !== null ? null : (
            <LibraryEmpty
              className="m-7"
              filtered={filtered}
              onClearFilters={onClearFilters}
              emptyActions={emptyActions}
            />
          )
        }
        footer={
          selected.size > 0 ? (
            selectionBar
          ) : (
            <Pagination
              page={currentPage}
              pageSize={LIBRARY_PAGE_SIZE}
              total={total}
              loading={loading}
              onPageChange={onPageChange}
              summary={<Plural value={total} other="共 # 条" />}
            />
          )
        }
      />
    </div>
  );
}
