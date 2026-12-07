import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';

import { useNativeShell } from '../../../data/nativeShell';
import { toast } from '../../../design/feedback';
import {
  DEFAULT_EDITOR_TEXT_BACKGROUND,
  DEFAULT_EDITOR_TEXT_COLOR,
  DEFAULT_TIMELINE_MARKER_COLOR,
} from '../../../design/timeline';
import type { EditingDocument, EditorMarker, TimelineClip, TimelineTrack } from '../../../shared/desktop/dto';
import { adjacentCaptionClip, serializeCaptionSrt, timelineCaptionClips } from '../captionEditing';
import {
  moveFreeClipGroup,
  moveRippleClipGroup,
  planCrossTrackMove,
  type TimelineCrossTrackMovePlan,
} from '../timelineEditing';
import { snapTimeToFrame, type TimelineRollingPreview } from '../timelineInteraction';
import { adjacentMarker, adjacentTimelineTime, timelineEditPoints } from '../timelineNavigation';
import type { TimelineEditTool } from '../TimelineToolStrip';
import type {
  PendingDestructiveAction,
  TimelineTextDraft,
  TrimModeEdit,
} from './types';
import { useTimelineTrimMode } from './useTimelineTrimMode';

export interface UseTimelineTrackAndMarkerCommandsArgs {
  readonly document: EditingDocument;
  readonly readOnly: boolean;
  readonly playheadSeconds: number;
  readonly editPlayheadSeconds: number;
  readonly targetTrackId: string | null;
  readonly targetTrackIdSet: ReadonlySet<string>;
  readonly linkedSelectionEnabled: boolean;
  readonly nonStoryTrackIds: readonly string[];
  readonly editableSelectedTrackGroups: readonly { readonly track: TimelineTrack; readonly clips: readonly TimelineClip[] }[];
  readonly selectedEditPoint: { readonly clipId: string; readonly edge: 'start' | 'end' } | null;
  readonly trimModeEdit: TrimModeEdit | null;
  readonly activeTrimModeEdits: readonly TrimModeEdit[];
  readonly setTrimModeEdit: (edit: TrimModeEdit | null) => void;
  readonly setAdditionalTrimModeEdits: (edits: readonly TrimModeEdit[]) => void;
  readonly setRollingPreviewTime: (time: number | null) => void;
  readonly setEditTool: (tool: TimelineEditTool) => void;
  readonly setCrossTrackTargetId: (trackId: string | null) => void;
  readonly textDraft: TimelineTextDraft | null;
  readonly setTextDraft: (draft: TimelineTextDraft | null) => void;
  readonly selectedMarkerId: string | null;
  readonly setSelectedMarkerId: (markerId: string | null) => void;
  readonly setMarkerDraft: (marker: EditorMarker | null) => void;
  readonly setPendingDestructive: (action: PendingDestructiveAction | null) => void;
  readonly onSelectClip: (clipId: string, additive?: boolean, range?: boolean) => void;
  readonly onSelectClips: (clipIds: readonly string[]) => void;
  readonly onTargetTrack: (trackId: string, kind: TimelineTrack['kind']) => void;
  readonly onSeek: (seconds: number) => void;
  readonly onShuttle: (direction: -1 | 0 | 1) => void;
  readonly onReplaceTrackClips: (trackId: string, clips: readonly TimelineClip[]) => void;
  readonly onReplaceTrackClipGroups: (
    groups: readonly { readonly trackId: string; readonly clips: readonly TimelineClip[] }[],
    markers?: readonly EditorMarker[],
  ) => void;
  readonly onApplyCrossTrackMove: (plan: TimelineCrossTrackMovePlan) => void;
  readonly onPreviewRollingEdit: (preview: TimelineRollingPreview | null) => void;
  readonly onTrimPlaybackRangeChange: (range: { readonly start: number; readonly end: number } | null) => void;
  readonly onInsertTrack: (track: TimelineTrack, index: number) => void;
  readonly onRemoveTrack: (trackId: string) => void;
  readonly onReorderTracks: (trackIds: readonly string[]) => void;
  readonly onReplaceMarkers: (markers: readonly EditorMarker[]) => void;
  readonly onUndo: () => void;
}

