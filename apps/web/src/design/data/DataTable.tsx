/**
 * Design system, layer 1 of 3 — the table the whole product is built on.
 *
 * It carries 资料库 / 记分板 / 证据检索 / 玩家目录 / 高光 / 比赛历史 / 对位矩阵,
 * so every decision here is copied from an artboard rather than from table-
 * component habit:
 *
 *   row height        42px, `--h-row`. 「02 Demo 资料库」writes it on every `td`
 *                     and spec §3.4 calls it "设计稿明写的密度契约".
 *   header height     34px, `--h-thead`.
 *   active row        `background: var(--color-accent-100)` plus
 *                     `box-shadow: inset 2px 0 0 var(--color-accent)`, verbatim
 *                     from 资料库 / 证据检索 / 玩家目录.
 *   hover             Industry's `.table tbody tr:hover` is a 4% ink wash; the
 *                     nearest token is `--color-surface`, which also flips the
 *                     right way in dark (light: darker than the canvas, dark:
 *                     lighter). The active row keeps its accent instead.
 *   checkbox column   44px wide (`w-13` = 44.2px), gutter-indented, a 13px
 *                     square (`size-4` = 13.6px) filled accent when checked and
 *                     outlined neutral-400 when not. The box is the *mark*; the
 *                     whole cell is the *target* — a 13px square is not a
 *                     thing to aim a pointer at, so the cell toggles too, and
 *                     a cell click never moves the Inspector.
 *   numeric columns   mono, via `TableCell variant="numeric"`.
 *
 * Two things the reference makes explicit and a generic table would get wrong:
 *
 *   · **The checked rows and the highlighted row are different sets.** 资料库
 *     shows three checked boxes ("已选 3 场") and exactly one accent-100 row.
 *     `selected` is the checkbox set; `activeRowId` is the Inspector's subject.
 *   · **No select-all box is drawn.** Both artboards with a checkbox column
 *     leave the header cell empty, and both cap the selection ("上限 12 场",
 *     "比较上限 2 名") — a select-all contradicts a cap. So the box appears only
 *     when `selectionLimit` is absent.
 *
 * Large tables page rather than virtualise (spec §15.4, this round): pass the
 * page's rows in and put `Pagination` in `footer`. No virtual-scroll dependency
 * enters the tree.
 *
 * The accent-100 bulk-action strip that follows a selection is
 * `design/layout/SelectionBar`, not this file; hand it to `footer`.
 */

import { t } from '@lingui/core/macro';
import { ChevronDown, ChevronUp, ChevronsUpDown } from 'lucide-react';
import { useCallback, useRef } from 'react';
import type { KeyboardEvent, MouseEvent, ReactNode } from 'react';

import { cn } from '../cn';
import { Checkbox } from '../primitives/Checkbox';
import { Skeleton } from './Skeleton';
import { TableCell, TableHeaderCell, type TableCellAlign, type TableCellEdge, type TableCellVariant } from './TableCell';
import {
  ariaSortFor,
  headerSelectionState,
  isSelectionBlocked,
  nextSortState,
  toggleAllSelection,
  toggleSelection,
  visibleColumns,
  type SortState,
} from './tableModel';

/* ── column definition ───────────────────────────────────────────────────── */

export interface DataTableColumn<Row> {
  readonly id: string;
  /** Header content. Leave empty for the trailing row-action column. */
  readonly header?: ReactNode | undefined;
  /** Accessible name when `header` is empty or non-textual. */
  readonly headerLabel?: string | undefined;
  /** Label for the 列配置 dialog; falls back to `headerLabel`, then `id`. */
  readonly configLabel?: string | undefined;
  readonly cell: (row: Row) => ReactNode;
  readonly variant?: TableCellVariant | undefined;
  readonly align?: TableCellAlign | undefined;
  /** Any CSS length; lands on a `<col>` so the width survives an empty page. */
  readonly width?: string | undefined;
  /** A readable floor independent of the column's flexible share of space. */
  readonly minWidth?: string | undefined;
  readonly sortable?: boolean | undefined;
  /** `false` pins the column visible and keeps it out of 列配置. */
  readonly hideable?: boolean | undefined;
  /**
   * Clip this cell's content and give the column the table's slack. See
   * `flexibleWidth` — these are the same decision and cannot be set apart.
   */
  readonly truncate?: boolean | undefined;
}

