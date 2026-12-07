import { t } from '@lingui/core/macro';
import type { EditingDocument, EditorMarker, TimelineClip, TimelineTrack } from '../../../shared/desktop/dto';
import type { TimeScale } from '../../../design/timeline/timeScale';
import { planTimelineAddEdit } from '../timelineAddEdit';
import { trimRippleClip } from '../timelineEditing';
import { closeAllTimelineGaps, closeTimelineGap, timelineGaps } from '../timelineGaps';
import {
  clipMediaDuration,
  clipSourceTimeAtLocalTime,
  resolveTimelineSnap,
  snapTimeToFrame,
  trimTimelineClip,
} from '../timelineInteraction';
import { resolveTimelinePasteTargets, type TimelineClipboard } from '../timelinePaste';
import type { TimelinePasteAttributeSelection } from '../timelinePasteAttributes';
import {
  applyTimelineCutTransition,
  planDefaultTimelineTransitions,
  type TimelineCutTransition,
  type TimelineTransitionAlignment,
} from '../timelineTransitions';
import { timelineClipboardFromSelection } from './helpers';
import { createTimelineClipboardCommands } from './timelineClipboardCommands';
import type { SelectedTimelineGap, SelectedTimelineTransition, TimelineSnapPoint } from './types';

export interface UseTimelineEditCommandsArgs {
  readonly document: EditingDocument;
  readonly readOnly: boolean;
  readonly scale: TimeScale;
  readonly snapEnabled: boolean;
  readonly activeSnapPoints: readonly TimelineSnapPoint[];
  readonly editPlayheadSeconds: number;
  readonly rangeInSeconds: number | null;
  readonly rangeOutSeconds: number | null;
  readonly selectedClip: TimelineClip | null;
  readonly selectedTrack: TimelineTrack | null;
  readonly selectedClipIdSet: ReadonlySet<string>;
  readonly selectedClips: readonly TimelineClip[];
  readonly selectedTrackGroups: readonly { readonly track: TimelineTrack; readonly clips: readonly TimelineClip[] }[];
  readonly editableSelectedTrackGroups: readonly { readonly track: TimelineTrack; readonly clips: readonly TimelineClip[] }[];
  readonly allTimelineClips: readonly TimelineClip[];
  readonly sharedLinkGroupId: string | null;
  readonly canChangeLinks: boolean;
  readonly canGroup: boolean;
  readonly canUngroup: boolean;
  readonly targetTrackIdSet: ReadonlySet<string>;
  readonly targetedTracks: readonly TimelineTrack[];
  readonly selectedTransition: SelectedTimelineTransition | null;
  readonly selectedTransitionTrack: TimelineTrack | null;
  readonly selectedCutTransition: TimelineCutTransition | null;
  readonly selectedGap: SelectedTimelineGap | null;
  readonly selectedGapTrack: TimelineTrack | null;
  readonly selectedEditPoint: { readonly clipId: string; readonly edge: 'start' | 'end' } | null;
  readonly clipboard: TimelineClipboard | null;
  readonly setClipboard: (clipboard: TimelineClipboard | null) => void;
  readonly transitionClipboard: TimelineCutTransition | null;
  readonly setTransitionClipboard: (clipboard: TimelineCutTransition | null) => void;
  readonly setSelectedGap: (gap: SelectedTimelineGap | null) => void;
  readonly pasteAttributeSelection: TimelinePasteAttributeSelection;
  readonly setPasteAttributesOpen: (open: boolean) => void;
  readonly onSelectClip: (clipId: string, additive?: boolean, range?: boolean) => void;
  readonly onSelectClips: (clipIds: readonly string[]) => void;
  readonly onMatchFrame: (clipId: string, sourceTime: number) => void;
  readonly onRangeChange: (rangeInSeconds: number | null, rangeOutSeconds: number | null) => void;
  readonly onReplaceClip: (clip: TimelineClip) => void;
  readonly onReplaceTrackClips: (trackId: string, clips: readonly TimelineClip[]) => void;
  readonly onReplaceTrackClipGroups: (
    groups: readonly { readonly trackId: string; readonly clips: readonly TimelineClip[] }[],
    markers?: readonly EditorMarker[],
  ) => void;
  readonly onReplaceClips: (clips: readonly TimelineClip[], intent: 'link' | 'group') => void;
}

