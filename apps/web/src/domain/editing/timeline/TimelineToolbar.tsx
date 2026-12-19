import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import {
  ChevronDown,
  ChevronLeft,
  ChevronRight,
  AudioLines,
  Captions,
  Film,
  Link2,
  Magnet,
  Redo2,
  Repeat2,
  SquareSplitHorizontal,
  SlidersHorizontal,
  Trash2,
  Type,
  Undo2,
  X,
} from 'lucide-react';
import type { ReactNode } from 'react';

import { Tooltip } from '../../../design/feedback';
import { Button, NativeSelect, cn } from '../../../design/primitives';
import { formatMillisecondTimecode } from '../../../design/timeline/timeScale';
import type { TimelineTrack } from '../../../shared/desktop/dto';
import type { TimelineClipChange } from '../timelineChangeProjection';
import type { TimelineCutTransition, TimelineTransitionAlignment } from '../timelineTransitions';
import { TimelineAdvancedMenus, type TimelineAdvancedMenusProps } from './TimelineAdvancedMenus';
import type { TrimModeEdit } from './types';

const TOOLBAR_DIVIDER = <span aria-hidden="true" className="mx-1 h-4 w-px flex-none bg-divider" />;
const ACTION_BUTTON_CLASS = 'size-7 flex-none rounded-md text-neutral-600 hover:not-disabled:bg-neutral-200 hover:not-disabled:text-text disabled:pointer-events-none';
/* Same segmented well as the tool strip, so history, edit and mode toggles read as three compact groups. */
const ACTION_GROUP_CLASS = 'flex flex-none items-center gap-0.5';

export interface TimelineToolbarProps extends TimelineAdvancedMenusProps {
  readonly docked: boolean;
  readonly simpleMode?: boolean | undefined;
  readonly tools: ReactNode;
  readonly viewControls: ReactNode;
  readonly addEditUnavailableReason: string;
  readonly snapEnabled: boolean;
  readonly advancedOperationsOpen: boolean;
  readonly trimModeEdit: TrimModeEdit | null;
  readonly activeTrimModeEdits: readonly TrimModeEdit[];
  readonly selectedCutTransition: TimelineCutTransition | null;
  readonly targetedTracks: readonly TimelineTrack[];
  readonly rangeStart: number | null;
  readonly rangeEnd: number | null;
  readonly reviewChangeCount: number;
  readonly changeFilter: 'all' | 'selected';
  readonly selectedChange: TimelineClipChange | null;
  readonly onToggleSnap: () => void;
  readonly onToggleAdvancedOperations: () => void;
  readonly onExitTrimMode: () => void;
  readonly onAlignSelectedCutTransition: (alignment: Exclude<TimelineTransitionAlignment, 'custom_start'>) => void;
  readonly onSelectAdjacentChange: (direction: -1 | 1) => void;
  readonly onChangeFilterChange: (filter: 'all' | 'selected') => void;
}

