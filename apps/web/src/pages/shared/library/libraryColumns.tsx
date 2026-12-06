/*
 * pages/library — the columns of 「02 Demo 资料库」.
 *
 * The artboard's header row is
 *
 *   [ ] 比赛 · 地图 · 日期 · 时长 · 回合 · 来源 · 标签 · 状态 · (行动作)
 *
 * and eight of those nine are here. **标签 is not**, because `DemoSummary` —
 * everything `commands.listDemos` returns, via `normalizeDemo` — carries no
 * tags. Tags reach the client one demo at a time through `getDemoMetadata`, and
 * twenty extra round trips per page to fill one column is not a column, it is a
 * fetch waterfall. A permanently blank 标签 column would be worse still: §10.3
 * calls silent truncation a bug, and a column that can never have a value is
 * the same lie with more whitespace. The gap is reported instead.
 *
 * Column widths are `DataTableColumn.width` values, not utilities, so a width
 * survives an empty page (`DataTable` writes them on the `<colgroup>` and as
 * the header cell's floor). Every column but the truncating 比赛 names one, so
 * the headers sit at the same pixel whether the page holds twenty rows, one
 * or none, and 比赛 alone takes the slack.
 */

import { t } from '@lingui/core/macro';
import { useLingui } from '@lingui/react';
import { Trans } from '@lingui/react/macro';
import { MoreHorizontal } from 'lucide-react';
import type { ReactNode } from 'react';
import { useHref } from 'react-router-dom';

import type { DataTableColumn } from '../../../design/data';
import { OverflowMenu, type OverflowMenuItem } from '../../../design/layout';
import { Button } from '../../../design/primitives';
import { taskCenterPath } from '../../../domain/task/useTaskActions';
import type { DemoSummary } from '../../../shared/desktop/viewModels';
import { DemoStatusMark } from './DemoStatusMark';
import {
  demoSourceLabel,
  formatDuration,
  formatMapName,
  formatMatchDate,
  formatRounds,
  isDemoAnalysable,
  isDemoFileMissing,
} from './libraryFormat';

/** Spreadable onto `Button`: `disabled` plus the reason when there is one. */
export interface ActionAvailability {
  readonly disabled: boolean;
  readonly disabledReason?: string;
}

/**
 * The two hooks the row actions need. Both come from the page, because both
 * are writes and §2.1 rule 6 keeps writes in `data/**` — a column definition
 * has no business holding a mutation.
 */
export interface DemoOverflowHandlers {
  readonly onCreateProject: (demo: DemoSummary) => void;
  readonly createButtonProps: ActionAvailability;
  readonly onPlay?: ((demo: DemoSummary) => void) | undefined;
  readonly playButtonProps?: ActionAvailability | undefined;
  readonly onReveal?: ((demo: DemoSummary) => void) | undefined;
  readonly revealButtonProps?: ActionAvailability | undefined;
  readonly onDelete?: ((demo: DemoSummary) => void) | undefined;
  readonly deleteButtonProps?: ActionAvailability | undefined;
}

export interface LibraryColumnHandlers extends DemoOverflowHandlers {
  /** 「分析」 on an unanalysed row. */
  readonly onAnalyse: (demo: DemoSummary) => void;
  readonly analyseButtonProps: ActionAvailability;
  readonly workspaceHref: (demo: DemoSummary) => string;
}