export function useTimelineEditCommands({
  document,
  readOnly,
  scale,
  snapEnabled,
  activeSnapPoints,
  editPlayheadSeconds,
  rangeInSeconds,
  rangeOutSeconds,
  selectedClip,
  selectedTrack,
  selectedClipIdSet,
  selectedClips,
  selectedTrackGroups,
  editableSelectedTrackGroups,
  allTimelineClips,
  sharedLinkGroupId,
  canChangeLinks,
  canGroup,
  canUngroup,
  targetTrackIdSet,
  targetedTracks,
  selectedTransition,
  selectedTransitionTrack,
  selectedCutTransition,
  selectedGap,
  selectedGapTrack,
  selectedEditPoint,
  clipboard,
  setClipboard,
  transitionClipboard,
  setTransitionClipboard,
  setSelectedGap,
  pasteAttributeSelection,
  setPasteAttributesOpen,
  onSelectClip,
  onSelectClips,
  onMatchFrame,
  onRangeChange,
  onReplaceClip,
  onReplaceTrackClips,
  onReplaceTrackClipGroups,
  onReplaceClips,
}: UseTimelineEditCommandsArgs) {
  const clipCrossesTime = (clip: TimelineClip, time: number) => time > clip.placement.start + 0.5 / document.fps
    && time < clip.placement.start + clip.placement.duration - 0.5 / document.fps;
  const canAddEdit = !readOnly && targetedTracks.some((track) => (
    !track.locked && track.clips.some((clip) => clipCrossesTime(clip, editPlayheadSeconds))
  ));
  const canAddEditAll = !readOnly && document.tracks.some((track) => (
    !track.locked && track.clips.some((clip) => clipCrossesTime(clip, editPlayheadSeconds))
  ));
  /** Why split is unavailable: the disabled button's tooltip and the shortcut's toast say the same thing. */
  const addEditUnavailableReason = readOnly ? t`时间轴当前只读` : t`把播放头移到未锁定的目标轨片段内再分割`;
  const addEditAllUnavailableReason = readOnly ? t`时间轴当前只读` : t`把播放头移到未锁定的片段内再分割`;
  const canDelete = !readOnly && editableSelectedTrackGroups.length > 0;
  const canCloseSelectedGap = !readOnly
    && selectedGap !== null
    && selectedGapTrack?.locked === false
    && selectedGapTrack.id !== document.story_track_id;
  const targetedGapTracks = targetedTracks.filter((track) => (
    !track.locked && track.id !== document.story_track_id && timelineGaps(track.clips).length > 0
  ));
  const canCloseAllGaps = !readOnly && targetedGapTracks.length > 0;
  const canCopy = selectedTrackGroups.length > 0;
  const selectedClipboard = canCopy ? timelineClipboardFromSelection(selectedTrackGroups) : null;
  const canToggleClipEnabled = !readOnly && editableSelectedTrackGroups.length > 0;
  const canPaste = !readOnly
    && clipboard !== null
    && resolveTimelinePasteTargets(document.tracks, targetTrackIdSet, clipboard) !== null;
  const canDuplicate = !readOnly
    && selectedClipboard !== null
    && resolveTimelinePasteTargets(document.tracks, targetTrackIdSet, selectedClipboard) !== null;
  const pasteAttributeSource = clipboard?.groups.flatMap((group) => group.clips)[0] ?? null;
  const canPasteAttributes = !readOnly && pasteAttributeSource !== null && editableSelectedTrackGroups.length > 0;
  const canCopyTransition = selectedCutTransition !== null;
  const canPasteTransition = !readOnly
    && selectedTransition !== null
    && selectedTransitionTrack?.locked === false
    && transitionClipboard?.channel === selectedTransition.channel;
  const rangeStart = rangeInSeconds === null || rangeOutSeconds === null
    ? null
    : Math.min(rangeInSeconds, rangeOutSeconds);
  const rangeEnd = rangeInSeconds === null || rangeOutSeconds === null
    ? null
    : Math.max(rangeInSeconds, rangeOutSeconds);
  const editableTargetedTracks = targetedTracks.filter((track) => !track.locked);
  const canEditRange = !readOnly
    && editableTargetedTracks.length > 0
    && rangeStart !== null
    && rangeEnd !== null
    && rangeEnd - rangeStart >= 1 / document.fps;
  const canLiftRange = canEditRange;
  const canExtractRange = canEditRange;
  const canRippleTrimToPlayhead = !readOnly
    && selectedClip !== null
    && selectedTrack?.id === document.story_track_id
    && !selectedTrack.locked
    && editPlayheadSeconds > selectedClip.placement.start + 1 / document.fps
    && editPlayheadSeconds < selectedClip.placement.start + selectedClip.placement.duration - 1 / document.fps;

  const matchFrameClip = targetedTracks.toSorted((left, right) => right.order - left.order)
    .flatMap((track) => track.clips)
    .find((clip) => editPlayheadSeconds >= clip.placement.start
      && editPlayheadSeconds < clip.placement.start + clip.placement.duration) ?? null;

  const matchFrame = () => {
    if (matchFrameClip === null) return;
    onMatchFrame(
      matchFrameClip.id,
      clipSourceTimeAtLocalTime(matchFrameClip, editPlayheadSeconds - matchFrameClip.placement.start),
    );
  };

  const extendSelectedEditToPlayhead = () => {
    if (readOnly || selectedEditPoint === null) return;
    const track = document.tracks.find((candidate) => candidate.clips.some((clip) => clip.id === selectedEditPoint.clipId));
    const clip = track?.clips.find((candidate) => candidate.id === selectedEditPoint.clipId);
    if (track === undefined || track.locked || clip === undefined) return;
    const replacement = trimTimelineClip(
      clip,
      selectedEditPoint.edge,
      editPlayheadSeconds,
      document.fps,
      clipMediaDuration(clip),
    );
    if (JSON.stringify(replacement.placement) === JSON.stringify(clip.placement)) return;
    onReplaceTrackClips(
      track.id,
      track.id === document.story_track_id
        ? trimRippleClip(track.clips, replacement)
        : track.clips.map((candidate) => candidate.id === clip.id ? replacement : candidate),
    );
  };

  const addEditAt = ({
    time,
    allTracks = false,
    followLinkedClips = true,
    explicitTrackId = null,
    snap = false,
  }: {
    readonly time: number;
    readonly allTracks?: boolean;
    readonly followLinkedClips?: boolean;
    readonly explicitTrackId?: string | null;
    readonly snap?: boolean;
  }) => {
    if (readOnly) return;
    const editTime = snap && snapEnabled
      ? resolveTimelineSnap(
          time,
          [0],
          activeSnapPoints.map((point) => point.time),
          10 / scale.pixelsPerSecond,
        ).anchorTime
      : time;
    const plan = planTimelineAddEdit({
      tracks: document.tracks,
      targetTrackIds: explicitTrackId === null ? targetTrackIdSet : new Set([explicitTrackId]),
      timelineTime: snapTimeToFrame(editTime, document.fps),
      fps: document.fps,
      allTracks,
      followLinkedClips,
      createId: () => globalThis.crypto.randomUUID(),
    });
    if (plan === null) return;
    onReplaceTrackClipGroups(plan.updates);
    onSelectClips(plan.rightClipIds);
  };
  const addEdit = () => addEditAt({ time: editPlayheadSeconds });
  const addEditAll = () => addEditAt({ time: editPlayheadSeconds, allTracks: true });

  const defaultTransitionUpdates = (
    channel: 'video' | 'audio',
    mode: 'at_playhead' | 'selection',
    tracks = document.tracks,
  ) => planDefaultTimelineTransitions({
    tracks,
    storyTrackId: document.story_track_id,
    targetTrackIds: targetTrackIdSet,
    selectedClipIds: selectedClipIdSet,
    timelineTime: editPlayheadSeconds,
    channel,
    mode,
    fps: document.fps,
  });
  const applyDefaultTransition = (channel: 'video' | 'audio') => {
    if (readOnly) return;
    const updates = defaultTransitionUpdates(channel, 'at_playhead');
    if (updates.length > 0) onReplaceTrackClipGroups(updates);
  };
  const applyDefaultTransitionsToSelection = () => {
    if (readOnly) return;
    const videoUpdates = defaultTransitionUpdates('video', 'selection');
    const videoByTrack = new Map(videoUpdates.map((update) => [update.trackId, update.clips]));
    const tracksWithVideo = document.tracks.map((track) => ({
      ...track,
      clips: [...(videoByTrack.get(track.id) ?? track.clips)],
    }));
    const audioUpdates = defaultTransitionUpdates('audio', 'selection', tracksWithVideo);
    const updatesByTrack = new Map(videoUpdates.map((update) => [update.trackId, update]));
    for (const update of audioUpdates) updatesByTrack.set(update.trackId, update);
    if (updatesByTrack.size > 0) onReplaceTrackClipGroups([...updatesByTrack.values()]);
  };

  const closeSelectedGap = () => {
    if (!canCloseSelectedGap || selectedGap === null || selectedGapTrack === null) return;
    onReplaceTrackClips(selectedGapTrack.id, closeTimelineGap(selectedGapTrack.clips, selectedGap));
    setSelectedGap(null);
  };
  const closeAllTargetGaps = () => {
    if (!canCloseAllGaps) return;
    onReplaceTrackClipGroups(targetedGapTracks.map((track) => ({
      trackId: track.id,
      clips: closeAllTimelineGaps(track.clips),
    })));
    setSelectedGap(null);
  };

  const replaceSelectedCutTransition = (transition: TimelineCutTransition | null) => {
    if (readOnly || selectedTransition === null || selectedTransitionTrack === null || selectedTransitionTrack.locked) return;
    const clips = applyTimelineCutTransition(
      selectedTransitionTrack,
      selectedTransition.clipId,
      selectedTransition.channel,
      selectedTransition.edge,
      transition,
      document.fps,
    );
    if (JSON.stringify(clips) !== JSON.stringify(selectedTransitionTrack.clips)) {
      onReplaceTrackClips(selectedTransitionTrack.id, clips);
    }
  };
  const alignSelectedCutTransition = (alignment: Exclude<TimelineTransitionAlignment, 'custom_start'>) => {
    if (selectedCutTransition === null) return;
    replaceSelectedCutTransition({ ...selectedCutTransition, alignment });
  };
  const copySelectedTransition = () => {
    if (selectedCutTransition !== null) setTransitionClipboard(selectedCutTransition);
  };
  const pasteSelectedTransition = () => {
    if (canPasteTransition && transitionClipboard !== null) replaceSelectedCutTransition(transitionClipboard);
  };

  const rippleTrimToPlayhead = (edge: 'start' | 'end') => {
    if (!canRippleTrimToPlayhead || selectedClip === null || selectedTrack === null) return;
    const replacement = trimTimelineClip(
      selectedClip,
      edge,
      editPlayheadSeconds,
      document.fps,
      clipMediaDuration(selectedClip),
    );
    onReplaceTrackClips(selectedTrack.id, trimRippleClip(selectedTrack.clips, replacement));
  };

  const clipboardCommands = createTimelineClipboardCommands({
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
  });

  return {
    canAddEdit,
    canAddEditAll,
    addEditUnavailableReason,
    addEditAllUnavailableReason,
    canDelete,
    canCloseSelectedGap,
    canCloseAllGaps,
    canCopy,
    canToggleClipEnabled,
    canPaste,
    canDuplicate,
    pasteAttributeSource,
    canPasteAttributes,
    canCopyTransition,
    canPasteTransition,
    rangeStart,
    rangeEnd,
    canLiftRange,
    canExtractRange,
    canRippleTrimToPlayhead,
    matchFrameClip,
    matchFrame,
    extendSelectedEditToPlayhead,
    addEditAt,
    addEdit,
    addEditAll,
    defaultTransitionUpdates,
    applyDefaultTransition,
    applyDefaultTransitionsToSelection,
    closeSelectedGap,
    closeAllTargetGaps,
    alignSelectedCutTransition,
    copySelectedTransition,
    pasteSelectedTransition,
    rippleTrimToPlayhead,
    ...clipboardCommands,
  };
}
