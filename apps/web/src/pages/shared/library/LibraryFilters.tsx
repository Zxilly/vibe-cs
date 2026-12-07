/*
 * Search, active filters and saved views under the library toolbar.
 *
 * The artboard draws, left to right: a search box, four dropdown chips (地图 /
 * 状态 / 平台 / 标签), the saved-view menu, then 列配置 and
 * 导出元数据 flush right. `design/layout/Page`'s `bar` slot is the strip;
 * `--h-bar` is its minimum height.
 *
 * The search box is the one flexible item: it grows to `--w-panel` and never
 * shrinks below `--w-subnav`. Controls wrap in narrow desktop windows so
 * reset and library actions remain visible without horizontal scrolling.
 *
 * ## The dropdowns are `OverflowMenu`
 *
 * There is no Select in `design/primitives` — the reference never draws an open
 * one — but `OverflowMenu` is exactly the 「地图：Mirage ▾」 disclosure, keyboard
 * contract included, and it already marks the current item. Reusing it beats
 * inventing a ninth primitive inside a page (the brief: 「能复用就必须复用」).
 *
 * ## Where each dropdown's options come from
 *
 *   状态   `DemoLifecycleStatus`, a closed enum on the wire
 *   平台   `DemoMatchSource`, likewise. The chip is named 平台 rather than the
 *          artboard's 来源 because the table's 来源 column is a different field
 *          — how the file arrived (本地文件 / 监听目录 / 已导入) — and one word
 *          for two facts made a FACEIT filter look broken next to a column of
 *          「本地文件」.
 *   标签   `useReviewTags()`, a real catalogue endpoint
 *   地图   `useDemoMapNames()` — every distinct map in the catalogue, so the
 *          menu keeps offering the other maps after one is picked.
 *
 * 「近 7 天」, the second tag the artboard draws, is absent: `DemoQuery` has no
 * date range, so the chip would filter nothing.
 */

import type { MessageDescriptor } from '@lingui/core';
import { msg, t } from '@lingui/core/macro';
import { useLingui } from '@lingui/react';
import { Trans } from '@lingui/react/macro';
import {
  Bookmark,
  BookmarkPlus,
  Columns3,
  Download,
  PanelRightClose,
  PanelRightOpen,
  RotateCcw,
  Search,
  X,
} from 'lucide-react';
import { useRef } from 'react';

import { Tooltip } from '../../../design/feedback';
import { OverflowMenu, type OverflowMenuItem } from '../../../design/layout';
import { Button, cn, InputGroup, InputGroupAddon, InputGroupInput } from '../../../design/primitives';
import type { DemoLifecycleStatus, DemoMatchSource, ReviewTag } from '../../../shared/desktop/dto';
import type { ActionAvailability } from './libraryColumns';
import { formatMapName } from './libraryFormat';
import { clearLibraryFilters, hasActiveFilter, type LibraryAddress } from './libraryQuery';
import type { SavedLibraryView } from './librarySession';

/** The wire's six record states, in the order `DemoRecord.status` declares. */
const STATUS_OPTIONS: readonly { value: DemoLifecycleStatus; label: MessageDescriptor }[] = [
  { value: 'discovered', label: msg`待索引` },
  { value: 'indexing', label: msg`索引中` },
  { value: 'ready', label: msg`已就绪` },
  { value: 'analyzing', label: msg`分析中` },
  { value: 'failed', label: msg`索引失败` },
  { value: 'missing', label: msg`文件缺失` },
];

/**
 * `DemoMatchSource` — the platform a match was played on. These are proper
 * nouns, so they are not translated and carry no macro.
 */
const MATCH_SOURCE_OPTIONS: readonly { value: DemoMatchSource; label: string }[] = [
  { value: 'valve', label: 'Valve' },
  { value: 'faceit', label: 'FACEIT' },
  { value: 'esl', label: 'ESL' },
  { value: 'esportal', label: 'Esportal' },
  { value: 'esplay', label: 'Esplay' },
  { value: 'esportligaen', label: 'Esportligaen' },
  { value: 'challengermode', label: 'Challengermode' },
  { value: 'ebot', label: 'eBot' },
  { value: 'fastcup', label: 'FastCup' },
  { value: 'five_eplay', label: '5EPlay' },
  { value: 'matchzy', label: 'MatchZy' },
  // lint-copy-ok: a brand, like every other name in this list. Perfect World
  // publishes CS in China under this name and does not use a Latin one there.
  { value: 'perfect_world', label: '完美世界' },
  { value: 'pracc', label: 'PRACC' },
  { value: 'renown', label: 'Renown' },
];

