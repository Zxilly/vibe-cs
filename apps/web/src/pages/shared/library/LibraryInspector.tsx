/*
 * pages/library — the right-hand 「比赛详情」 of 「02 Demo 资料库」.
 *
 * `design/layout/Inspector` is the shell, and it already carries the §8 rule 2
 * behaviour: docked at `--w-inspector` above the 1100px breakpoint, and below it
 * a 46px summary strip plus a召-out drawer. **No media query is written here** —
 * the component observes the breakpoint itself, and the primary action is
 * passed as `summaryActions` so that it stays on the strip when the panel
 * folds (§8: 主动作在任何宽度下保持可见).
 *
 * ## The primary action, by state
 *
 *   ready       `workspaceLabel` → `onOpenWorkspace`. The page names the
 *               action, because what the match workspace is *for* depends on
 *               where the user came from — 「从 Demo 创建剪辑」 when a project
 *               sent them here to collect clips, 「打开比赛工作区」 otherwise —
 *               and this shared page does not know which mode is on.
 *   analysing   「查看分析进度」 → `onViewAnalysis`, the same place the table
 *               row's 「查看」 goes. A disabled 「开始分析」 with no reason was
 *               what stood here before.
 *   failed      「重新分析」 → `onAnalyse`, with a warning whose action opens
 *               this Demo's analysis runs in the task center
 *               (`onViewFailure`): the reason lives on the run, not on the
 *               Demo record.
 *   otherwise   「开始分析」 → `onAnalyse`.
 *
 * ## What the artboard draws and the wire cannot answer
 *
 * The drawn panel has 文件 / 大小 / 校验 / 位置, an 分析历史 timeline and 备注.
 * `normalizeDemo` keeps `filename` and `path` and drops `file_size` and
 * `content_sha256`, so 大小 and 校验 are **not rendered as empty rows** — an
 * always-blank field claims a value exists. 分析历史 needs the run list for one
 * demo, which is `data/tasks.ts` territory (phase 3a) and has no per-demo query
 * on the bridge; the panel shows the one run state that *is* addressable — the
 * record's own 「分析中」, drawn by `DemoStatusMark` exactly as the table draws
 * it — and nothing more. Both gaps are reported.
 *
 * 备注 is editable in place, because it is the one field of the drawn panel the
 * wire accepts a write for (`DemoUpdate.remark`). A save is explicit: an
 * auto-save would fight the 5-second edit-notification window §4.5.4 defines
 * for the Agent, and this page has no such notifier.
 */

import { t } from '@lingui/core/macro';
import { useLingui } from '@lingui/react';
import { Trans } from '@lingui/react/macro';
import { FolderOpen, MapPin, Play, Plus, Sparkles, Tag, Trash2, X } from 'lucide-react';
import { useEffect, useState, type ReactNode } from 'react';

import { Skeleton } from '../../../design/data';
import { Inspector, OverflowMenu } from '../../../design/layout';
import { Alert } from '../../../design/feedback';
import { Badge, Button, Input, Surface } from '../../../design/primitives';
import type { DemoMetadata, ReviewTag } from '../../../shared/desktop/dto';
import type { DemoSummary } from '../../../shared/desktop/viewModels';
import { DemoStatusMark } from './DemoStatusMark';
import type { ActionAvailability } from './libraryColumns';
import {
  demoSourceLabel,
  EMPTY_CELL,
  formatDateTime,
  formatDuration,
  formatFileLocation,
  formatMapName,
  formatMatchDate,
  formatMatchup,
  formatRounds,
  formatScore,
  isDemoAnalysable,
  isDemoFileMissing,
} from './libraryFormat';

export interface LibraryInspectorProps {
  readonly demo: DemoSummary | undefined;
  readonly metadata: DemoMetadata | undefined;
  readonly loading: boolean;
  readonly error: string | null;
  readonly onRetry: () => void;
  /** The record's lifecycle is `analyzing` — picks 「查看分析进度」. */
  readonly analysing: boolean;
  readonly startingAnalysis: boolean;
  readonly startingPlayback: boolean;

