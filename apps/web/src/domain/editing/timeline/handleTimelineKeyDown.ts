import { t } from '@lingui/core/macro';
import type { KeyboardEvent as ReactKeyboardEvent } from 'react';

import { toast } from '../../../design/feedback';
import type { EditingDocument, TimelineTrack } from '../../../shared/desktop/dto';
import type { TimelineEditTool } from '../TimelineToolStrip';
import type { SelectedTimelineGap, TrimModeEdit } from './types';

export interface TimelineKeyDownContext {
  readonly document: EditingDocument;
  readonly readOnly: boolean;
  readonly playheadSeconds: number;
  readonly editPlayheadSeconds: number;
  readonly rangeInSeconds: number | null;
  readonly rangeOutSeconds: number | null;
  readonly transportPlaying: boolean;
  readonly effectiveZoomMultiplier: number;
  readonly trimModeEdit: TrimModeEdit | null;
  readonly targetedTracks: readonly TimelineTrack[];
  readonly selectedClipIds: readonly string[];
  readonly selectedGap: SelectedTimelineGap | null;
  readonly canRazorTool: boolean;
  readonly canRippleTool: boolean;
  readonly canSlipTool: boolean;
  readonly canRollTool: boolean;
  readonly canRateTool: boolean;
  readonly canSlideTool: boolean;
  readonly canAddEdit: boolean;
  readonly canAddEditAll: boolean;
  readonly addEditUnavailableReason: string;
  readonly addEditAllUnavailableReason: string;
  readonly canPasteAttributes: boolean;
  readonly canCopyTransition: boolean;
  readonly canPasteTransition: boolean;
  readonly canPaste: boolean;
  readonly canLiftRange: boolean;
  readonly canExtractRange: boolean;
  readonly canCloseSelectedGap: boolean;
  readonly canDelete: boolean;
  readonly canUndo: boolean;
  readonly canRedo: boolean;
  readonly toggleTrimMode: () => void;
  readonly exitTrimMode: () => void;
  readonly adjustTrimMode: (frames: number) => void;
  readonly scrollTimelinePage: (direction: -1 | 1) => void;
  readonly changeZoomMultiplier: (multiplier: number) => void;
  readonly onSeek: (seconds: number) => void;
  readonly onTogglePlayback: () => void;
  readonly onShuttle: (direction: -1 | 0 | 1) => void;
  readonly setEditTool: (tool: TimelineEditTool) => void;
  readonly clearAllToolPreviews: () => void;
  readonly addEdit: () => void;
  readonly addEditAll: () => void;
  readonly applyDefaultTransition: (channel: 'video' | 'audio') => void;
  readonly applyDefaultTransitionsToSelection: () => void;
  readonly duplicateSelected: () => void;
  readonly openPasteAttributes: () => void;
  readonly onRangeChange: (rangeInSeconds: number | null, rangeOutSeconds: number | null) => void;
  readonly copySelectedTransition: () => void;
  readonly copySelected: () => void;
  readonly cutSelected: () => void;
  readonly onSelectClips: (clipIds: readonly string[]) => void;
  readonly toggleSelectedClipEnabled: () => void;
  readonly extendSelectedEditToPlayhead: () => void;
  readonly matchFrame: () => void;
  readonly toggleSelectedClipLinks: () => void;
  readonly groupSelectedClips: () => void;
  readonly ungroupSelectedClips: () => void;
  readonly pasteSelectedTransition: () => void;
  readonly pasteClipboard: (mode: 'overwrite' | 'insert') => void;
  readonly toggleSnapEnabled: () => void;
  readonly clearMarkers: () => void;
  readonly deleteSelectedMarker: () => void;
  readonly navigateMarker: (direction: -1 | 1) => void;
  readonly addMarker: () => void;
  readonly rippleTrimToPlayhead: (edge: 'start' | 'end') => void;
  readonly navigateEditPoint: (direction: -1 | 1) => void;
  readonly liftRange: () => void;
  readonly extractRange: () => void;
  readonly closeSelectedGap: () => void;
  readonly deleteSelected: () => void;
  readonly onRedo: () => void;
  readonly onUndo: () => void;
}