export interface LibraryFiltersProps {
  readonly address: LibraryAddress;
  readonly onChange: (change: Partial<LibraryAddress>) => void;
  /** Every distinct map in the catalogue, from `useDemoMapNames()`. */
  readonly mapNames: readonly string[];
  readonly tags: readonly ReviewTag[];
  readonly savedViews: readonly SavedLibraryView[];
  readonly hiddenColumns: ReadonlySet<string>;
  readonly onApplySavedView: (view: SavedLibraryView) => void;
  readonly onDeleteSavedView?: ((name: string) => void) | undefined;
  readonly onSaveView: () => void;
  readonly onConfigureColumns: () => void;
  /** 「导出元数据」 — writes the current query's rows to a file the user picks. */
  readonly onExport: () => void;
  readonly exportButtonProps: ActionAvailability;
  /** Toggle for the docked right-hand Inspector on wide screens. */
  readonly inspectorOpen?: boolean | undefined;
  readonly onToggleInspector?: (() => void) | undefined;
}

export function LibraryFilters({
  address,
  onChange,
  mapNames,
  tags,
  savedViews,
  hiddenColumns,
  onApplySavedView,
  onDeleteSavedView,
  onSaveView,
  onConfigureColumns,
  onExport,
  exportButtonProps,
  inspectorOpen,
  onToggleInspector,
}: LibraryFiltersProps) {
  const { i18n } = useLingui();
  const searchInput = useRef<HTMLInputElement>(null);
  const currentView = savedViews.toReversed().find((view) => (
    (Object.keys(address) as (keyof LibraryAddress)[]).every((field) => field === 'page' || address[field] === view.address[field])
    && view.hiddenColumns.length === hiddenColumns.size
    && view.hiddenColumns.every((column) => hiddenColumns.has(column))
  ));

  // The selected map stays listed while the catalogue is still loading, so a
  // pasted `?map=` address can be cleared before the list arrives.
  const maps = [...new Set([...mapNames, ...(address.map === '' ? [] : [address.map])])].toSorted();

  const mapItems = withAll(
    address.map,
    maps.map((name) => ({ value: name, label: formatMapName(name) })),
    (value) => {
      onChange({ map: value });
    },
  );

  const statusItems = withAll(
    address.status,
    STATUS_OPTIONS.map((option) => ({ value: option.value, label: i18n._(option.label) })),
    (value) => {
      onChange({ status: value as DemoLifecycleStatus | '' });
    },
  );

  const sourceItems = withAll(
    address.source,
    MATCH_SOURCE_OPTIONS.map((option) => ({ value: option.value, label: option.label })),
    (value) => {
      onChange({ source: value as DemoMatchSource | '' });
    },
  );

  const tagItems = withAll(
    address.tagId,
    tags.map((tag) => ({ value: tag.id, label: tag.name })),
    (value) => {
      onChange({ tagId: value });
    },
  );

  const currentMap = address.map === '' ? t`全部` : formatMapName(address.map);
  const currentStatus = labelOf(
    STATUS_OPTIONS.map((option) => ({ value: option.value, label: i18n._(option.label) })),
    address.status,
  );
  const currentSource = labelOf(MATCH_SOURCE_OPTIONS, address.source);
  const currentTag = labelOf(
    tags.map((tag) => ({ value: tag.id, label: tag.name })),
    address.tagId,
  );

  return (
    <div
      data-library-filters
      className="flex min-h-[var(--h-bar)] flex-none flex-wrap items-center gap-x-2 gap-y-1.5 border-b border-divider bg-surface-chrome px-4 py-1.5 sm:px-6"
    >
      <InputGroup
        size="sm"
        ground="bg"
        className={cn(
          'min-w-[var(--w-subnav)] max-w-[var(--w-panel)] flex-1 basis-[var(--w-subnav)]',
          address.search !== '' && 'border-accent-300',
        )}
      >
        <InputGroupAddon>
          <Search strokeWidth={1.5} />
        </InputGroupAddon>
        <InputGroupInput
          ref={searchInput}
          aria-label={t`搜索比赛、选手或文件名`}
          placeholder={t`搜索比赛、选手或文件名`}
          value={address.search}
          onChange={(event) => {
            onChange({ search: event.target.value });
          }}
        />
        {address.search === '' ? null : (
          <InputGroupAddon align="inline-end" aria-hidden={false}>
            <Button
              size="sm"
              variant="ghost"
              icon
              aria-label={t`清空搜索`}
              onClick={() => {
                onChange({ search: '' });
                searchInput.current?.focus();
              }}
            >
              <X aria-hidden="true" />
            </Button>
          </InputGroupAddon>
        )}
      </InputGroup>

      <div className="flex flex-wrap items-center gap-1.5">
        <FilterMenu name={t`地图`} current={currentMap} items={mapItems} active={address.map !== ''} />
        <FilterMenu name={t`状态`} current={currentStatus} items={statusItems} active={address.status !== ''} />
        <FilterMenu name={t`平台`} current={currentSource} items={sourceItems} active={address.source !== ''} />
        <FilterMenu name={t`标签`} current={currentTag} items={tagItems} active={address.tagId !== ''} />

        {hasActiveFilter(address) ? (
          <Button
            size="sm"
            variant="ghost"
            className="gap-1.5 px-2.5 text-xs text-neutral-600 hover:not-disabled:text-text"
            onClick={() => {
              onChange(clearLibraryFilters(address));
              searchInput.current?.focus();
            }}
          >
            <RotateCcw className="size-3.5" aria-hidden="true" />
            <Trans>重置筛选</Trans>
          </Button>
        ) : null}
      </div>

      <div className="flex flex-wrap items-center gap-1.5 lg:ml-auto">
        <span aria-hidden="true" className="mr-0.5 hidden h-4 w-px bg-divider lg:inline-block" />

        {savedViews.length > 0 ? (
          <div
            className={cn(
              'inline-flex h-[var(--h-ctl-sm)] items-center rounded-md border p-0.5',
              currentView !== undefined ? 'border-accent-300 bg-accent-100' : 'border-divider bg-bg',
            )}
          >
            <OverflowMenu
              label={t`保存的视图`}
              triggerLabel={
                <span className="inline-flex min-w-0 items-center gap-1.5 truncate">
                  <Bookmark
                    className={cn(
                      'size-3.5 shrink-0',
                      currentView !== undefined ? 'text-accent-700' : 'text-neutral-500',
                    )}
                    aria-hidden="true"
                  />
                  <span className="max-w-[var(--w-subnav)] truncate">
                    {currentView?.name ?? <Trans>保存的视图</Trans>}
                  </span>
                </span>
              }
              triggerClassName={cn(
                'h-6 rounded-sm px-2 text-xs',
                currentView !== undefined
                  ? 'font-medium text-accent-800 hover:bg-accent-200/60 hover:text-accent-800'
                  : 'text-neutral-700',
              )}
              items={[
                ...savedViews.map((view) => ({
                  id: view.name,
                  label: view.name,
                  current: view === currentView,
                  onSelect: () => onApplySavedView(view),
                })),
                ...(currentView !== undefined && onDeleteSavedView !== undefined
                  ? [{
                      id: `__delete__:${currentView.name}`,
                      label: t`删除当前视图「${currentView.name}」`,
                      tone: 'destructive' as const,
                      separatorBefore: true,
                      onSelect: () => onDeleteSavedView(currentView.name),
                    }]
                  : []),
              ]}
            />
            {currentView !== undefined && onDeleteSavedView !== undefined ? (
              <Button
                size="xs"
                variant="ghost"
                icon
                aria-label={t`删除视图 ${currentView.name}`}
                title={t`删除当前视图`}
                className="rounded-sm text-accent-700 hover:not-disabled:bg-accent-200/60"
                onClick={() => onDeleteSavedView(currentView.name)}
              >
                <X className="size-3.5" aria-hidden="true" />
              </Button>
            ) : null}
          </div>
        ) : null}

        <div
          data-library-utilities
          className="inline-flex h-[var(--h-ctl-sm)] items-center gap-0.5 rounded-md border border-divider bg-bg p-0.5"
        >
          <Button
            size="xs"
            variant="ghost"
            className="rounded-sm text-neutral-700 hover:not-disabled:text-text"
            onClick={onSaveView}
          >
            <BookmarkPlus className="size-3.5 text-neutral-500" aria-hidden="true" />
            <Trans>保存为视图</Trans>
          </Button>
          <span aria-hidden="true" className="h-3.5 w-px bg-divider/70" />
          <Button
            size="xs"
            variant="ghost"
            className="rounded-sm text-neutral-700 hover:not-disabled:text-text"
            disabled={address.view === 'card'}
            disabledReason={address.view === 'card' ? t`仅表格视图支持列配置` : undefined}
            onClick={onConfigureColumns}
          >
            <Columns3 className="size-3.5 text-neutral-500" aria-hidden="true" />
            <Trans>列配置</Trans>
          </Button>
          <span aria-hidden="true" className="h-3.5 w-px bg-divider/70" />
          <Button
            size="xs"
            variant="ghost"
            className="rounded-sm text-neutral-700 hover:not-disabled:text-text"
            {...exportButtonProps}
            onClick={onExport}
          >
            <Download className="size-3.5 text-neutral-500" aria-hidden="true" />
            <Trans>导出元数据</Trans>
          </Button>
        </div>

        {onToggleInspector !== undefined && inspectorOpen !== undefined ? (
          <Tooltip content={inspectorOpen ? t`收起比赛详情` : t`展开比赛详情`} side="bottom">
            <Button
              size="sm"
              variant="secondary"
              icon
              aria-label={inspectorOpen ? t`收起比赛详情` : t`展开比赛详情`}
              aria-pressed={inspectorOpen}
              onClick={onToggleInspector}
              className={cn(
                'border-divider bg-bg text-neutral-700 hover:not-disabled:border-neutral-400 hover:not-disabled:text-text',
                inspectorOpen && 'border-accent-300 bg-accent-100 text-accent-800 hover:not-disabled:bg-accent-200/70',
              )}
            >
              {inspectorOpen ? (
                <PanelRightClose className="size-4" aria-hidden="true" />
              ) : (
                <PanelRightOpen className="size-4" aria-hidden="true" />
              )}
            </Button>
          </Tooltip>
        ) : null}
      </div>
    </div>
  );
}