export function TimelineToolbar(props: TimelineToolbarProps) {
  const {
    docked,
    simpleMode = false,
    projectId,
    readOnly,
    tools,
    viewControls,
    canAddEdit,
    addEditUnavailableReason,
    canDelete,
    canUndo,
    canRedo,
    snapEnabled,
    advancedOperationsOpen,
    trimModeEdit,
    activeTrimModeEdits,
    selectedCutTransition,
    targetedTracks,
    linkedSelectionEnabled,
    rangeInSeconds,
    rangeOutSeconds,
    rangeStart,
    rangeEnd,
    loopPlaybackEnabled,
    reviewChangeCount,
    changeFilter,
    selectedChange,
    onAddEdit,
    onOpenTextClipDraft,
    onDeleteSelected,
    onUndo,
    onRedo,
    onToggleSnap,
    onToggleAdvancedOperations,
    onExitTrimMode,
    onAlignSelectedCutTransition,
    onToggleLinkedSelection,
    displaySettings, onToggleDisplaySetting, onChangeThumbnailMode,
    onRangeChange,
    onToggleLoopPlayback,
    onSelectAdjacentChange,
    onChangeFilterChange,
  } = props;

  return (
    <header data-timeline-toolbar className="@container/timeline-toolbar flex h-[var(--h-timeline-toolbar)] flex-none items-center gap-1 overflow-x-auto overflow-y-hidden border-b border-divider bg-surface-chrome px-2">
      {docked ? null : <h2 className="mr-2 flex-none text-base font-semibold"><Trans>时间轴</Trans></h2>}
      <span className={ACTION_GROUP_CLASS}>
      <Tooltip content={readOnly ? t`时间轴当前只读` : canUndo ? t`撤销上一次剪辑 (Ctrl/Cmd+Z)` : t`当前没有可撤销的剪辑`} side="bottom" wrap wrapFocusable={!canUndo || readOnly}>
        <Button
          variant="ghost"
          size="sm"
          icon
          className={ACTION_BUTTON_CLASS}
          aria-label={t`撤销上一次剪辑`}
          disabled={!canUndo || readOnly}
          onClick={onUndo}
        ><Undo2 className="size-4" aria-hidden="true" /></Button>
      </Tooltip>
      <Tooltip content={readOnly ? t`时间轴当前只读` : canRedo ? t`重做上一次剪辑 (Ctrl/Cmd+Shift+Z)` : t`当前没有可重做的剪辑`} side="bottom" wrap wrapFocusable={!canRedo || readOnly}>
        <Button
          variant="ghost"
          size="sm"
          icon
          className={ACTION_BUTTON_CLASS}
          aria-label={t`重做上一次剪辑`}
          disabled={!canRedo || readOnly}
          onClick={onRedo}
        ><Redo2 className="size-4" aria-hidden="true" /></Button>
      </Tooltip>
      </span>
      {TOOLBAR_DIVIDER}
      {simpleMode ? null : (
        <>
          {tools}
          {TOOLBAR_DIVIDER}
        </>
      )}
      <span className={ACTION_GROUP_CLASS}>
      <Tooltip content={canAddEdit ? t`在播放头分割 (Ctrl/Cmd+K)` : addEditUnavailableReason} side="bottom" wrap wrapFocusable={!canAddEdit}>
        <Button
          variant="ghost"
          size="sm"
          icon={!simpleMode}
          className={cn(simpleMode ? 'h-7 gap-1 rounded-md px-2 text-xs text-neutral-700 hover:not-disabled:bg-neutral-200 hover:not-disabled:text-text' : ACTION_BUTTON_CLASS)}
          aria-label={t`在播放头分割 (Ctrl/Cmd+K)`}
          disabled={!canAddEdit}
          onClick={onAddEdit}
        >
          <SquareSplitHorizontal className="size-4" aria-hidden="true" />
          {simpleMode ? <span><Trans>分割</Trans></span> : null}
        </Button>
      </Tooltip>
      <Tooltip content={readOnly ? t`时间轴当前只读` : canDelete ? t`删除所选片段 (Delete)` : t`先选中可编辑的片段`} side="bottom" wrap wrapFocusable={!canDelete || readOnly}>
        <Button
          variant="ghost"
          size="sm"
          icon={!simpleMode}
          className={cn(
            simpleMode ? 'h-7 gap-1 rounded-md px-2 text-xs text-neutral-700' : ACTION_BUTTON_CLASS,
            'hover:not-disabled:bg-fail-surface hover:not-disabled:text-fail-text',
          )}
          aria-label={t`删除所选片段 (Delete)`}
          disabled={!canDelete}
          onClick={onDeleteSelected}
        >
          <Trash2 className="size-4" aria-hidden="true" />
          {simpleMode ? <span><Trans>删除</Trans></span> : null}
        </Button>
      </Tooltip>
      {simpleMode ? (
        <>
          <Button
            variant="ghost"
            size="sm"
            className="h-7 gap-1 rounded-md px-2 text-xs text-neutral-700 hover:not-disabled:bg-neutral-200 hover:not-disabled:text-text"
            disabled={readOnly}
            onClick={() => onOpenTextClipDraft('caption')}
          >
            <Captions className="size-3.5" aria-hidden="true" />
            <span><Trans>添加字幕</Trans></span>
          </Button>
          <Button
            variant="ghost"
            size="sm"
            className="h-7 gap-1 rounded-md px-2 text-xs text-neutral-700 hover:not-disabled:bg-neutral-200 hover:not-disabled:text-text"
            disabled={readOnly}
            onClick={() => onOpenTextClipDraft('text')}
          >
            <Type className="size-3.5" aria-hidden="true" />
            <span><Trans>添加文字</Trans></span>
          </Button>
        </>
      ) : null}
      </span>
      {TOOLBAR_DIVIDER}
      <span className={ACTION_GROUP_CLASS}>
      {simpleMode ? null : (
        <Tooltip content={t`切换链接选择`} side="bottom">
          <Button variant="ghost" size="sm" icon aria-label={t`切换链接选择`} aria-pressed={linkedSelectionEnabled}
            className={cn(ACTION_BUTTON_CLASS, linkedSelectionEnabled && 'bg-accent-100 text-accent-700')} onClick={onToggleLinkedSelection}>
            <Link2 className="size-4" aria-hidden="true" />
          </Button>
        </Tooltip>
      )}
      <Tooltip content={snapEnabled ? t`吸附已开启 (S)` : t`吸附已关闭 (S)`} side="bottom">
        <Button
          variant="ghost"
          size="sm"
          icon
          className={cn(ACTION_BUTTON_CLASS, snapEnabled && 'bg-accent-100 text-accent-700 hover:not-disabled:bg-accent-100 hover:not-disabled:text-accent-700')}
          aria-label={t`切换时间轴吸附`}
          aria-pressed={snapEnabled}
          onClick={onToggleSnap}
        ><Magnet className="size-4" aria-hidden="true" /></Button>
      </Tooltip>
      {simpleMode ? null : (
        <Tooltip content={t`高级时间轴操作`} side="bottom">
        <Button
          variant="ghost"
          size="sm"
          className={cn('flex-none gap-0.5 rounded-sm px-1.5 text-xs text-neutral-600 hover:not-disabled:bg-bg hover:not-disabled:text-text', advancedOperationsOpen && 'bg-accent-100 text-accent-700 hover:not-disabled:bg-accent-100 hover:not-disabled:text-accent-700')}
          aria-label={t`高级时间轴操作`}
          aria-expanded={advancedOperationsOpen}
          aria-controls={`timeline-advanced-${projectId}`}
          onClick={onToggleAdvancedOperations}
        >
          <SlidersHorizontal className="size-3.5" aria-hidden="true" />
          <span className="sr-only"><Trans>高级操作</Trans></span>
          <ChevronDown className={cn('size-3', advancedOperationsOpen && 'rotate-180')} aria-hidden="true" />
        </Button>
        </Tooltip>
      )}
      </span>
      {trimModeEdit === null ? null : (
        <Tooltip content={t`←/→ 调整 1 帧；Shift 调整 5 帧；Ctrl/Shift 点击剪辑点切换多选；Space 或 J/K/L 循环预览`} side="bottom">
          <span className="flex h-[var(--h-ctl-sm)] flex-none items-center gap-1.5 rounded-sm border border-accent-300 bg-accent-100 px-2 text-xs text-accent-700" role="status" aria-label={t`修剪模式`}>
            <strong><Trans>修剪模式</Trans> · {activeTrimModeEdits.length}</strong>
            <span className="font-mono">{formatMillisecondTimecode(trimModeEdit.editTime)}</span>
            <Button variant="ghost" size="xs" className="h-auto rounded-sm px-1 text-accent-700 hover:not-disabled:bg-accent-200" aria-label={t`退出修剪模式`} onClick={onExitTrimMode}>×</Button>
          </span>
        </Tooltip>
      )}
      {selectedCutTransition === null ? null : (
        <span className="flex h-[var(--h-ctl-sm)] flex-none items-center overflow-hidden rounded-sm border border-accent-300 bg-accent-100 text-xs text-accent-700">
          <span className="max-w-28 truncate px-2 font-medium">{selectedCutTransition.channel === 'video' ? t`视频转场` : t`音频转场`} · {selectedCutTransition.kind}</span>
          {([
            ['end_at_cut', t`到剪辑点结束`],
            ['center_at_cut', t`以剪辑点为中心`],
            ['start_at_cut', t`从剪辑点开始`],
          ] as const).map(([alignment, label]) => (
            <Tooltip key={alignment} content={label} side="bottom">
              <Button
                variant="ghost"
                size="sm"
                className={cn('rounded-none border-0 border-l border-accent-200 px-1.5 font-mono text-xs text-accent-700 hover:not-disabled:bg-accent-200', selectedCutTransition.alignment === alignment && 'bg-accent-200 font-semibold')}
                aria-label={label}
                aria-pressed={selectedCutTransition.alignment === alignment}
                disabled={readOnly}
                onClick={() => onAlignSelectedCutTransition(alignment)}
              >{alignment === 'end_at_cut' ? '◀|' : alignment === 'center_at_cut' ? '◀|▶' : '|▶'}</Button>
            </Tooltip>
          ))}
        </span>
      )}
      {!simpleMode && advancedOperationsOpen ? <TimelineAdvancedMenus {...props} /> : null}
      <span className="sr-only">
        <Trans>目标：</Trans>{targetedTracks.map((track) => track.name).join('、') || '—'}
      </span>
      {rangeInSeconds === null && rangeOutSeconds === null ? null : (
        <Tooltip content={rangeStart !== null && rangeEnd !== null ? `${formatMillisecondTimecode(rangeStart)}–${formatMillisecondTimecode(rangeEnd)}` : formatMillisecondTimecode(rangeInSeconds ?? rangeOutSeconds ?? 0)} side="bottom">
          <Button variant="ghost" size="sm" className="gap-1.5 rounded-sm bg-accent-100 px-2 text-xs text-accent-700 hover:not-disabled:bg-accent-200" aria-label={t`清除入出点`} onClick={() => onRangeChange(null, null)}>
            {rangeInSeconds === null ? <Trans>出点已设置</Trans> : rangeOutSeconds === null ? <Trans>入点已设置</Trans> : <Trans>播放范围已设置</Trans>}
            <X className="size-3" aria-hidden="true" />
          </Button>
        </Tooltip>
      )}
      {loopPlaybackEnabled ? (
        <Tooltip content={t`关闭循环播放`} side="bottom">
          <Button variant="ghost" size="sm" className="gap-1.5 rounded-sm bg-accent-100 px-2 text-xs text-accent-700 hover:not-disabled:bg-accent-200" aria-label={t`关闭循环播放`} aria-pressed onClick={onToggleLoopPlayback}>
            <Repeat2 className="size-3.5" aria-hidden="true" /><Trans>循环</Trans>
          </Button>
        </Tooltip>
      ) : null}
      {reviewChangeCount === 0 ? null : (
        <>
          {TOOLBAR_DIVIDER}
          <span className="flex h-[var(--h-ctl-sm)] flex-none items-center overflow-hidden rounded-sm border border-divider">
            <span className="whitespace-nowrap px-2 text-xs tabular-nums text-neutral-600"><Trans>{reviewChangeCount} 处修改</Trans></span>
            <Button variant="ghost" size="sm" icon className="rounded-none border-0 border-l border-divider text-text" aria-label={t`上一个修改`} onClick={() => onSelectAdjacentChange(-1)}><ChevronLeft className="size-3.5" aria-hidden="true" /></Button>
            <Button variant="ghost" size="sm" icon className="rounded-none border-0 border-l border-divider text-text" aria-label={t`下一个修改`} onClick={() => onSelectAdjacentChange(1)}><ChevronRight className="size-3.5" aria-hidden="true" /></Button>
          </span>
          <NativeSelect
            size="sm"
            aria-label={t`修改筛选`}
            className="w-auto flex-none rounded-sm border-divider text-xs"
            value={changeFilter}
            onChange={(event) => onChangeFilterChange(event.currentTarget.value as 'all' | 'selected')}
          >
            <option value="all"><Trans>全部修改</Trans></option>
            <option value="selected" disabled={selectedChange === null}><Trans>所选修改</Trans></option>
          </NativeSelect>
        </>
      )}
      <span className="hidden items-center gap-0.5 @min-[980px]/timeline-toolbar:flex">
        <Tooltip content={t`视频缩略图：连续帧`} side="bottom">
          <Button variant="ghost" size="sm" icon aria-label={t`视频缩略图：连续帧`} aria-pressed={displaySettings.thumbnailMode === 'frames'}
            className={cn(ACTION_BUTTON_CLASS, displaySettings.thumbnailMode === 'frames' && 'bg-accent-100 text-accent-700')}
            onClick={() => onChangeThumbnailMode(displaySettings.thumbnailMode === 'frames' ? 'none' : 'frames')}>
            <Film className="size-4" aria-hidden="true" />
          </Button>
        </Tooltip>
        <Tooltip content={t`音频波形`} side="bottom">
          <Button variant="ghost" size="sm" icon aria-label={t`音频波形`} aria-pressed={displaySettings.waveforms}
            className={cn(ACTION_BUTTON_CLASS, displaySettings.waveforms && 'bg-accent-100 text-accent-700')}
            onClick={() => onToggleDisplaySetting('waveforms')}>
            <AudioLines className="size-4" aria-hidden="true" />
          </Button>
        </Tooltip>
      </span>
      {viewControls}
    </header>
  );
}