export function useTimelineTrackAndMarkerCommands({
  document,
  readOnly,
  playheadSeconds,
  editPlayheadSeconds,
  targetTrackId,
  targetTrackIdSet,
  linkedSelectionEnabled,
  nonStoryTrackIds,
  editableSelectedTrackGroups,
  selectedEditPoint,
  trimModeEdit,
  activeTrimModeEdits,
  setTrimModeEdit,
  setAdditionalTrimModeEdits,
  setRollingPreviewTime,
  setEditTool,
  setCrossTrackTargetId,
  textDraft,
  setTextDraft,
  selectedMarkerId,
  setSelectedMarkerId,
  setMarkerDraft,
  setPendingDestructive,
  onSelectClip,
  onSelectClips,
  onTargetTrack,
  onSeek,
  onShuttle,
  onReplaceTrackClips,
  onReplaceTrackClipGroups,
  onApplyCrossTrackMove,
  onPreviewRollingEdit,
  onTrimPlaybackRangeChange,
  onInsertTrack,
  onRemoveTrack,
  onReorderTracks,
  onReplaceMarkers,
  onUndo,
}: UseTimelineTrackAndMarkerCommandsArgs) {
  const nativeShell = useNativeShell();

  const previewCrossTrackTarget = (sourceTrackId: string, candidateTrackId: string | null): string | null => {
    const source = document.tracks.find((track) => track.id === sourceTrackId);
    const target = document.tracks.find((track) => track.id === candidateTrackId);
    const storyBoundary = source?.id === document.story_track_id || target?.id === document.story_track_id;
    const storySupported = !storyBoundary
      || (source?.kind === 'video'
        && target?.kind === 'video');
    const accepted = source !== undefined
      && target !== undefined
      && source.id !== target.id
      && !source.locked
      && !target.locked
      && source.kind === target.kind
      && storySupported
      ? target.id
      : null;
    setCrossTrackTargetId(accepted);
    return accepted;
  };

  const moveSelectionAcrossTrack = (
    sourceTrackId: string,
    targetTrackId: string,
    anchorClipId: string,
    proposedAnchorStart: number,
  ): boolean => {
    const source = document.tracks.find((track) => track.id === sourceTrackId);
    const anchor = source?.clips.find((clip) => clip.id === anchorClipId);
    if (source === undefined || anchor === undefined) return false;
    const selectedSource = editableSelectedTrackGroups.find((group) => group.track.id === sourceTrackId)?.clips ?? [anchor];
    const plan = planCrossTrackMove({
      tracks: document.tracks,
      storyTrackId: document.story_track_id,
      sourceTrackId,
      targetTrackId,
      clipIds: new Set(selectedSource.map((clip) => clip.id)),
      anchorClipId,
      proposedAnchorStart,
      fps: document.fps,
      audioTrackId: document.tracks.find((track) => track.kind === 'audio' && !track.locked)?.id ?? null,
      newAudioTrackName: t`音频 ${document.tracks.filter((track) => track.kind === 'audio').length + 1}`,
      followLinkedClips: linkedSelectionEnabled,
      createId: () => globalThis.crypto.randomUUID(),
    });
    if (plan === null) return false;
    const delta = proposedAnchorStart - anchor.placement.start;
    const updates = [...plan.updates];
    const plannedTrackIds = new Set(plan.updates.map((update) => update.trackId));
    for (const group of editableSelectedTrackGroups) {
      if (plannedTrackIds.has(group.track.id)) continue;
      const ids = new Set(group.clips.map((clip) => clip.id));
      const groupAnchor = group.clips[0];
      if (groupAnchor === undefined) continue;
      updates.push({
        trackId: group.track.id,
        clips: group.track.id === document.story_track_id
          ? moveRippleClipGroup(group.track.clips, ids, groupAnchor.id, groupAnchor.placement.start + delta)
          : moveFreeClipGroup(group.track.clips, ids, groupAnchor.id, groupAnchor.placement.start + delta, document.fps),
      });
    }
    onApplyCrossTrackMove({ ...plan, updates });
    onSelectClips([
      ...plan.movedClipIds,
      ...editableSelectedTrackGroups
        .filter((group) => group.track.id !== sourceTrackId)
        .flatMap((group) => group.clips.map((clip) => clip.id)),
    ]);
    return true;
  };

  const { exitTrimMode, toggleTrimMode, toggleTrimModeEdit, adjustTrimMode } = useTimelineTrimMode({
    document,
    readOnly,
    editPlayheadSeconds,
    selectedEditPoint,
    trimModeEdit,
    activeTrimModeEdits,
    setTrimModeEdit,
    setAdditionalTrimModeEdits,
    setRollingPreviewTime,
    setEditTool,
    onSeek,
    onShuttle,
    onReplaceTrackClipGroups,
    onPreviewRollingEdit,
    onTrimPlaybackRangeChange,
  });

  const addTrack = (kind: TimelineTrack['kind']) => {
    if (readOnly) return;
    const number = document.tracks.filter((track) => track.kind === kind).length + 1;
    const kindLabel = kind === 'video'
      ? t`视频`
      : kind === 'audio'
        ? t`音频`
        : kind === 'caption'
          ? t`字幕`
          : t`文字`;
    onInsertTrack({
      id: globalThis.crypto.randomUUID(),
      name: `${kindLabel} ${number}`,
      kind,
      order: document.tracks.length,
      muted: false,
      solo: false,
      volume: 1,
      pan: 0,
      keyframes: [],
      locked: false,
      hidden: false,
      clips: [],
    }, document.tracks.length);
  };

  const openTextClipDraft = (kind: 'text' | 'caption') => {
    if (readOnly) return;
    const frame = 1 / document.fps;
    const start = Math.min(editPlayheadSeconds, Math.max(0, document.duration_seconds - frame));
    const maximumDuration = Math.max(frame, document.duration_seconds - start);
    setTextDraft({
      kind,
      start,
      maximumDuration,
      content: kind === 'caption' ? t`字幕` : t`文字`,
      duration: Math.min(5, maximumDuration),
    });
  };

  const insertTextClip = () => {
    if (readOnly || textDraft === null) return;
    const content = textDraft.content.trim();
    const duration = snapTimeToFrame(
      Math.min(textDraft.maximumDuration, Math.max(1 / document.fps, textDraft.duration)),
      document.fps,
    );
    if (content === '' || duration < 1 / document.fps) return;
    const clipId = globalThis.crypto.randomUUID();
    const clip: TimelineClip = {
      id: clipId,
      name: content.slice(0, 80),
      capture_intent: null,
      material: { kind: 'planned' },
      placement: {
        start: textDraft.start,
        duration,
        source_in: 0,
        source_out: duration,
        speed: 1,
        reverse: false,
        frame_hold_source_time: null,
        volume: 1,
        pan: 0,
        enabled: true,
      },
      transform: { x: 0, y: textDraft.kind === 'caption' ? 360 : 0, scale_x: 1, scale_y: 1, rotation: 0, opacity: 1 },
      effects: [],
      transitions: { video_in: null, video_out: null, audio_in: null, audio_out: null },
      text: {
        content,
        font_family: 'Arial',
        font_asset_id: null,
        font_size: textDraft.kind === 'caption' ? 48 : 72,
        color: DEFAULT_EDITOR_TEXT_COLOR,
        background: DEFAULT_EDITOR_TEXT_BACKGROUND,
        align: 'center',
      },
      metadata: {},
      group_id: null,
      link_group_id: null,
      keyframes: [],
      speed_segments: [],
    };
    const existing = document.tracks.find((track) => track.id === targetTrackId && track.kind === textDraft.kind && !track.locked)
      ?? document.tracks.find((track) => track.kind === textDraft.kind && !track.locked)
      ?? null;
    if (existing === null) {
      const number = document.tracks.filter((track) => track.kind === textDraft.kind).length + 1;
      const trackId = globalThis.crypto.randomUUID();
      onInsertTrack({
        id: trackId,
        name: `${textDraft.kind === 'caption' ? t`字幕` : t`文字`} ${number}`,
        kind: textDraft.kind,
        order: document.tracks.length,
        muted: false,
        solo: false,
        volume: 1,
        pan: 0,
        keyframes: [],
        locked: false,
        hidden: false,
        clips: [clip],
      }, document.tracks.length);
      onTargetTrack(trackId, textDraft.kind);
    } else {
      onReplaceTrackClips(existing.id, [...existing.clips, clip].toSorted((left, right) => (
        left.placement.start - right.placement.start || left.id.localeCompare(right.id)
      )));
      onTargetTrack(existing.id, textDraft.kind);
    }
    setTextDraft(null);
  };

  const reorderTrack = (trackId: string, direction: -1 | 1) => {
    if (readOnly || trackId === document.story_track_id) return;
    const nonStoryIds = [...nonStoryTrackIds];
    const index = nonStoryIds.indexOf(trackId);
    const target = index + direction;
    if (index < 0 || target < 0 || target >= nonStoryIds.length) return;
    [nonStoryIds[index], nonStoryIds[target]] = [nonStoryIds[target]!, nonStoryIds[index]!];
    onReorderTracks([document.story_track_id, ...nonStoryIds]);
  };

  const selectedMarker = selectedMarkerId === null
    ? null
    : document.markers.find((marker) => marker.id === selectedMarkerId) ?? null;

  const navigateEditPoint = (direction: -1 | 1, allTracks = false) => {
    const next = adjacentTimelineTime(timelineEditPoints({
      tracks: document.tracks,
      targetTrackIds: targetTrackIdSet,
      allTracks,
      duration: document.duration_seconds,
    }), playheadSeconds, direction, document.fps);
    if (next !== null) onSeek(next);
  };

  const navigateMarker = (direction: -1 | 1) => {
    const marker = adjacentMarker(document.markers, playheadSeconds, direction, document.fps);
    if (marker === null) return;
    setSelectedMarkerId(marker.id);
    onSeek(marker.time);
  };

  const captions = timelineCaptionClips(document.tracks);
  const navigateCaption = (direction: -1 | 1) => {
    const clip = adjacentCaptionClip(captions, playheadSeconds, direction);
    if (clip === null) return;
    onSelectClip(clip.id);
    onSeek(clip.placement.start);
  };

  const exportCaptions = () => {
    if (captions.length === 0 || !nativeShell.available) return;
    const bytes = new TextEncoder().encode(`\uFEFF${serializeCaptionSrt(document.tracks)}`);
    void nativeShell.saveBytes({
      title: t`导出字幕`,
      defaultFileName: 'captions.srt',
      filters: [{ name: 'SubRip', extensions: ['srt'] }],
      bytes,
    }).then((path) => {
      if (path !== null) toast.success(t`字幕文件已导出`, { description: path });
    }).catch((cause: unknown) => {
      const detail = cause instanceof Error && cause.message.trim() !== '' ? cause.message : String(cause);
      toast.error(t`导出字幕失败`, { description: detail });
    });
  };

  const addMarker = () => {
    if (readOnly) return;
    const existing = document.markers.find((marker) => Math.abs(marker.time - editPlayheadSeconds) <= 0.5 / document.fps);
    if (existing !== undefined) {
      setSelectedMarkerId(existing.id);
      setMarkerDraft({ ...existing });
      return;
    }
    const number = document.markers.length + 1;
    const marker: EditorMarker = {
      id: globalThis.crypto.randomUUID(),
      time: editPlayheadSeconds,
      duration: 0,
      label: t`标记 ${number}`,
      color: DEFAULT_TIMELINE_MARKER_COLOR,
      kind: 'comment',
      comment: '',
    };
    setSelectedMarkerId(marker.id);
    onReplaceMarkers([...document.markers, marker]);
  };

  const editSelectedMarker = () => {
    if (selectedMarker !== null) setMarkerDraft({ ...selectedMarker });
  };

  const deleteSelectedMarker = () => {
    if (readOnly || selectedMarker === null) return;
    onReplaceMarkers(document.markers.filter((marker) => marker.id !== selectedMarker.id));
    setSelectedMarkerId(null);
  };

  const clearMarkers = () => {
    if (readOnly || document.markers.length === 0) return;
    const count = document.markers.length;
    onReplaceMarkers([]);
    setSelectedMarkerId(null);
    toast.info(t`已清除 ${count} 个标记`, {
      description: t`可按 Ctrl/Cmd+Z 撤销。`,
      action: { label: <Trans>撤销</Trans>, onAction: onUndo },
    });
  };

  const requestRemoveTrack = (trackId: string) => {
    const track = document.tracks.find((candidate) => candidate.id === trackId);
    if (track === undefined || readOnly || track.locked || track.id === document.story_track_id) return;
    if (track.clips.length > 0) {
      setPendingDestructive({ kind: 'remove_track', track });
      return;
    }
    onRemoveTrack(track.id);
    toast.info(t`已删除轨道「${track.name}」`, {
      description: t`可按 Ctrl/Cmd+Z 撤销。`,
    });
  };

  return {
    nativeShellAvailable: nativeShell.available,
    captions,
    selectedMarker,
    previewCrossTrackTarget,
    moveSelectionAcrossTrack,
    exitTrimMode,
    toggleTrimMode,
    toggleTrimModeEdit,
    adjustTrimMode,
    addTrack,
    openTextClipDraft,
    insertTextClip,
    reorderTrack,
    navigateEditPoint,
    navigateMarker,
    navigateCaption,
    exportCaptions,
    addMarker,
    editSelectedMarker,
    deleteSelectedMarker,
    clearMarkers,
    requestRemoveTrack,
  };
}