interface FilterOption {
  readonly value: string;
  readonly label: string;
}

/**
 * 「全部」 first, then the options, with the current one marked. Always
 * offering 全部 is what keeps a filter escapable — §8's rule that a blocked
 * action is disabled rather than removed, applied to a menu.
 */
function withAll(
  current: string,
  options: readonly FilterOption[],
  onSelect: (value: string) => void,
): readonly OverflowMenuItem[] {
  return [
    {
      id: '',
      label: t`全部`,
      current: current === '',
      onSelect: () => {
        onSelect('');
      },
    },
    ...options.map((option) => ({
      id: option.value,
      label: option.label,
      current: option.value === current,
      onSelect: () => {
        onSelect(option.value);
      },
    })),
  ];
}

function labelOf(options: readonly FilterOption[], value: string): string {
  if (value === '') return t`全部`;
  return options.find((option) => option.value === value)?.label ?? value;
}

/** 「地图：Mirage ▾」 — the artboard's chip, at `--h-ctl-sm`. */
function FilterMenu({
  name,
  current,
  items,
  active,
}: {
  name: string;
  current: string;
  items: readonly OverflowMenuItem[];
  active: boolean;
}) {
  return (
    <OverflowMenu
      className="flex-none"
      label={name}
      align="start"
      triggerLabel={
        <span className="inline-flex min-w-0 items-center gap-1.5 truncate">
          {active ? <span aria-hidden="true" className="size-1.5 shrink-0 rounded-full bg-accent" /> : null}
          <span className="truncate">
            {name}
            {active ? <>：{current}</> : null}
          </span>
        </span>
      }
      triggerClassName={cn(
        'h-[var(--h-ctl-sm)] max-w-[var(--w-subnav)] rounded-md border px-2.5 text-xs',
        active
          ? 'border-accent-300 bg-accent-100 font-medium text-accent-800 hover:bg-accent-200/70 hover:text-accent-800'
          : 'border-divider bg-bg text-neutral-700 hover:border-neutral-400 hover:bg-bg hover:text-text',
      )}
      items={items}
    />
  );
}
