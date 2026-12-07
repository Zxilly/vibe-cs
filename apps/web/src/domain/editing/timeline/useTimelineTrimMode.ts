import type { EditingDocument, EditorMarker, TimelineClip } from '../../../shared/desktop/dto';
import { rollTimelineEdits, type TimelineRollingPreview } from '../timelineInteraction';
import type { TimelineEditTool } from '../TimelineToolStrip';
import { rollingEditPoints } from './helpers';
import type { TrimModeEdit } from './types';

export function useTimelineTrimMode({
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
}: {
  readonly document: EditingDocument;
  readonly readOnly: boolean;
  readonly editPlayheadSeconds: number;
  readonly selectedEditPoint: { readonly clipId: string; readonly edge: 'start' | 'end' } | null;
  readonly trimModeEdit: TrimModeEdit | null;
  readonly activeTrimModeEdits: readonly TrimModeEdit[];
  readonly setTrimModeEdit: (edit: TrimModeEdit | null) => void;
  readonly setAdditionalTrimModeEdits: (edits: readonly TrimModeEdit[]) => void;
  readonly setRollingPreviewTime: (time: number | null) => void;
  readonly setEditTool: (tool: TimelineEditTool) => void;
  readonly onSeek: (seconds: number) => void;
  readonly onShuttle: (direction: -1 | 0 | 1) => void;
  readonly onReplaceTrackClipGroups: (
    groups: readonly { readonly trackId: string; readonly clips: readonly TimelineClip[] }[],
    markers?: readonly EditorMarker[],
  ) => void;
  readonly onPreviewRollingEdit: (preview: TimelineRollingPreview | null) => void;
  readonly onTrimPlaybackRangeChange: (range: { readonly start: number; readonly end: number } | null) => void;
}) {
  const exitTrimMode = () => {
    setTrimModeEdit(null);
    setAdditionalTrimModeEdits([]);
    setRollingPreviewTime(null);
    onPreviewRollingEdit(null);
    onTrimPlaybackRangeChange(null);
  };

  const presentTrimModeEdits = (edits: typeof activeTrimModeEdits) => {
    const primary = edits[0];
    if (primary === undefined) {
      exitTrimMode();
      return;
    }
    setTrimModeEdit(primary);
    setAdditionalTrimModeEdits(edits.slice(1));
    setRollingPreviewTime(primary.editTime);
    onPreviewRollingEdit({
      leftClipId: primary.leftClipId,
      rightClipId: primary.rightClipId,
      editTime: primary.editTime,
    });
    onTrimPlaybackRangeChange({
      start: Math.max(0, primary.editTime - 1.5),
      end: Math.min(document.duration_seconds, primary.editTime + 1.5),
    });
    onSeek(primary.editTime);
  };

  const enterTrimMode = () => {
    const story = document.tracks.find((track) => track.id === document.story_track_id);
    if (story === undefined || story.locked) return;
    const points = rollingEditPoints(story.clips, document.fps);
    const selectedPoint = selectedEditPoint === null ? undefined : points.find((point) => (
      selectedEditPoint.edge === 'end'
        ? point.left.id === selectedEditPoint.clipId
        : point.right.id === selectedEditPoint.clipId
    ));
    const point = selectedPoint ?? points.toSorted((left, right) => (
      Math.abs(left.left.placement.start + left.left.placement.duration - editPlayheadSeconds)
      - Math.abs(right.left.placement.start + right.left.placement.duration - editPlayheadSeconds)
    ))[0];
    if (point === undefined) return;
    const editTime = point.left.placement.start + point.left.placement.duration;
    const preview = { trackId: story.id, leftClipId: point.left.id, rightClipId: point.right.id, editTime };
    setEditTool('rolling');
    presentTrimModeEdits([preview]);
    onShuttle(0);
  };

  const toggleTrimMode = () => trimModeEdit === null ? enterTrimMode() : exitTrimMode();

  const toggleTrimModeEdit = (edit: TrimModeEdit) => {
    if (trimModeEdit === null) return;
    const key = `${edit.trackId}:${edit.leftClipId}:${edit.rightClipId}`;
    const index = activeTrimModeEdits.findIndex((candidate) => `${candidate.trackId}:${candidate.leftClipId}:${candidate.rightClipId}` === key);
    if (index >= 0) {
      if (activeTrimModeEdits.length === 1) return;
      presentTrimModeEdits(activeTrimModeEdits.filter((_, candidateIndex) => candidateIndex !== index));
    } else presentTrimModeEdits([...activeTrimModeEdits, edit]);
  };

  const adjustTrimMode = (frames: number) => {
    if (trimModeEdit === null || readOnly) return;
    const requestedDelta = frames / document.fps;
    const grouped = new Map<string, typeof activeTrimModeEdits>();
    for (const edit of activeTrimModeEdits) grouped.set(edit.trackId, [...(grouped.get(edit.trackId) ?? []), edit]);
    const preliminary = [...grouped].map(([trackId, edits]) => {
      const track = document.tracks.find((candidate) => candidate.id === trackId);
      if (track === undefined || track.locked) return null;
      const rolled = rollTimelineEdits(track.clips, edits, requestedDelta, document.fps);
      return rolled === null ? null : { track, rolled };
    });
    if (preliminary.some((item) => item === null)) return;
    const ready = preliminary.filter((item): item is NonNullable<typeof item> => item !== null);
    const delta = requestedDelta < 0
      ? Math.max(...ready.map((item) => item.rolled.delta))
      : Math.min(...ready.map((item) => item.rolled.delta));
    const updates = ready.map(({ track }) => {
      const edits = grouped.get(track.id)!;
      const rolled = rollTimelineEdits(track.clips, edits, delta, document.fps)!;
      return { trackId: track.id, clips: rolled.clips };
    });
    const nextEdits = activeTrimModeEdits.map((edit) => ({ ...edit, editTime: edit.editTime + delta }));
    onReplaceTrackClipGroups(updates);
    presentTrimModeEdits(nextEdits);
  };

  return {
    exitTrimMode,
    toggleTrimMode,
    toggleTrimModeEdit,
    adjustTrimMode,
  };
}
