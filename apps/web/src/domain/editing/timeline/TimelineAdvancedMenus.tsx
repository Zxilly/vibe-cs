import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import {
  Bookmark,
  ChevronLeft,
  ChevronRight,
  Download,
  Eye,
  Scissors,
  SquarePlus,
} from 'lucide-react';

import { Tooltip } from '../../../design/feedback';
import { OverflowMenu } from '../../../design/layout';
import { Button } from '../../../design/primitives';
import type {
  EditingDocument,
  EditorMarker,
  ExportJobRecord,
  NestedSequenceMedia,
  TimelineClip,
  TimelineTrack,
} from '../../../shared/desktop/dto';
import { adjacentCaptionClip } from '../captionEditing';
import { adjacentMarker } from '../timelineNavigation';
import type { PendingDestructiveAction, TimelineDisplaySettings } from './types';

export interface TimelineAdvancedMenusProps {
  readonly projectId: string;
  readonly document: EditingDocument;
  readonly readOnly: boolean;
  readonly playheadSeconds: number;
  readonly editPlayheadSeconds: number;
  readonly rangeInSeconds: number | null;
  readonly rangeOutSeconds: number | null;
  readonly loopPlaybackEnabled: boolean;
  readonly linkedSelectionEnabled: boolean;
  readonly sharedLinkGroupId: string | null;
  readonly canChangeLinks: boolean;
  readonly canAddEdit: boolean;
  readonly canLiftRange: boolean;
  readonly canExtractRange: boolean;
  readonly canRippleTrimToPlayhead: boolean;
  readonly matchFrameClip: TimelineClip | null;
  readonly selectedClips: readonly TimelineClip[];
  readonly selectedClipIds: readonly string[];
  readonly canToggleClipEnabled: boolean;
  readonly canGroup: boolean;
  readonly canUngroup: boolean;
  readonly canCreateNestedSequence: boolean;
  readonly nestedSequencePending: boolean;
  readonly selectedNestedClip: TimelineClip | null;
  readonly selectedNestedMedia: NestedSequenceMedia | null;
  readonly selectedEditPoint: { readonly clipId: string; readonly edge: 'start' | 'end' } | null;
  readonly canCopy: boolean;
  readonly canDuplicate: boolean;
  readonly canCopyTransition: boolean;
  readonly canDelete: boolean;
  readonly canPaste: boolean;
  readonly canPasteTransition: boolean;
  readonly canPasteAttributes: boolean;
  readonly canCloseSelectedGap: boolean;
  readonly canCloseAllGaps: boolean;
  readonly canUndo: boolean;
  readonly canRedo: boolean;
  readonly selectedMarker: EditorMarker | null;
  readonly captions: readonly TimelineClip[];
  readonly nativeShellAvailable: boolean;
  readonly displaySettings: TimelineDisplaySettings;
  readonly smoothScrollEnabled: boolean;
  readonly renderPreviewPending: boolean;
  readonly renderPreviews: readonly ExportJobRecord[];
  readonly previewRangeStart: number | null;
  readonly previewRangeEnd: number | null;
  readonly hasDefaultVideoTransition: boolean;
  readonly hasDefaultAudioTransition: boolean;
  readonly onAddTrack: (kind: TimelineTrack['kind']) => void;
  readonly onOpenTextClipDraft: (kind: 'text' | 'caption') => void;
  readonly onNavigateCaption: (direction: -1 | 1) => void;
  readonly onExportCaptions: () => void;
  readonly onNavigateEditPoint: (direction: -1 | 1) => void;
  readonly onToggleLinkedSelection: () => void;
  readonly onToggleSelectedClipLinks: () => void;
  readonly onAddEdit: () => void;
  readonly onApplyDefaultTransition: (channel: 'video' | 'audio') => void;
  readonly onApplyDefaultTransitionsToSelection: () => void;
  readonly onLiftRange: () => void;
  readonly onExtractRange: () => void;
  readonly onRippleTrimToPlayhead: (edge: 'start' | 'end') => void;
  readonly onMatchFrame: () => void;
  readonly onToggleSelectedClipEnabled: () => void;
  readonly onGroupSelectedClips: () => void;
  readonly onUngroupSelectedClips: () => void;
  readonly onRequestNestedSequence: (defaultName: string) => void;
  readonly onRefreshNestedSequence?: ((clipId: string) => void) | undefined;
  readonly onExtendSelectedEditToPlayhead: () => void;
  readonly onCopySelected: () => void;
  readonly onDuplicateSelected: () => void;
  readonly onCopySelectedTransition: () => void;
  readonly onCutSelected: () => void;
  readonly onPasteClipboard: (mode: 'overwrite' | 'insert') => void;
  readonly onPasteSelectedTransition: () => void;
  readonly onOpenPasteAttributes: () => void;
  readonly onDeleteSelected: () => void;
  readonly onCloseSelectedGap: () => void;
  readonly onCloseAllTargetGaps: () => void;
  readonly onUndo: () => void;
  readonly onRedo: () => void;
  readonly onRangeChange: (rangeInSeconds: number | null, rangeOutSeconds: number | null) => void;
  readonly onToggleLoopPlayback: () => void;
  readonly onSeek: (seconds: number) => void;
  readonly onAddMarker: () => void;
  readonly onNavigateMarker: (direction: -1 | 1) => void;
  readonly onEditSelectedMarker: () => void;
  readonly onDeleteSelectedMarker: () => void;
  readonly onClearMarkers: () => void;
  readonly onReplaceSettings: (settings: EditingDocument['settings']) => void;
  readonly onZoomToSelection: () => void;
  readonly onFitSequence: () => void;
  readonly onChangeThumbnailMode: (mode: TimelineDisplaySettings['thumbnailMode']) => void;
  readonly onToggleDisplaySetting: (key: keyof TimelineDisplaySettings) => void;
  readonly onToggleSmoothScroll: () => void;
  readonly onRenderPreview?: ((start: number, end: number) => void) | undefined;
  readonly onRequestPendingDestructive: (action: PendingDestructiveAction) => void;
}