export function handleTimelineKeyDown(
  event: ReactKeyboardEvent<HTMLElement>,
  ctx: TimelineKeyDownContext,
): void {
  if (event.target instanceof HTMLTextAreaElement) return;
  if (event.target instanceof HTMLInputElement) {
    if (event.target.type !== 'range') return;
    if (
      event.key === 'ArrowLeft' ||
      event.key === 'ArrowRight' ||
      event.key === 'ArrowUp' ||
      event.key === 'ArrowDown' ||
      event.key === 'Home' ||
      event.key === 'End'
    ) {
      return;
    }
  }
  if (event.key === ' ' && event.target instanceof HTMLButtonElement) return;
  const key = event.key.toLowerCase();
  const hasMod = event.ctrlKey || event.metaKey;
  const noMods = !hasMod && !event.altKey;

  if (key === 't' && event.shiftKey && noMods) {
    event.preventDefault();
    ctx.toggleTrimMode();
    return;
  }
  if (event.key === 'Escape' && ctx.trimModeEdit !== null) {
    event.preventDefault();
    ctx.exitTrimMode();
    return;
  }
  if (event.key === 'PageUp' && noMods) {
    event.preventDefault();
    ctx.scrollTimelinePage(-1);
    return;
  }
  if (event.key === 'PageDown' && noMods) {
    event.preventDefault();
    ctx.scrollTimelinePage(1);
    return;
  }
  if (event.key === '\\' && noMods) {
    event.preventDefault();
    ctx.changeZoomMultiplier(1);
    return;
  }
  if ((event.key === '=' || event.key === '+') && noMods) {
    event.preventDefault();
    ctx.changeZoomMultiplier(ctx.effectiveZoomMultiplier * 1.25);
    return;
  }
  if (event.key === '-' && noMods) {
    event.preventDefault();
    ctx.changeZoomMultiplier(ctx.effectiveZoomMultiplier / 1.25);
    return;
  }
  if ((event.key === 'ArrowLeft' || event.key === 'ArrowRight') && noMods) {
    event.preventDefault();
    const direction = event.key === 'ArrowRight' ? 1 : -1;
    const frames = event.shiftKey ? 5 : 1;
    if (ctx.trimModeEdit !== null) {
      ctx.adjustTrimMode(direction * frames);
      return;
    }
    ctx.onSeek(Math.min(
      ctx.document.duration_seconds,
      Math.max(0, ctx.playheadSeconds + direction * frames / ctx.document.fps),
    ));
    return;
  }
  if (event.key === ' ' && noMods) {
    event.preventDefault();
    ctx.onTogglePlayback();
    return;
  }
  if (key === 'j' && noMods) {
    event.preventDefault();
    ctx.onShuttle(-1);
    return;
  }
  if (key === 'k' && noMods) {
    event.preventDefault();
    if (ctx.trimModeEdit !== null && ctx.transportPlaying) {
      const frames = Math.round((ctx.playheadSeconds - ctx.trimModeEdit.editTime) * ctx.document.fps);
      ctx.onShuttle(0);
      ctx.adjustTrimMode(frames);
      return;
    }
    ctx.onShuttle(0);
    return;
  }
  if (key === 'l' && noMods) {
    event.preventDefault();
    ctx.onShuttle(1);
    return;
  }
  if (key === 'h' && noMods) {
    event.preventDefault();
    ctx.setEditTool('hand');
    return;
  }
  if (key === 'z' && noMods) {
    event.preventDefault();
    ctx.setEditTool('zoom');
    return;
  }
  if (key === 'v' && noMods) {
    event.preventDefault();
    ctx.exitTrimMode();
    ctx.setEditTool('selection');
    ctx.clearAllToolPreviews();
    return;
  }
  if (key === 'a' && noMods) {
    event.preventDefault();
    ctx.setEditTool(event.shiftKey ? 'track_backward' : 'track_forward');
    ctx.clearAllToolPreviews();
    return;
  }
  const selectEditTool = (tool: TimelineEditTool, enabled: boolean, emptyToast: string) => {
    event.preventDefault();
    if (!enabled) {
      toast.info(emptyToast);
      return;
    }
    ctx.onShuttle(0);
    ctx.setEditTool(tool);
    ctx.clearAllToolPreviews();
  };
  if (key === 'y' && noMods && !ctx.readOnly) {
    selectEditTool('slip', ctx.canSlipTool, t`没有可滑移的未锁定媒体片段`);
    return;
  }
  if (key === 'b' && noMods && !ctx.readOnly) {
    selectEditTool('ripple', ctx.canRippleTool, t`没有可波纹裁切的未锁定片段`);
    return;
  }
  if (key === 'n' && noMods && !ctx.readOnly) {
    selectEditTool('rolling', ctx.canRollTool, t`没有可滚动编辑的未锁定相邻片段`);
    return;
  }
  if (key === 'r' && noMods && !ctx.readOnly) {
    selectEditTool('rate', ctx.canRateTool, t`没有可比率伸缩的未锁定媒体片段`);
    return;
  }
  if (key === 'u' && noMods && !ctx.readOnly) {
    selectEditTool('slide', ctx.canSlideTool, t`没有具备可编辑相邻片段的未锁定 Story 片段`);
    return;
  }
  if (key === 'c' && noMods && !ctx.readOnly) {
    selectEditTool('razor', ctx.canRazorTool, t`没有可分割的未锁定片段`);
    return;
  }
  if (key === 'k' && hasMod && !event.altKey) {
    event.preventDefault();
    if (event.shiftKey) {
      if (ctx.canAddEditAll) ctx.addEditAll();
      else toast.info(ctx.addEditAllUnavailableReason);
    } else if (ctx.canAddEdit) ctx.addEdit();
    else toast.info(ctx.addEditUnavailableReason);
    return;
  }
  if (key === 'd' && hasMod && !event.altKey) {
    event.preventDefault();
    ctx.applyDefaultTransition(event.shiftKey ? 'audio' : 'video');
    return;
  }
  if (key === 'd' && event.shiftKey && noMods) {
    event.preventDefault();
    ctx.applyDefaultTransitionsToSelection();
    return;
  }
  if (event.key === '/' && event.shiftKey && hasMod && !event.altKey) {
    event.preventDefault();
    ctx.duplicateSelected();
    return;
  }
  if (key === 'v' && event.altKey && hasMod) {
    event.preventDefault();
    if (ctx.canPasteAttributes) ctx.openPasteAttributes();
    return;
  }
  const clearRangeShortcut = event.altKey || (event.shiftKey && hasMod);
  if (clearRangeShortcut && key === 'i') {
    event.preventDefault();
    ctx.onRangeChange(null, ctx.rangeOutSeconds);
    return;
  }
  if (clearRangeShortcut && key === 'o') {
    event.preventDefault();
    ctx.onRangeChange(ctx.rangeInSeconds, null);
    return;
  }
  if (clearRangeShortcut && key === 'x') {
    event.preventDefault();
    ctx.onRangeChange(null, null);
    return;
  }
  if (key === 'c' && hasMod && !event.altKey) {
    event.preventDefault();
    if (ctx.canCopyTransition) ctx.copySelectedTransition();
    else ctx.copySelected();
    return;
  }
  if (key === 'x' && hasMod && !event.altKey) {
    event.preventDefault();
    ctx.cutSelected();
    return;
  }
  if (key === 'a' && hasMod && !event.altKey) {
    event.preventDefault();
    ctx.onSelectClips(event.shiftKey
      ? []
      : ctx.targetedTracks.flatMap((track) => track.clips.map((clip) => clip.id)));
    return;
  }
  if (key === 'e' && event.shiftKey && noMods) {
    event.preventDefault();
    ctx.toggleSelectedClipEnabled();
    return;
  }
  if (key === 'e' && !event.shiftKey && noMods) {
    event.preventDefault();
    ctx.extendSelectedEditToPlayhead();
    return;
  }
  if (key === 'f' && !event.shiftKey && noMods) {
    event.preventDefault();
    ctx.matchFrame();
    return;
  }
  if (key === 'l' && hasMod && !event.altKey) {
    event.preventDefault();
    ctx.toggleSelectedClipLinks();
    return;
  }
  if (key === 'g' && hasMod && !event.altKey) {
    event.preventDefault();
    if (event.shiftKey) ctx.ungroupSelectedClips();
    else ctx.groupSelectedClips();
    return;
  }
  if (key === 'v' && hasMod && !event.altKey && (ctx.canPasteTransition || ctx.canPaste)) {
    event.preventDefault();
    if (ctx.canPasteTransition) ctx.pasteSelectedTransition();
    else ctx.pasteClipboard(event.shiftKey ? 'insert' : 'overwrite');
    return;
  }
  if (key === 's' && noMods) {
    event.preventDefault();
    ctx.toggleSnapEnabled();
    return;
  }
  if (key === 'm' && event.altKey && event.shiftKey && hasMod) {
    event.preventDefault();
    ctx.clearMarkers();
    return;
  }
  if (key === 'm' && event.altKey && hasMod && !event.shiftKey) {
    event.preventDefault();
    ctx.deleteSelectedMarker();
    return;
  }
  if (key === 'm' && event.shiftKey && hasMod && !event.altKey) {
    event.preventDefault();
    ctx.navigateMarker(-1);
    return;
  }
  if (key === 'm' && event.shiftKey && noMods) {
    event.preventDefault();
    ctx.navigateMarker(1);
    return;
  }
  if (key === 'm' && !event.shiftKey && noMods) {
    event.preventDefault();
    ctx.addMarker();
    return;
  }
  if (key === 'i' && event.shiftKey && noMods) {
    event.preventDefault();
    if (ctx.rangeInSeconds !== null) ctx.onSeek(ctx.rangeInSeconds);
    return;
  }
  if (key === 'o' && event.shiftKey && noMods) {
    event.preventDefault();
    if (ctx.rangeOutSeconds !== null) ctx.onSeek(ctx.rangeOutSeconds);
    return;
  }
  if (key === 'i' && !event.shiftKey && noMods) {
    event.preventDefault();
    ctx.onRangeChange(ctx.editPlayheadSeconds, ctx.rangeOutSeconds);
    return;
  }
  if (key === 'o' && !event.shiftKey && noMods) {
    event.preventDefault();
    ctx.onRangeChange(ctx.rangeInSeconds, ctx.editPlayheadSeconds);
    return;
  }
  if (key === 'q' && noMods) {
    event.preventDefault();
    ctx.rippleTrimToPlayhead('start');
    return;
  }
  if (key === 'w' && noMods) {
    event.preventDefault();
    ctx.rippleTrimToPlayhead('end');
    return;
  }
  if ((event.key === ';' || event.key === ':') && event.shiftKey && !event.altKey) {
    event.preventDefault();
    ctx.navigateEditPoint(hasMod ? -1 : 1);
    return;
  }
  if (event.key === ';' && !event.shiftKey && noMods && ctx.canLiftRange) {
    event.preventDefault();
    ctx.liftRange();
    return;
  }
  if (event.key === "'" && noMods && ctx.canExtractRange) {
    event.preventDefault();
    ctx.extractRange();
    return;
  }
  if ((event.key === 'Delete' || event.key === 'Backspace') && ctx.canCloseSelectedGap) {
    event.preventDefault();
    ctx.closeSelectedGap();
    return;
  }
  if ((event.key === 'Delete' || event.key === 'Backspace') && ctx.canDelete) {
    event.preventDefault();
    ctx.deleteSelected();
    return;
  }
  if ((event.key === 'Delete' || event.key === 'Backspace')
    && !event.defaultPrevented
    && !ctx.readOnly
    && ctx.selectedClipIds.length === 0
    && ctx.selectedGap === null) {
    event.preventDefault();
    toast.info(t`先选中要删除的片段`);
    return;
  }
  if (key === 'z' && hasMod && event.shiftKey && ctx.canRedo && !ctx.readOnly) {
    event.preventDefault();
    ctx.onRedo();
    return;
  }
  if (key === 'z' && hasMod && !event.shiftKey && ctx.canUndo && !ctx.readOnly) {
    event.preventDefault();
    ctx.onUndo();
  }
}