  /** What the primary action is called while the workspace can be opened. */
  readonly workspaceLabel: ReactNode;
  readonly onOpenWorkspace: () => void;
  readonly onAnalyse: () => void;
  /** 「查看分析进度」 — where the running analysis can be watched. */
  readonly onViewAnalysis: () => void;
  /** Opens this Demo's analysis runs, where its failure reason is recorded. */
  readonly onViewFailure: () => void;
  readonly onPlay: () => void;
  /** 「定位文件」 — reveal the demo in the file manager. */
  readonly onReveal: () => void;
  readonly revealButtonProps: ActionAvailability;
  readonly onCreateProject?: (() => void) | undefined;
  readonly creatingProject?: boolean | undefined;
  readonly onDelete?: (() => void) | undefined;
  readonly deleting?: boolean | undefined;
  readonly availableTags?: readonly ReviewTag[] | undefined;
  readonly onAddTag?: ((tagId: string) => void) | undefined;
  readonly onRemoveTag?: ((tagId: string) => void) | undefined;
  readonly onCreateTag?: ((name: string) => Promise<void>) | undefined;
  readonly updatingTags?: boolean | undefined;
  readonly onSaveRemark: (remark: string) => void;
  readonly savingRemark: boolean;

  /** Test seam for the §8 breakpoint; production leaves it to the component. */
  readonly collapsed?: boolean | undefined;
}