/**
 * What a `truncate` column's `<col>` gets when the caller named no width.
 *
 * The table is `table-layout: auto`, and in that algorithm a column's share is
 * driven by its cells' *intrinsic* widths. `truncate` is
 * `overflow:hidden;text-overflow:ellipsis;white-space:nowrap`, whose min-content
 * width is zero — so the one column that is allowed to clip was also the one the
 * browser starved, and it lost every argument to a numeric column sized by its
 * own header. Measured on 玩家目录 before this: 选手 got 68px and clipped
 * 「s1mple」 to 「s…」, while 最近出场 — five characters of date — got 106px.
 *
 * `width: 100%` on a `<col>` in an auto table does not mean 「be the whole
 * table」; it means 「take everything the other columns do not need」, which is
 * exactly what the identity column is for.
 *
 * What the other columns *need* is the catch. Against a percentage column the
 * browser squeezes every other column down to its min-content and treats the
 * `<col>` width as a suggestion it is free to ignore — so a column sized by a
 * `<col>` alone still shrank to whatever its rows happened to hold, shifted
 * every header with each search, and on an empty page collapsed to the width
 * of its own label. A named width is therefore written twice: on the `<col>`,
 * and as `min-width` on the header cell, which the auto algorithm does honour.
 * That makes `width` a floor the column keeps whether the page has twenty rows
 * or none; content wider than the floor still widens the column (there is no
 * clipping outside `truncate`). A `ch` width resolves in the header's own
 * type, so a column that must sit at the same pixel on an empty page names a
 * `px` width.
 *
 * A table with two `truncate` columns splits the slack between them, which is
 * also right: 资料库 clips both 比赛 and 文件名 and neither is subordinate.
 */
const FLEXIBLE_WIDTH = '100%';

/* ── props ───────────────────────────────────────────────────────────────── */

export interface DataTableProps<Row> {
  /** Table name for assistive tech; rendered into a visually hidden `<caption>`. */
  readonly caption: ReactNode;
  readonly columns: readonly DataTableColumn<Row>[];
  readonly rows: readonly Row[];
  readonly rowId: (row: Row) => string;
  /** Row name for the checkbox's accessible label. */
  readonly rowLabel?: ((row: Row) => string) | undefined;

  /** Columns hidden by 列配置. */
  readonly hiddenColumns?: ReadonlySet<string> | undefined;

  readonly sort?: SortState | null | undefined;
  readonly onSortChange?: ((next: SortState | null) => void) | undefined;

  /** Adds the checkbox column. */
  readonly selectable?: boolean | undefined;
  readonly selected?: ReadonlySet<string> | undefined;
  readonly onSelectedChange?: ((next: Set<string>) => void) | undefined;
  /** "上限 12 场". Blocked checkboxes are disabled, never hidden (spec §8). */
  readonly selectionLimit?: number | undefined;
  /** Exclude unavailable rows from selection and explain their disabled checkbox. */
  readonly selectionDisabledReason?: ((row: Row) => string | undefined) | undefined;

  /** The row the Inspector is showing: accent-100 ground, inset left edge. */
  readonly activeRowId?: string | null | undefined;
  readonly onRowActivate?: ((rowId: string, row: Row) => void) | undefined;

  /** Shown under the header when `rows` is empty — an `Empty`. */
  readonly empty?: ReactNode | undefined;
  /** Shown under the header while loading — a `TableSkeleton`. */
  readonly loading?: boolean | undefined;
  readonly skeleton?: ReactNode | undefined;

  /** Below the scroll area: `Pagination`, or `layout/SelectionBar`. */
  readonly footer?: ReactNode | undefined;

  readonly className?: string | undefined;
}

/* ── component ───────────────────────────────────────────────────────────── */

