import type { EditingDocument, EditorMarker, TimelineClip, TimelineTrack } from '../../../shared/desktop/dto';
import {
  deleteRippleClips,
  extractTimelineRange,
  liftTimelineRange,
  timelineClipsInRange,
} from '../timelineEditing';
import {
  planTimelinePasteInsert,
  planTimelinePasteOverwrite,
  type TimelineClipboard,
} from '../timelinePaste';
import {
  pasteTimelineClipAttributes,
  type TimelinePasteAttributeSelection,
} from '../timelinePasteAttributes';
import {
  clearTimelineClipSyncReference,
  restoreTimelineClipSync,
  unlinkTimelineClipWithSyncReference,
} from '../timelineSyncStatus';

export interface TimelineClipboardCommandsArgs {
  readonly document: EditingDocument;
  readonly editPlayheadSeconds: number;
  readonly selectedClipIdSet: ReadonlySet<string>;
  readonly selectedClips: readonly TimelineClip[];
  readonly editableSelectedTrackGroups: readonly { readonly track: TimelineTrack; readonly clips: readonly TimelineClip[] }[];
  readonly allTimelineClips: readonly TimelineClip[];
  readonly sharedLinkGroupId: string | null;
  readonly canChangeLinks: boolean;
  readonly canGroup: boolean;
  readonly canUngroup: boolean;
  readonly targetTrackIdSet: ReadonlySet<string>;
  readonly editableTargetedTracks: readonly TimelineTrack[];
  readonly canDelete: boolean;
  readonly canCopy: boolean;
  readonly selectedClipboard: TimelineClipboard | null;
  readonly canToggleClipEnabled: boolean;
  readonly canPaste: boolean;
  readonly canDuplicate: boolean;
  readonly pasteAttributeSource: TimelineClip | null;
  readonly canPasteAttributes: boolean;
  readonly canEditRange: boolean;
  readonly rangeStart: number | null;
  readonly rangeEnd: number | null;
  readonly clipboard: TimelineClipboard | null;
  readonly setClipboard: (clipboard: TimelineClipboard | null) => void;
  readonly pasteAttributeSelection: TimelinePasteAttributeSelection;
  readonly setPasteAttributesOpen: (open: boolean) => void;
  readonly onSelectClip: (clipId: string, additive?: boolean, range?: boolean) => void;
  readonly onSelectClips: (clipIds: readonly string[]) => void;
  readonly onRangeChange: (rangeInSeconds: number | null, rangeOutSeconds: number | null) => void;
  readonly onReplaceClip: (clip: TimelineClip) => void;
  readonly onReplaceTrackClipGroups: (
    groups: readonly { readonly trackId: string; readonly clips: readonly TimelineClip[] }[],
    markers?: readonly EditorMarker[],
  ) => void;
  readonly onReplaceClips: (clips: readonly TimelineClip[], intent: 'link' | 'group') => void;
}