/** Shared single-item overflow actions for both table rows and cards. */
export function demoOverflowItems(
  demo: DemoSummary,
  handlers: DemoOverflowHandlers,
): readonly OverflowMenuItem[] {
  const missingFile = isDemoFileMissing(demo);
  const items: OverflowMenuItem[] = [];

  if (handlers.onPlay !== undefined) {
    const playDisabled = missingFile || handlers.playButtonProps?.disabled === true;
    const playReason = missingFile
      ? t`Demo 文件缺失，无法回放`
      : handlers.playButtonProps?.disabledReason;
    items.push({
      id: 'play',
      label: t`游戏内回放`,
      disabled: playDisabled,
      ...(playReason === undefined ? {} : { disabledReason: playReason }),
      onSelect: () => handlers.onPlay?.(demo),
    });
  }

  if (handlers.onReveal !== undefined) {
    const revealProps = handlers.revealButtonProps;
    items.push({
      id: 'reveal',
      label: t`定位文件`,
      disabled: revealProps?.disabled === true,
      ...(revealProps?.disabledReason === undefined ? {} : { disabledReason: revealProps.disabledReason }),
      onSelect: () => handlers.onReveal?.(demo),
    });
  }

  items.push({
    id: 'create-project',
    label: t`用 Agent 创作`,
    disabled: handlers.createButtonProps.disabled,
    ...(handlers.createButtonProps.disabledReason === undefined
      ? {}
      : { disabledReason: handlers.createButtonProps.disabledReason }),
    onSelect: () => handlers.onCreateProject(demo),
  });

  if (handlers.onDelete !== undefined) {
    const deleteProps = handlers.deleteButtonProps;
    items.push({
      id: 'delete',
      label: t`删除记录`,
      tone: 'destructive',
      separatorBefore: true,
      disabled: deleteProps?.disabled === true,
      ...(deleteProps?.disabledReason === undefined ? {} : { disabledReason: deleteProps.disabledReason }),
      onSelect: () => handlers.onDelete?.(demo),
    });
  }

  return items;
}

/** The one column 列配置 may not hide, and the id the sort map keys on. */
export const LIBRARY_PRIMARY_COLUMN = 'match';

export function libraryColumns(
  handlers: LibraryColumnHandlers,
): readonly DataTableColumn<DemoSummary>[] {
  return [
    {
      id: LIBRARY_PRIMARY_COLUMN,
      header: <Trans>比赛</Trans>,
      configLabel: t`比赛`,
      // The identity column cannot be switched off, and it is the one that
      // truncates: §10.3's rule is 「该截断的要 truncate」, and a 60-character
      // match name would otherwise push 状态 out of a 616px pane.
      hideable: false,
      truncate: true,
      minWidth: '136px',
      sortable: true,
      // `TableCell`'s contract: a truncated cell carries the full text as its
      // `title`, or a clipped 「Vitality vs G2 · I…」 has no way to be read.
      cell: (demo) => (
        <span className="text-base" title={demo.display_name}>
          {demo.display_name}
        </span>
      ),
    },
    {
      id: 'map',
      header: <Trans>地图</Trans>,
      configLabel: t`地图`,
      /* A width and no `truncate`. In the auto table a column without a width
         is sized by whatever rows happen to be on the page, so the headers
         shifted with every search and collapsed to their own labels on an
         empty result. The width is a floor, not a clip: without `truncate` a
         longer map name still widens the column, so 「de_mirage」 can never
         become 「de_mira…」 the way an earlier `9ch` + `truncate` pair made it.
         In px rather than `ch` because the floor also lives on the header
         cell, whose type differs from the body's — `DataTable` explains — and
         this column has to sit at the same pixel on an empty page. 76px fits
         display map names like 「Mirage」/「Ancient」 plus inline padding; a
         longer name widens it naturally. */
      width: '76px',
      sortable: true,
      cell: (demo) => <span title={demo.map_name}>{formatMapName(demo.map_name)}</span>,
    },
    {
      id: 'date',
      header: <Trans>日期</Trans>,
      configLabel: t`日期`,
      variant: 'numeric',
      /* px, like 地图: 「08-14 20:11」 is eleven mono characters at the body
         size, and a `ch` floor on the header would resolve smaller and let
         the column narrow on an empty page. */
      width: '92px',
      cell: (demo) => formatMatchDate(demo.match_date),
    },
    {
      id: 'duration',
      header: <Trans>时长</Trans>,
      configLabel: t`时长`,
      variant: 'numeric',
      width: '6ch',
      sortable: true,
      cell: (demo) => formatDuration(demo.duration_seconds),
    },
    {
      id: 'rounds',
      header: <Trans>回合</Trans>,
      configLabel: t`回合`,
      variant: 'numeric',
      /* 6ch matches the neighbour 时长 column and fits both two-digit round
         counts and the single-line header without claiming unnecessary slack. */
      width: '6ch',
      sortable: true,
      cell: (demo) => formatRounds(demo.total_rounds),
    },
    {
      id: 'source',
      header: <Trans>来源</Trans>,
      configLabel: t`来源`,
      /* Three fixed words (本地文件 / 监听目录 / 已导入), so the same reasoning as
         地图: a floor wide enough for the longest, never clipped. */
      width: '72px',
      cell: (demo) => <DemoSourceCell demo={demo} />,
    },
    {
      id: 'status',
      header: <Trans>状态</Trans>,
      configLabel: t`状态`,
      width: '11ch',
      sortable: true,
      cell: (demo) => <DemoStatusMark demo={demo} />,
    },
    {
      id: 'actions',
      headerLabel: t`行操作`,
      configLabel: t`行操作`,
      hideable: false,
      // Keep the contextual action visible; the secondary action shares a
      // compact menu so ordinary match names get the remaining table width.
      width: '84px',
      cell: (demo) => <RowAction demo={demo} handlers={handlers} />,
    },
  ];
}