export function DataTable<Row>({
  caption,
  columns,
  rows,
  rowId,
  rowLabel,
  hiddenColumns,
  sort = null,
  onSortChange,
  selectable = false,
  selected,
  onSelectedChange,
  selectionLimit,
  selectionDisabledReason,
  activeRowId = null,
  onRowActivate,
  empty,
  loading = false,
  skeleton,
  footer,
  className,
}: DataTableProps<Row>) {
  const bodyRef = useRef<HTMLTableSectionElement>(null);

  const shown = visibleColumns(columns, hiddenColumns);
  const selection = selected ?? EMPTY_SELECTION;
  const rowIds = rows.map(rowId);
  const selectableIds = rows.filter((row) => selectionDisabledReason?.(row) === undefined).map(rowId);
  const headerState = headerSelectionState(selectableIds, selection);
  const showSelectAll = selectable && onSelectedChange !== undefined && selectionLimit === undefined;
  const interactiveRows = onRowActivate !== undefined;
  // Roving tabindex: the body is one tab stop, arrows walk it from there.
  const tabStopId = activeRowId !== null && rowIds.includes(activeRowId) ? activeRowId : rowIds[0];

  const activateRow = useCallback(
    (id: string, row: Row) => {
      onRowActivate?.(id, row);
    },
    [onRowActivate],
  );

  const handleRowKeyDown = useCallback(
    (event: KeyboardEvent<HTMLTableRowElement>, id: string, row: Row) => {
      if (
        event.target !== event.currentTarget &&
        event.target instanceof Element &&
        event.target.closest('a,button,input,label,select,textarea,[data-selection-cell],[role="button"],[role="checkbox"]') !== null
      ) {
        return;
      }
      if (event.key === 'Enter' || event.key === ' ') {
        // Space would scroll the pane; the focused row owns it instead.
        event.preventDefault();
        activateRow(id, row);
        return;
      }
      if (event.key !== 'ArrowDown' && event.key !== 'ArrowUp' && event.key !== 'Home' && event.key !== 'End') return;

      const found = bodyRef.current?.querySelectorAll<HTMLTableRowElement>('tr[data-row-id]');
      if (found === undefined || found.length === 0) return;
      event.preventDefault();
      const list = [...found];
      const index = list.indexOf(event.currentTarget);
      const step = event.key === 'ArrowDown' ? 1 : -1;
      const target =
        event.key === 'Home'
          ? list[0]
          : event.key === 'End'
            ? list[list.length - 1]
            : list[clampIndex(index + step, list.length)];
      target?.focus();
    },
    [activateRow],
  );

  const handleRowClick = useCallback(
    (event: MouseEvent<HTMLTableRowElement>, id: string, row: Row) => {
      // A row action ("工作区", "定位 · 加入视频"), the checkbox and its cell are
      // their own targets; clicking one must not also move the Inspector.
      if (
        event.target instanceof Element &&
        event.target.closest('a,button,input,label,select,textarea,[data-selection-cell]') !== null
      ) {
        return;
      }
      activateRow(id, row);
    },
    [activateRow],
  );

  const toggleRow = (id: string) => {
    if (!selectableIds.includes(id)) return;
    const next = toggleSelection(selection, id, { limit: selectionLimit });
    if (next !== selection) onSelectedChange?.(next as Set<string>);
  };

  const blockedReason =
    selectionLimit === undefined ? undefined : t`已选满 ${selectionLimit} 项，先取消一项再选`;

  const showDefaultSkeleton = loading && skeleton === undefined;
  const showCustomSkeleton = loading && skeleton !== undefined;
  const overlay = showCustomSkeleton ? (
    <div
      data-table-skeleton=""
      className="px-6 py-4 [&_[data-table-skeleton-surface]]:m-0 [&_[data-table-skeleton-surface]]:rounded-none [&_[data-table-skeleton-surface]]:border-0 [&_[data-table-skeleton-surface]]:p-0"
    >
      {skeleton}
    </div>
  ) : showDefaultSkeleton ? (
    <span role="status" aria-busy="true" className="sr-only">
      {t`加载中`}
    </span>
  ) : rows.length === 0 ? (
    (empty ?? null)
  ) : null;

  return (
    <div className={cn('flex min-h-0 flex-col', className)}>
      <div className="min-h-0 flex-1 overflow-auto">
        <table className="w-full border-collapse text-left">
          <caption className="sr-only">{caption}</caption>
          <colgroup>
            {selectable ? <col className="w-13" /> : null}
            {shown.map((column) => {
              const width = column.width
                ?? (column.truncate === true ? FLEXIBLE_WIDTH : undefined);
              return <col key={column.id} style={width === undefined ? undefined : { width }} />;
            })}
          </colgroup>
          <thead className="sticky top-0 z-10 bg-bg shadow-[inset_0_-1px_0_var(--color-divider)]">
            <tr>
              {selectable ? (
                <TableHeaderCell edge="leading" className="min-w-13">
                  {showSelectAll ? (
                    <Checkbox
                      size="sm"
                      checked={headerState === 'all'}
                      indeterminate={headerState === 'some'}
                      data-select-all={headerState}
                      aria-label={t`全选本页`}
                      disabled={selectableIds.length === 0}
                      disabledReason={t`本页没有可选项目`}
                      onChange={() => onSelectedChange?.(toggleAllSelection(selectableIds, selection))}
                    />
                  ) : <span className="sr-only">{t`选择`}</span>}
                </TableHeaderCell>
              ) : null}
              {shown.map((column, index) => {
                const sortState = ariaSortFor(sort, column.id);
                const sortable = column.sortable === true && onSortChange !== undefined;
                return (
                  <TableHeaderCell
                    key={column.id}
                    edge={edgeOf(index, shown.length, selectable)}
                    align={column.align}
                    variant={column.variant}
                    aria-sort={column.sortable === true ? sortState : undefined}
                    /* The floor — see `FLEXIBLE_WIDTH`. */
                    style={column.minWidth === undefined && column.width === undefined
                      ? undefined
                      : { minWidth: column.minWidth ?? column.width }}
                  >
                    {sortable ? (
                      <button
                        type="button"
                        /* A header never breaks mid-label: `回合` wrapping to
                           two lines is a column that is too narrow, and it
                           should show as overflow rather than hide as a fold. */
                        className={cn(
                          'inline-flex h-[var(--h-ctl-sm)] items-center gap-1 whitespace-nowrap transition-colors hover:text-text',
                          sortState !== 'none' && 'font-medium text-text',
                        )}
                        onClick={() => onSortChange(nextSortState(sort, column.id))}
                      >
                        <span>{column.header ?? column.headerLabel}</span>
                        <SortIndicator state={sortState} />
                      </button>
                    ) : (
                      (column.header ?? headerFallback(column.headerLabel))
                    )}
                  </TableHeaderCell>
                );
              })}
            </tr>
          </thead>
          <tbody ref={bodyRef} aria-busy={showDefaultSkeleton || undefined}>
            {showDefaultSkeleton
              ? Array.from({ length: DEFAULT_SKELETON_ROWS }, (_, rowIndex) => (
                  <tr key={`skeleton-${rowIndex}`} data-skeleton-row="" className="h-[var(--h-row)]">
                    {selectable ? (
                      <TableCell edge="leading">
                        <Skeleton width="1rem" className="h-4" />
                      </TableCell>
                    ) : null}
                    {shown.map((column, columnIndex) => {
                      const isEnd =
                        column.align === 'end' ||
                        (column.align === undefined &&
                          (column.variant === 'numeric' || column.variant === 'numeric-meta'));
                      const width = isEnd
                        ? NUMERIC_SKELETON_WIDTHS[(rowIndex + columnIndex) % NUMERIC_SKELETON_WIDTHS.length]
                        : TEXT_SKELETON_WIDTHS[(rowIndex + columnIndex) % TEXT_SKELETON_WIDTHS.length];
                      return (
                        <TableCell
                          key={column.id}
                          variant={column.variant}
                          align={column.align}
                          edge={edgeOf(columnIndex, shown.length, selectable)}
                        >
                          <Skeleton width={width} className={cn('min-w-6', isEnd && 'ml-auto')} />
                        </TableCell>
                      );
                    })}
                  </tr>
                ))
              : showCustomSkeleton
                ? null
                : rows.map((row) => {
                    const id = rowId(row);
                    const isActive = id === activeRowId;
                    const unavailableReason = selectionDisabledReason?.(row);
                    const blocked = unavailableReason !== undefined || isSelectionBlocked(selection, id, { limit: selectionLimit });
                    return (
                      <tr
                        key={id}
                        data-row-id={id}
                        data-active={isActive ? 'true' : undefined}
                        aria-current={isActive ? 'true' : undefined}
                        tabIndex={interactiveRows ? (id === tabStopId ? 0 : -1) : undefined}
                        onKeyDown={interactiveRows ? (event) => handleRowKeyDown(event, id, row) : undefined}
                        onClick={interactiveRows ? (event) => handleRowClick(event, id, row) : undefined}
                        className={cn(
                          'h-[var(--h-row)] transition-colors focus-visible:-outline-offset-2',
                          isActive ? 'bg-accent-100 shadow-[inset_2px_0_0_var(--color-accent)]' : 'hover:bg-neutral-100',
                          interactiveRows && 'cursor-pointer',
                        )}
                      >
                        {selectable ? (
                          <TableCell
                            edge="leading"
                            data-selection-cell=""
                            className={cn(!blocked && onSelectedChange !== undefined && 'cursor-pointer')}
                            onClick={(event) => {
                              // The box answers its own click through Radix; the cell
                              // around it is the same target, so a pointer need not
                              // find 13px.
                              if (event.target instanceof Element && event.target.closest('button') !== null) return;
                              toggleRow(id);
                            }}
                          >
                            <Checkbox
                              size="sm"
                              checked={selection.has(id)}
                              disabled={blocked || onSelectedChange === undefined}
                              disabledReason={unavailableReason ?? blockedReason}
                              aria-label={rowLabel?.(row) ?? id}
                              onChange={() => toggleRow(id)}
                            />
                          </TableCell>
                        ) : null}
                        {shown.map((column, index) => (
                          <TableCell
                            key={column.id}
                            variant={column.variant}
                            align={column.align}
                            truncate={column.truncate}
                            edge={edgeOf(index, shown.length, selectable)}
                          >
                            {column.cell(row)}
                          </TableCell>
                        ))}
                      </tr>
                    );
                  })}
          </tbody>
        </table>
        {overlay}
      </div>
      {footer}
    </div>
  );
}