export function LibraryInspector({
  demo,
  metadata,
  loading,
  error,
  onRetry,
  analysing,
  startingAnalysis,
  startingPlayback,
  workspaceLabel,
  onOpenWorkspace,
  onAnalyse,
  onViewAnalysis,
  onViewFailure,
  onPlay,
  onReveal,
  revealButtonProps,
  onCreateProject,
  creatingProject = false,
  onDelete,
  deleting = false,
  availableTags,
  onAddTag,
  onRemoveTag,
  onCreateTag,
  updatingTags = false,
  onSaveRemark,
  savingRemark,
  collapsed,
}: LibraryInspectorProps) {
  const { i18n } = useLingui();
  const [remark, setRemark] = useState(demo?.remark ?? '');
  const [creatingTag, setCreatingTag] = useState(false);
  const [newTagName, setNewTagName] = useState('');

  // Following the selection is the point: the panel is a view of whichever row
  // is active, and a stale draft belonging to a different match would be worse
  // than losing an unsaved word.
  useEffect(() => {
    // oxlint-disable-next-line react/set-state-in-effect -- follows the active demo's saved remark
    setRemark(demo?.remark ?? '');
    setCreatingTag(false);
    setNewTagName('');
  }, [demo?.id, demo?.remark]);

  if (demo === undefined) {
    return (
      <Inspector
        label={t`比赛详情`}
        title={<Trans>比赛详情</Trans>}
        summary={<Trans>未选中比赛</Trans>}
        {...(collapsed === undefined ? {} : { collapsed })}
      >
        {loading ? (
          <div role="status" aria-busy="true" className="flex flex-col gap-4">
            <div className="flex flex-col gap-2">
              <Skeleton width="72%" className="h-5" />
              <Skeleton width="56%" className="h-3.5" />
            </div>
            <Skeleton width="4.5rem" className="h-5 rounded-sm" />
            <div className="flex flex-col gap-2.5">
              {INSPECTOR_SKELETON_ROWS.map((valueWidth, index) => (
                // oxlint-disable-next-line react/no-array-index-key -- a static, never-reordered list; the position is the identity
                <div key={index} className="grid grid-cols-[5rem_minmax(0,1fr)] items-center gap-3">
                  <Skeleton width="3.5rem" />
                  <Skeleton width={valueWidth} />
                </div>
              ))}
            </div>
            <p className="text-xs text-neutral-600">
              <Trans>正在读取</Trans>
            </p>
          </div>
        ) : (
          <p className="text-base leading-normal text-neutral-700">
            <Trans>在左侧选一场比赛，这里会显示它的文件、状态与下一步。</Trans>
          </p>
        )}
        {error === null ? null : (
          <Alert variant="danger" action={{ label: <Trans>重试</Trans>, onAction: onRetry }}>
            {error}
          </Alert>
        )}
      </Inspector>
    );
  }

  const canOpenWorkspace = isDemoAnalysable(demo);
  const missingFile = isDemoFileMissing(demo);
  const analysisFailed = demo.lifecycle_status === 'failed';
  const mapLabel = formatMapName(demo.map_name);
  const matchup = formatMatchup(demo);
  const score = formatScore(demo);
  const duration = formatDuration(demo.duration_seconds);
  const remarkDirty = remark !== demo.remark;

  const primaryAction = (size: 'sm' | 'lg') => {
    if (canOpenWorkspace) {
      return (
        <Button size={size} variant="primary" block={size === 'lg'} onClick={onOpenWorkspace}>
          {workspaceLabel}
        </Button>
      );
    }
    if (analysing) {
      return (
        <Button size={size} variant="primary" block={size === 'lg'} onClick={onViewAnalysis}>
          <Trans>查看分析进度</Trans>
        </Button>
      );
    }
    return (
      <Button
        size={size} variant="primary" block={size === 'lg'} onClick={onAnalyse}
        disabled={missingFile || startingAnalysis}
        disabledReason={missingFile ? t`Demo 文件缺失，无法分析` : startingAnalysis ? t`正在提交分析任务` : undefined}
      >
        {analysisFailed ? <Trans>重新分析</Trans> : <Trans>开始分析</Trans>}
      </Button>
    );
  };

  const showSummaryMap =
    mapLabel !== EMPTY_CELL && !demo.display_name.toLowerCase().includes(mapLabel.toLowerCase());

  return (
    <Inspector
      label={t`比赛详情`}
      title={<Trans>比赛详情</Trans>}
      summary={
        showSummaryMap ? (
          <Trans>
            选中 {demo.display_name} · {mapLabel}
          </Trans>
        ) : (
          <Trans>选中 {demo.display_name}</Trans>
        )
      }
      {...(collapsed === undefined ? {} : { collapsed })}
      summaryActions={primaryAction('sm')}
      footer={
        <>
          {primaryAction('lg')}
          <div className="flex flex-wrap gap-1.5">
            <Button
              size="sm"
              grow
              className="gap-1.5 px-2.5 text-xs"
              onClick={onPlay}
              disabled={missingFile || startingPlayback}
              disabledReason={missingFile ? t`Demo 文件缺失，无法回放` : startingPlayback ? t`正在启动回放` : undefined}
            >
              <Play className="size-3.5 shrink-0" aria-hidden="true" />
              <Trans>游戏内回放</Trans>
            </Button>
            <Button
              size="sm"
              grow
              className="gap-1.5 px-2.5 text-xs"
              {...revealButtonProps}
              onClick={onReveal}
            >
              <FolderOpen className="size-3.5 shrink-0" aria-hidden="true" />
              <Trans>定位文件</Trans>
            </Button>
            {onCreateProject === undefined ? null : (
              <Button
                size="sm"
                grow
                className="gap-1.5 px-2.5 text-xs"
                disabled={creatingProject}
                disabledReason={creatingProject ? t`正在创建作品` : undefined}
                onClick={onCreateProject}
              >
                <Sparkles className="size-3.5 shrink-0" aria-hidden="true" />
                <Trans>用 Agent 创作</Trans>
              </Button>
            )}
          </div>
          {onDelete === undefined ? null : (
            <div className="flex items-center justify-end border-t border-divider/60 pt-1.5">
              <Button
                size="xs"
                variant="ghost"
                disabled={deleting}
                disabledReason={deleting ? t`正在删除` : undefined}
                onClick={onDelete}
                className="gap-1.5 text-fail-text hover:not-disabled:bg-fail-surface hover:not-disabled:text-fail-text"
              >
                <Trash2 className="size-3.5 shrink-0" aria-hidden="true" />
                <Trans>删除记录</Trans>
              </Button>
            </div>
          )}
        </>
      }
    >
      {error === null ? null : (
        <Alert variant="danger" action={{ label: <Trans>重试</Trans>, onAction: onRetry }}>
          {error}
        </Alert>
      )}

      {analysisFailed ? (
        <Alert variant="warning" action={{ label: <Trans>查看失败原因</Trans>, onAction: onViewFailure }}>
          <Trans>上次分析没有完成，回合与回放暂不可用。</Trans>
        </Alert>
      ) : null}

      <header className="flex flex-col gap-2">
        <div className="flex flex-wrap items-center gap-1.5">
          {mapLabel !== EMPTY_CELL ? (
            <Badge variant="neutral" className="gap-1 border-divider/80 font-medium text-text">
              <MapPin className="size-3 shrink-0 text-neutral-500" aria-hidden="true" />
              <span title={demo.map_name}>{mapLabel}</span>
            </Badge>
          ) : null}
          {/* 「分析中」 with its live spinner is the whole of what is known: no
              percentage, because `AnalysisRun` reports a stage and no denominator. */}
          <DemoStatusMark demo={demo} />
        </div>

        <h3 className="font-heading text-lg font-semibold leading-snug text-text break-words">
          {demo.display_name}
        </h3>

        {/* Each number says what it is: 「Aurora 13 : 11 Meridian」 and 「时长 41:02」
            are both colon-separated digits, and side by side without a label
            the score read as a second clock. */}
        {matchup !== null || score !== EMPTY_CELL || demo.total_rounds > 0 || duration !== EMPTY_CELL ? (
          <div className="flex flex-wrap items-center gap-1.5">
            {matchup !== null ? (
              <span className="inline-flex items-center rounded-md border border-accent-200 bg-accent-100/80 px-2 py-0.5 font-mono text-xs font-medium tabular-nums text-accent-800">
                {matchup}
              </span>
            ) : score !== EMPTY_CELL ? (
              <span className="inline-flex items-center rounded-md border border-accent-200 bg-accent-100/80 px-2 py-0.5 font-mono text-xs font-medium tabular-nums text-accent-800">
                <Trans>比分 {score}</Trans>
              </span>
            ) : null}
            {demo.total_rounds > 0 ? (
              <span className="inline-flex items-center rounded-md border border-divider/80 bg-surface-chrome px-2 py-0.5 text-xs tabular-nums text-neutral-700">
                <Trans>{formatRounds(demo.total_rounds)} 回合</Trans>
              </span>
            ) : null}
            {duration !== EMPTY_CELL ? (
              <span className="inline-flex items-center rounded-md border border-divider/80 bg-surface-chrome px-2 py-0.5 font-mono text-xs tabular-nums text-neutral-700">
                <Trans>时长 {duration}</Trans>
              </span>
            ) : null}
          </div>
        ) : null}
      </header>

      <Surface tone="subtle" padding="sm" className="flex flex-col gap-2.5">
        <dl className="flex flex-col gap-1.5 text-sm">
          <DetailRow term={<Trans>文件</Trans>} value={demo.filename} mono />
          <DetailRow term={<Trans>位置</Trans>} value={formatFileLocation(demo.path)} mono />
          <DetailRow term={<Trans>来源</Trans>} value={i18n._(demoSourceLabel(demo.source))} />
        </dl>
        <dl className="grid grid-cols-2 gap-x-3 gap-y-1.5 border-t border-divider/70 pt-2.5 text-xs">
          <CompactMetric term={<Trans>比赛时间</Trans>} value={formatMatchDate(demo.match_date)} mono />
          <CompactMetric term={<Trans>入库时间</Trans>} value={formatDateTime(demo.cataloged_at)} mono />
        </dl>
      </Surface>

      {(() => {
        const appliedTags = metadata?.tags ?? [];
        const appliedIds = new Set(appliedTags.map((tag) => tag.id));
        const unappliedTags = (availableTags ?? []).filter((tag) => !appliedIds.has(tag.id));
        const canManageTags = onAddTag !== undefined || onRemoveTag !== undefined || onCreateTag !== undefined;
        if (!canManageTags && appliedTags.length === 0) return null;

        const trimmedTag = newTagName.trim();
        const duplicateTag = trimmedTag !== '' && (availableTags ?? []).some(
          (tag) => tag.name.trim().toLowerCase() === trimmedTag.toLowerCase(),
        );
        const submitNewTag = () => {
          if (trimmedTag === '' || duplicateTag || updatingTags || onCreateTag === undefined) return;
          void onCreateTag(trimmedTag).then(() => {
            setNewTagName('');
            setCreatingTag(false);
          }).catch(() => undefined);
        };

        return (
          <section className="border-t border-divider pt-3.5" data-inspector-tags="">
            <div className="mb-2 flex items-center justify-between gap-2">
              <h4 className="inline-flex items-center gap-1.5 font-heading text-xs font-medium tracking-caps text-neutral-600">
                <Tag className="size-3.5 text-neutral-500" aria-hidden="true" />
                <Trans>标签</Trans>
              </h4>
              {canManageTags ? (
                <div className="flex items-center gap-1">
                  {onAddTag !== undefined && unappliedTags.length > 0 ? (
                    <OverflowMenu
                      label={t`为这场比赛添加标签`}
                      triggerLabel={<Trans>添加标签</Trans>}
                      triggerClassName="h-6 rounded-sm px-2 text-xs text-accent-700"
                      items={unappliedTags.map((tag) => ({
                        id: tag.id,
                        label: tag.name,
                        disabled: updatingTags,
                        onSelect: () => onAddTag(tag.id),
                      }))}
                    />
                  ) : null}
                  {onCreateTag !== undefined ? (
                    <Button
                      size="xs"
                      variant="ghost"
                      disabled={updatingTags}
                      onClick={() => {
                        setCreatingTag((open) => !open);
                        setNewTagName('');
                      }}
                    >
                      <Plus size={12} aria-hidden="true" />
                      <Trans>新建标签</Trans>
                    </Button>
                  ) : null}
                </div>
              ) : null}
            </div>

            {appliedTags.length > 0 ? (
              <div className="flex flex-wrap gap-1.5">
                {appliedTags.map((tag) => (
                  <Badge key={tag.id} variant="accent" className="gap-1">
                    <span>{tag.name}</span>
                    {onRemoveTag === undefined ? null : (
                      <Button
                        variant="ghost"
                        size="xs"
                        icon
                        disabled={updatingTags}
                        aria-label={t`移除标签 ${tag.name}`}
                        onClick={() => onRemoveTag(tag.id)}
                        className="-mr-1 size-4 rounded-sm border-0 text-current/80 hover:not-disabled:text-current"
                      >
                        <X size={11} aria-hidden="true" />
                      </Button>
                    )}
                  </Badge>
                ))}
              </div>
            ) : (
              <p className="text-xs text-neutral-600">
                <Trans>还没有标签</Trans>
              </p>
            )}

            {creatingTag ? (
              <div className="mt-2.5 flex flex-col gap-1.5">
                <div className="flex items-center gap-1.5">
                  <Input
                    size="sm"
                    aria-label={t`新标签名称`}
                    placeholder={t`输入标签名，按 Enter 创建`}
                    value={newTagName}
                    disabled={updatingTags}
                    invalid={duplicateTag}
                    onChange={(event) => setNewTagName(event.target.value)}
                    onKeyDown={(event) => {
                      if (event.key === 'Enter') {
                        event.preventDefault();
                        submitNewTag();
                      } else if (event.key === 'Escape') {
                        setCreatingTag(false);
                        setNewTagName('');
                      }
                    }}
                  />
                  <Button
                    size="sm"
                    variant="secondary"
                    disabled={updatingTags || trimmedTag === '' || duplicateTag}
                    onClick={submitNewTag}
                  >
                    <Trans>添加</Trans>
                  </Button>
                </div>
                {duplicateTag ? (
                  <p className="text-xs text-fail-text">
                    <Trans>已有同名标签，可直接从「添加标签」选择。</Trans>
                  </p>
                ) : null}
              </div>
            ) : null}
          </section>
        );
      })()}

      <section className="border-t border-divider pt-3.5">
        <h4 className="mb-2 font-heading text-xs font-medium tracking-caps text-neutral-600">
          <Trans>备注</Trans>
        </h4>
        <Input
          size="sm"
          aria-label={t`备注`}
          value={remark}
          disabled={savingRemark}
          placeholder={t`写下这场值得回头看的地方`}
          onChange={(event) => {
            setRemark(event.target.value);
          }}
          onKeyDown={(event) => {
            if (event.key === 'Enter' && remarkDirty && !savingRemark) {
              onSaveRemark(remark);
            }
          }}
        />
        {remarkDirty || savingRemark ? (
          <div className="mt-2 flex justify-end">
            <Button
              size="sm"
              variant="secondary"
              disabled={savingRemark}
              onClick={() => {
                onSaveRemark(remark);
              }}
            >
              <Trans>保存备注</Trans>
            </Button>
          </div>
        ) : null}
      </section>
    </Inspector>
  );
}

const INSPECTOR_SKELETON_ROWS = ['78%', '88%', '46%', '62%', '68%'] as const;

function DetailRow({
  term,
  value,
  mono = false,
}: {
  term: ReactNode;
  value: string;
  mono?: boolean;
}) {
  return (
    <div className="grid grid-cols-[3.5rem_minmax(0,1fr)] items-baseline gap-2.5">
      <dt className="flex-none text-xs text-neutral-600">{term}</dt>
      <dd
        className={
          mono
            ? 'min-w-0 truncate font-mono text-xs tabular-nums text-text'
            : 'min-w-0 truncate text-xs font-medium text-text'
        }
        title={value}
      >
        {value}
      </dd>
    </div>
  );
}

function CompactMetric({
  term,
  value,
  mono = false,
}: {
  term: ReactNode;
  value: string;
  mono?: boolean;
}) {
  return (
    <div className="flex min-w-0 flex-col gap-0.5">
      <dt className="text-xs text-neutral-600">{term}</dt>
      <dd
        className={
          mono
            ? 'min-w-0 truncate font-mono text-xs tabular-nums text-text'
            : 'min-w-0 truncate text-xs font-medium text-text'
        }
        title={value}
      >
        {value}
      </dd>
    </div>
  );
}