function DemoSourceCell({ demo }: { demo: DemoSummary }) {
  const { i18n } = useLingui();
  return <>{i18n._(demoSourceLabel(demo.source))}</>;
}

/**
 * A row action that navigates. It stays a real anchor for middle-click and the
 * status bar, but borrows the ghost button box so every row action — link or
 * button — reads the same: no underline on one and plain text on the next.
 */
function RowLink({ to, children }: { to: string; children: ReactNode }) {
  const href = useHref(to);
  return (
    <Button asChild size="sm" variant="ghost">
      <a href={href}>{children}</a>
    </Button>
  );
}

/**
 * The artboard's fourth column of actions: 打开 · 分析 · 查看进度 · 重新定位,
 * one verb per status, all drawn as ghost buttons.
 *
 * 重新定位 is rendered disabled with its reason written on it rather than
 * omitted: the desktop bridge has no 「relink this demo」 command (only
 * `relinkMediaAsset`, which is for editor assets), and 「不隐藏、不静默失败」
 * applies to a missing backend the same way it applies to a missing service.
 */
function RowAction({
  demo,
  handlers,
}: {
  demo: DemoSummary;
  handlers: LibraryColumnHandlers;
}) {
  let existing: ReactNode;
  if (isDemoFileMissing(demo)) {
    existing = (
      <Button
        size="sm"
        variant="ghost"
        disabled
        disabledReason={t`暂不支持重新定位 Demo 文件`}
      >
        <Trans>重新定位</Trans>
      </Button>
    );
  } else if (demo.lifecycle_status === 'analyzing') {
    // 「查看进度」 — the run itself lives on the delivery task list, which is
    // where §7 puts 「分析、录制与导出的执行记录」.
    existing = (
      <RowLink to={taskCenterPath({ demoId: demo.id })}>
        <Trans>查看进度</Trans>
      </RowLink>
    );
  } else if (isDemoAnalysable(demo)) {
    existing = (
      <RowLink to={handlers.workspaceHref(demo)}>
        <Trans>打开</Trans>
      </RowLink>
    );
  } else {
    existing = (
      <Button
        size="sm"
        variant="ghost"
        {...handlers.analyseButtonProps}
        onClick={() => {
          handlers.onAnalyse(demo);
        }}
      >
        {/* A verb — Analyze. The bare 「分析」 msgid is the task-kind noun
            (Analysis) in `domain/task/taskVocabulary`. A failed run says it
            is a second attempt, so it does not read like a fresh Demo. */}
        {demo.lifecycle_status === 'failed'
          ? <Trans context="row-action">重新分析</Trans>
          : <Trans context="row-action">分析</Trans>}
      </Button>
    );
  }

  return (
    <span
      className="flex items-center justify-end gap-1"
      onClick={(event) => event.stopPropagation()}
      onKeyDown={(event) => event.stopPropagation()}
    >
      {existing}
      <OverflowMenu
        label={t`更多操作：${demo.display_name}`}
        iconOnly
        triggerLabel={<MoreHorizontal className="size-4" aria-hidden="true" />}
        triggerClassName="rounded-md hover:bg-action-hover"
        items={demoOverflowItems(demo, handlers)}
      />
    </span>
  );
}