/* ── pieces ──────────────────────────────────────────────────────────────── */

const EMPTY_SELECTION: ReadonlySet<string> = new Set<string>();
const DEFAULT_SKELETON_ROWS = 5;
const TEXT_SKELETON_WIDTHS = ['72%', '56%', '64%', '48%'] as const;
const NUMERIC_SKELETON_WIDTHS = ['3rem', '4rem', '3.5rem', '2.5rem'] as const;

/** The checkbox column already occupies the leading gutter when it is present. */
function edgeOf(index: number, length: number, selectable: boolean): TableCellEdge {
  const leading = index === 0 && !selectable;
  const trailing = index === length - 1;
  if (leading && trailing) return 'both';
  if (leading) return 'leading';
  if (trailing) return 'trailing';
  return 'none';
}

function headerFallback(headerLabel: string | undefined): ReactNode {
  if (headerLabel === undefined) return null;
  return <span className="sr-only">{headerLabel}</span>;
}

/**
 * Lucide at Industry's stroke width. The unsorted state still draws a glyph —
 * a header whose affordance only appears on hover cannot be found by keyboard.
 */
function SortIndicator({ state }: { state: 'ascending' | 'descending' | 'none' }) {
  const className = 'size-3 shrink-0';
  if (state === 'ascending') return <ChevronUp className={className} strokeWidth={1.5} aria-hidden="true" />;
  if (state === 'descending') return <ChevronDown className={className} strokeWidth={1.5} aria-hidden="true" />;
  return <ChevronsUpDown className={cn(className, 'text-neutral-500')} strokeWidth={1.5} aria-hidden="true" />;
}

function clampIndex(index: number, length: number): number {
  return Math.min(Math.max(index, 0), length - 1);
}