export function createTimelineClipboardCommands({
  document,
  editPlayheadSeconds,
  selectedClipIdSet,
  selectedClips,
  editableSelectedTrackGroups,
  allTimelineClips,
  sharedLinkGroupId,
  canChangeLinks,
  canGroup,
  canUngroup,
  targetTrackIdSet,
  editableTargetedTracks,
  canDelete,
  canCopy,
  selectedClipboard,
  canToggleClipEnabled,
  canPaste,
  canDuplicate,
  pasteAttributeSource,
  canPasteAttributes,
  canEditRange,
  rangeStart,
  rangeEnd,
  clipboard,
  setClipboard,
  pasteAttributeSelection,
  setPasteAttributesOpen,
  onSelectClip,
  onSelectClips,
  onRangeChange,
  onReplaceClip,
  onReplaceTrackClipGroups,
  onReplaceClips,
}: TimelineClipboardCommandsArgs) {
  const deleteSelected = () => {
    if (!canDelete) return;
    const updates = editableSelectedTrackGroups.map(({ track, clips: selected }) => {
      const ids = new Set(selected.map((clip) => clip.id));
      return {
        trackId: track.id,
        clips: track.id === document.story_track_id
          ? deleteRippleClips(track.clips, ids)
          : track.clips.filter((clip) => !ids.has(clip.id)),
      };
    });
    const remaining = document.tracks.flatMap((track) => track.clips.filter((clip) => !selectedClipIdSet.has(clip.id)));
    const nextSelection = remaining[0] ?? null;
    onReplaceTrackClipGroups(updates);
    if (nextSelection !== null) onSelectClip(nextSelection.id, false);
  };

  const copySelected = () => {
    if (selectedClipboard !== null) setClipboard(selectedClipboard);
  };

  const cutSelected = () => {
    if (!canCopy || !canDelete) return;
    copySelected();
    deleteSelected();
  };

  const toggleSelectedClipEnabled = () => {
    if (!canToggleClipEnabled) return;
    const enable = editableSelectedTrackGroups.some((group) => group.clips.some((clip) => !clip.placement.enabled));
    onReplaceTrackClipGroups(editableSelectedTrackGroups.map((group) => {
      const ids = new Set(group.clips.map((clip) => clip.id));
      return {
        trackId: group.track.id,
        clips: group.track.clips.map((clip) => ids.has(clip.id)
          ? { ...clip, placement: { ...clip.placement, enabled: enable } }
          : clip),
      };
    }));
  };

  const toggleSelectedClipLinks = () => {
    if (!canChangeLinks) return;
    if (sharedLinkGroupId !== null) {
      onReplaceClips(selectedClips.map(unlinkTimelineClipWithSyncReference), 'link');
      return;
    }
    const linkGroupId = globalThis.crypto.randomUUID();
    onReplaceClips(selectedClips.map((clip) => ({
      ...clearTimelineClipSyncReference(clip),
      link_group_id: linkGroupId,
    })), 'link');
  };

  const restoreClipSync = (clipId: string) => {
    const track = document.tracks.find((candidate) => candidate.clips.some((clip) => clip.id === clipId));
    const clip = track?.clips.find((candidate) => candidate.id === clipId);
    if (track === undefined || track.locked || track.id === document.story_track_id || clip === undefined) return;
    const replacement = restoreTimelineClipSync(clip, allTimelineClips, document.fps);
    if (replacement === clip) return;
    onReplaceClip(replacement);
  };

  const groupSelectedClips = () => {
    if (!canGroup) return;
    const groupId = globalThis.crypto.randomUUID();
    onReplaceClips(selectedClips.map((clip) => ({ ...clip, group_id: groupId })), 'group');
  };

  const ungroupSelectedClips = () => {
    if (!canUngroup) return;
    onReplaceClips(selectedClips.map((clip) => ({ ...clip, group_id: null })), 'group');
  };

  const pasteClipboard = (mode: 'overwrite' | 'insert') => {
    if (!canPaste || clipboard === null) return;
    const input = {
      tracks: document.tracks,
      targetTrackIds: targetTrackIdSet,
      clipboard,
      timelineTime: editPlayheadSeconds,
      createId: () => globalThis.crypto.randomUUID(),
    };
    const plan = mode === 'insert'
      ? planTimelinePasteInsert({ ...input, fps: document.fps })
      : planTimelinePasteOverwrite(input);
    if (plan === null) return;
    onReplaceTrackClipGroups(plan.updates);
    onSelectClips(plan.pastedClipIds);
  };

  const duplicateSelected = () => {
    if (!canDuplicate || selectedClipboard === null) return;
    const plan = planTimelinePasteOverwrite({
      tracks: document.tracks,
      targetTrackIds: targetTrackIdSet,
      clipboard: selectedClipboard,
      timelineTime: editPlayheadSeconds,
      createId: () => globalThis.crypto.randomUUID(),
    });
    if (plan === null) return;
    onReplaceTrackClipGroups(plan.updates);
    onSelectClips(plan.pastedClipIds);
  };

  const applyPasteAttributes = () => {
    if (!canPasteAttributes || pasteAttributeSource === null) return;
    onReplaceTrackClipGroups(editableSelectedTrackGroups.map((group) => {
      const ids = new Set(group.clips.map((clip) => clip.id));
      return {
        trackId: group.track.id,
        clips: group.track.clips.map((clip) => ids.has(clip.id)
          ? pasteTimelineClipAttributes(
              pasteAttributeSource,
              clip,
              pasteAttributeSelection,
              document.fps,
              () => globalThis.crypto.randomUUID(),
            )
          : clip),
      };
    }));
    setPasteAttributesOpen(false);
  };

  const editTargetedRange = (mode: 'lift' | 'extract') => {
    if (!canEditRange || rangeStart === null || rangeEnd === null) return;
    const copiedGroups = editableTargetedTracks.flatMap((track) => {
      const copied = timelineClipsInRange(track.clips, rangeStart, rangeEnd);
      return copied.length === 0 ? [] : [{ trackId: track.id, trackKind: track.kind, clips: copied }];
    });
    setClipboard(copiedGroups.length === 0 ? null : {
      originTime: rangeStart,
      duration: rangeEnd - rangeStart,
      groups: copiedGroups,
    });
    onReplaceTrackClipGroups(editableTargetedTracks.map((track) => ({
      trackId: track.id,
      clips: mode === 'lift'
        ? liftTimelineRange(track.clips, rangeStart, rangeEnd, globalThis.crypto.randomUUID())
        : extractTimelineRange(track.clips, rangeStart, rangeEnd, globalThis.crypto.randomUUID()),
    })), mode === 'extract'
      ? document.markers.filter((marker) => marker.time < rangeStart || marker.time >= rangeEnd)
      : undefined);
    onRangeChange(null, null);
  };

  return {
    deleteSelected,
    copySelected,
    cutSelected,
    toggleSelectedClipEnabled,
    toggleSelectedClipLinks,
    restoreClipSync,
    groupSelectedClips,
    ungroupSelectedClips,
    pasteClipboard,
    duplicateSelected,
    applyPasteAttributes,
    liftRange: () => editTargetedRange('lift'),
    extractRange: () => editTargetedRange('extract'),
  };
}