export function TimelineAdvancedMenus({
  projectId,
  document,
  readOnly,
  playheadSeconds,
  editPlayheadSeconds,
  rangeInSeconds,
  rangeOutSeconds,
  loopPlaybackEnabled,
  linkedSelectionEnabled,
  sharedLinkGroupId,
  canChangeLinks,
  canAddEdit,
  canLiftRange,
  canExtractRange,
  canRippleTrimToPlayhead,
  matchFrameClip,
  selectedClips,
  selectedClipIds,
  canToggleClipEnabled,
  canGroup,
  canUngroup,
  canCreateNestedSequence,
  nestedSequencePending,
  selectedNestedClip,
  selectedNestedMedia,
  selectedEditPoint,
  canCopy,
  canDuplicate,
  canCopyTransition,
  canDelete,
  canPaste,
  canPasteTransition,
  canPasteAttributes,
  canCloseSelectedGap,
  canCloseAllGaps,
  canUndo,
  canRedo,
  selectedMarker,
  captions,
  nativeShellAvailable,
  displaySettings,
  smoothScrollEnabled,
  renderPreviewPending,
  renderPreviews,
  previewRangeStart,
  previewRangeEnd,
  hasDefaultVideoTransition,
  hasDefaultAudioTransition,
  onAddTrack,
  onOpenTextClipDraft,
  onNavigateCaption,
  onExportCaptions,
  onNavigateEditPoint,
  onToggleLinkedSelection,
  onToggleSelectedClipLinks,
  onAddEdit,
  onApplyDefaultTransition,
  onApplyDefaultTransitionsToSelection,
  onLiftRange,
  onExtractRange,
  onRippleTrimToPlayhead,
  onMatchFrame,
  onToggleSelectedClipEnabled,
  onGroupSelectedClips,
  onUngroupSelectedClips,
  onRequestNestedSequence,
  onRefreshNestedSequence,
  onExtendSelectedEditToPlayhead,
  onCopySelected,
  onDuplicateSelected,
  onCopySelectedTransition,
  onCutSelected,
  onPasteClipboard,
  onPasteSelectedTransition,
  onOpenPasteAttributes,
  onDeleteSelected,
  onCloseSelectedGap,
  onCloseAllTargetGaps,
  onUndo,
  onRedo,
  onRangeChange,
  onToggleLoopPlayback,
  onSeek,
  onAddMarker,
  onNavigateMarker,
  onEditSelectedMarker,
  onDeleteSelectedMarker,
  onClearMarkers,
  onReplaceSettings,
  onZoomToSelection,
  onFitSequence,
  onChangeThumbnailMode,
  onToggleDisplaySetting,
  onToggleSmoothScroll,
  onRenderPreview,
  onRequestPendingDestructive,
}: TimelineAdvancedMenusProps) {
  return (
    <div id={`timeline-advanced-${projectId}`} role="group" aria-label={t`高级时间轴操作`} className="flex items-center gap-1 border-l border-divider pl-2">
      <OverflowMenu
        label={t`添加到时间轴`}
        triggerLabel={<SquarePlus className="size-3.5" aria-hidden="true" />}
        align="start"
        triggerClassName="h-[var(--h-ctl-sm)] gap-1 rounded-sm border border-divider px-1.5 text-xs disabled:text-neutral-300"
        items={[
          { id: 'video', label: t`添加视频轨道`, disabled: readOnly, onSelect: () => onAddTrack('video') },
          { id: 'audio', label: t`添加音频轨道`, disabled: readOnly, onSelect: () => onAddTrack('audio') },
          { id: 'text', label: t`添加文字轨道`, disabled: readOnly, onSelect: () => onAddTrack('text') },
          { id: 'caption', label: t`添加字幕轨道`, disabled: readOnly, onSelect: () => onAddTrack('caption') },
          { id: 'text-clip', label: t`在播放头添加文字`, disabled: readOnly, onSelect: () => onOpenTextClipDraft('text') },
          { id: 'caption-clip', label: t`在播放头添加字幕`, disabled: readOnly, onSelect: () => onOpenTextClipDraft('caption') },
        ]}
      />
      {captions.length === 0 ? null : <span className="flex h-[var(--h-ctl-sm)] items-center overflow-hidden rounded-sm border border-divider">
        <Tooltip content={t`上一个字幕`} side="bottom" wrap wrapFocusable={adjacentCaptionClip(captions, playheadSeconds, -1) === null}>
          <Button
            variant="ghost"
            size="sm"
            icon
            className="rounded-none border-0 text-text disabled:pointer-events-none"
            aria-label={t`上一个字幕`}
            disabled={adjacentCaptionClip(captions, playheadSeconds, -1) === null}
            onClick={() => onNavigateCaption(-1)}
          ><ChevronLeft className="size-3.5" aria-hidden="true" /></Button>
        </Tooltip>
        <Tooltip content={t`下一个字幕`} side="bottom" wrap wrapFocusable={adjacentCaptionClip(captions, playheadSeconds, 1) === null}>
          <Button
            variant="ghost"
            size="sm"
            icon
            className="rounded-none border-0 border-l border-divider text-text disabled:pointer-events-none"
            aria-label={t`下一个字幕`}
            disabled={adjacentCaptionClip(captions, playheadSeconds, 1) === null}
            onClick={() => onNavigateCaption(1)}
          ><ChevronRight className="size-3.5" aria-hidden="true" /></Button>
        </Tooltip>
        <Tooltip content={nativeShellAvailable ? t`导出 SRT 字幕` : t`需要桌面应用才能导出 SRT`} side="bottom" wrap wrapFocusable={captions.length === 0 || !nativeShellAvailable}>
          <Button
            variant="ghost"
            size="sm"
            icon
            className="rounded-none border-0 border-l border-divider text-text disabled:pointer-events-none"
            aria-label={t`导出 SRT 字幕`}
            disabled={captions.length === 0 || !nativeShellAvailable}
            onClick={onExportCaptions}
          ><Download className="size-3.5" aria-hidden="true" /></Button>
        </Tooltip>
      </span>}
      <OverflowMenu
        label={t`剪辑操作`}
        triggerLabel={<><Scissors className="size-3.5" aria-hidden="true" /><Trans>剪辑</Trans></>}
        align="start"
        triggerClassName="h-[var(--h-ctl-sm)] rounded-sm border border-divider px-2 text-xs"
        items={[
          { id: 'previous-edit', label: t`上一个目标轨编辑点`, onSelect: () => onNavigateEditPoint(-1) },
          { id: 'next-edit', label: t`下一个目标轨编辑点`, onSelect: () => onNavigateEditPoint(1) },
          { id: 'linked-selection', label: t`切换链接选择`, current: linkedSelectionEnabled, onSelect: onToggleLinkedSelection },
          { id: 'link', label: sharedLinkGroupId === null ? t`链接所选片段` : t`取消链接所选片段`, disabled: !canChangeLinks, onSelect: onToggleSelectedClipLinks },
          { id: 'add-edit', label: t`在播放头添加剪辑点`, disabled: !canAddEdit, onSelect: onAddEdit },
          { id: 'video-transition', label: t`应用默认视频转场`, disabled: readOnly || !hasDefaultVideoTransition, onSelect: () => onApplyDefaultTransition('video') },
          { id: 'audio-transition', label: t`应用默认音频转场`, disabled: readOnly || !hasDefaultAudioTransition, onSelect: () => onApplyDefaultTransition('audio') },
          { id: 'selection-transitions', label: t`向所选切口应用默认转场`, disabled: readOnly || selectedClipIds.length < 2, onSelect: onApplyDefaultTransitionsToSelection },
          { id: 'lift', label: t`提升入出点范围`, disabled: !canLiftRange, onSelect: onLiftRange },
          { id: 'extract', label: t`提取入出点范围`, disabled: !canExtractRange, onSelect: onExtractRange },
          { id: 'ripple-start', label: t`波纹裁切片段起点到播放头`, disabled: !canRippleTrimToPlayhead, onSelect: () => onRippleTrimToPlayhead('start') },
          { id: 'ripple-end', label: t`波纹裁切播放头到片段终点`, disabled: !canRippleTrimToPlayhead, onSelect: () => onRippleTrimToPlayhead('end') },
          { id: 'match-frame', label: t`匹配播放头源帧`, disabled: matchFrameClip === null, onSelect: onMatchFrame },
          { id: 'toggle-enabled', label: selectedClips.some((clip) => !clip.placement.enabled) ? t`启用所选片段` : t`禁用所选片段`, disabled: !canToggleClipEnabled, onSelect: onToggleSelectedClipEnabled },
          { id: 'group', label: t`组合所选片段`, disabled: !canGroup, onSelect: onGroupSelectedClips },
          { id: 'ungroup', label: t`取消组合所选片段`, disabled: !canUngroup, onSelect: onUngroupSelectedClips },
          {
            id: 'create-nested-sequence',
            label: <span title={t`请选择连续、启用且未锁定的 Story 片段`}>{t`从所选片段创建嵌套序列…`}</span>,
            disabled: !canCreateNestedSequence,
            onSelect: () => globalThis.setTimeout(
              () => onRequestNestedSequence(t`嵌套序列 ${document.tracks.filter((track) => track.clips.some((clip) => clip.material.kind === 'sequence')).length + 1}`),
              0,
            ),
          },
          {
            id: 'refresh-nested-sequence',
            label: nestedSequencePending ? t`正在刷新嵌套序列…` : t`刷新所选嵌套序列`,
            disabled: readOnly || nestedSequencePending || selectedNestedClip === null || selectedNestedMedia?.status === 'rendering',
            onSelect: () => selectedNestedClip === null ? undefined : onRefreshNestedSequence?.(selectedNestedClip.id),
          },
          { id: 'extend-edit', label: t`延伸所选剪辑点到播放头`, disabled: readOnly || selectedEditPoint === null, onSelect: onExtendSelectedEditToPlayhead },
          { id: 'copy', label: t`复制所选片段`, disabled: !canCopy, onSelect: onCopySelected },
          { id: 'duplicate', label: t`在播放头复制所选片段`, disabled: !canDuplicate, onSelect: onDuplicateSelected },
          { id: 'copy-transition', label: t`复制所选转场`, disabled: !canCopyTransition, onSelect: onCopySelectedTransition },
          { id: 'cut', label: t`剪切所选片段`, disabled: !canCopy || !canDelete, onSelect: onCutSelected },
          { id: 'paste', label: t`在播放头粘贴覆盖`, disabled: !canPaste, onSelect: () => onPasteClipboard('overwrite') },
          { id: 'paste-insert', label: t`在播放头插入粘贴`, disabled: !canPaste, onSelect: () => onPasteClipboard('insert') },
          { id: 'paste-transition', label: t`粘贴转场到所选剪辑点`, disabled: !canPasteTransition, onSelect: onPasteSelectedTransition },
          { id: 'paste-attributes', label: t`选择性粘贴属性`, disabled: !canPasteAttributes, onSelect: onOpenPasteAttributes },
          { id: 'delete', label: t`删除所选片段并闭合间隙`, tone: 'destructive', separatorBefore: true, disabled: !canDelete, onSelect: onDeleteSelected },
          { id: 'close-gap', label: t`波纹删除所选间隙`, disabled: !canCloseSelectedGap, onSelect: onCloseSelectedGap },
          { id: 'close-all-gaps', label: t`关闭目标轨全部间隙`, disabled: !canCloseAllGaps, onSelect: onCloseAllTargetGaps },
          { id: 'undo', label: t`撤销上一次剪辑`, disabled: !canUndo || readOnly, onSelect: onUndo },
          { id: 'redo', label: t`重做上一次剪辑`, disabled: !canRedo || readOnly, onSelect: onRedo },
        ]}
      />
      <OverflowMenu
        label={t`标记操作`}
        triggerLabel={<><Bookmark className="size-3.5" aria-hidden="true" /><Trans>标记</Trans></>}
        align="start"
        triggerClassName="h-[var(--h-ctl-sm)] rounded-sm border border-divider px-2 text-xs"
        items={[
          { id: 'mark-in', label: t`在播放头标记入点`, onSelect: () => onRangeChange(editPlayheadSeconds, rangeOutSeconds) },
          { id: 'mark-out', label: t`在播放头标记出点`, onSelect: () => onRangeChange(rangeInSeconds, editPlayheadSeconds) },
          { id: 'loop', label: t`切换循环播放`, current: loopPlaybackEnabled, onSelect: onToggleLoopPlayback },
          { id: 'go-in', label: t`跳转到入点`, disabled: rangeInSeconds === null, onSelect: () => rangeInSeconds === null ? undefined : onSeek(rangeInSeconds) },
          { id: 'go-out', label: t`跳转到出点`, disabled: rangeOutSeconds === null, onSelect: () => rangeOutSeconds === null ? undefined : onSeek(rangeOutSeconds) },
          { id: 'clear-in', label: t`清除入点`, disabled: rangeInSeconds === null, onSelect: () => onRangeChange(null, rangeOutSeconds) },
          { id: 'clear-out', label: t`清除出点`, disabled: rangeOutSeconds === null, onSelect: () => onRangeChange(rangeInSeconds, null) },
          { id: 'clear-range', label: t`清除入出点`, disabled: rangeInSeconds === null && rangeOutSeconds === null, onSelect: () => onRangeChange(null, null) },
          { id: 'add', label: t`在播放头添加标记`, disabled: readOnly, onSelect: onAddMarker },
          { id: 'previous', label: t`上一个标记`, disabled: adjacentMarker(document.markers, playheadSeconds, -1, document.fps) === null, onSelect: () => onNavigateMarker(-1) },
          { id: 'next', label: t`下一个标记`, disabled: adjacentMarker(document.markers, playheadSeconds, 1, document.fps) === null, onSelect: () => onNavigateMarker(1) },
          { id: 'edit', label: t`编辑所选标记`, disabled: selectedMarker === null, onSelect: onEditSelectedMarker },
          { id: 'delete', label: t`删除所选标记`, tone: 'destructive', separatorBefore: true, disabled: readOnly || selectedMarker === null, onSelect: onDeleteSelectedMarker },
          { id: 'clear', label: t`清除全部标记`, tone: 'destructive', disabled: readOnly || document.markers.length === 0, onSelect: onClearMarkers },
          {
            id: 'ripple-sequence-markers',
            label: `${document.settings.ripple_sequence_markers ? '✓ ' : ''}${t`波纹移动序列标记`}`,
            disabled: readOnly,
            onSelect: () => onReplaceSettings({
              ...document.settings,
              ripple_sequence_markers: !document.settings.ripple_sequence_markers,
            }),
          },
        ]}
      />
      <OverflowMenu
        label={t`时间轴显示设置`}
        triggerLabel={<><Eye className="size-3.5" aria-hidden="true" /><Trans>显示</Trans></>}
        align="start"
        triggerClassName="h-[var(--h-ctl-sm)] rounded-sm border border-divider px-2 text-xs"
        items={[
          { id: 'zoom-selection', label: t`缩放至所选片段`, disabled: selectedClips.length === 0, onSelect: onZoomToSelection },
          { id: 'fit-sequence', label: t`适应整个序列`, onSelect: onFitSequence },
          ...([
            ['head', t`视频缩略图：仅片头`],
            ['head_tail', t`视频缩略图：片头和片尾`],
            ['frames', t`视频缩略图：连续帧`],
            ['none', t`视频缩略图：不显示`],
          ] as const).map(([mode, label]) => ({
            id: `thumbnail-${mode}`,
            label: `${displaySettings.thumbnailMode === mode ? '✓ ' : ''}${label}`,
            onSelect: () => onChangeThumbnailMode(mode),
          })),
          ...([
            ['names', t`片段名称`],
            ['waveforms', t`音频波形`],
            ['keyframes', t`关键帧`],
            ['repeatedFrames', t`重复帧标记`],
            ['throughEdits', t`Through Edit 标记`],
          ] as const).map(([key, label]) => ({
            id: key,
            label: `${displaySettings[key] ? '✓ ' : ''}${label}`,
            onSelect: () => onToggleDisplaySetting(key),
          })),
          {
            id: 'smooth-scroll',
            label: `${smoothScrollEnabled ? '✓ ' : ''}${t`播放头居中连续滚动`}`,
            onSelect: onToggleSmoothScroll,
          },
          {
            id: 'render-preview',
            label: renderPreviewPending ? t`正在渲染预览…` : t`渲染入点到出点`,
            disabled: readOnly
              || renderPreviewPending
              || previewRangeStart === null
              || previewRangeEnd === null
              || previewRangeEnd <= previewRangeStart,
            onSelect: () => previewRangeStart === null || previewRangeEnd === null
              ? undefined
              : onRenderPreview?.(previewRangeStart, previewRangeEnd),
          },
          {
            id: 'clear-render-previews',
            label: t`删除预览文件`,
            tone: 'destructive',
            separatorBefore: true,
            disabled: readOnly || renderPreviewPending || renderPreviews.length === 0,
            onSelect: () => onRequestPendingDestructive({ kind: 'clear_render_previews', count: renderPreviews.length }),
          },
        ]}
      />
    </div>
  );
}
