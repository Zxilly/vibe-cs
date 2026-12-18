import { useMatchAnalyses, useTimelineEvents } from '../../../data/match';
import { timelineCombatMarkers } from './combatMarkers';
import { useEffect, useMemo, useRef, useState } from 'react';

import type {
  EditingDocument,
  EditorMarker,
  NestedSequenceMedia,
  ProjectChangeGroup,
  TimelineClip,
} from '../../../shared/desktop/dto';
import { hasTimelineDelta, projectStoryTimelineChanges } from '../timelineChangeProjection';
import { timelineGaps } from '../timelineGaps';
import {
  canRateStretchTimelineClip,
  canSlipTimelineClip,
  snapTimeToFrame,
  type TimelineRollingPreview,
  type TimelineSlidePreview,
} from '../timelineInteraction';
import type { TimelineClipboard } from '../timelinePaste';
import type { TimelinePasteAttributeSelection } from '../timelinePasteAttributes';
import { timelineSelectionState } from '../timelineSelection';
import { timelineClipOutOfSyncFrames } from '../timelineSyncStatus';
import { timelineCutTransition, type TimelineCutTransition } from '../timelineTransitions';
import type { TimelineEditTool } from '../TimelineToolStrip';
import { readTimelineClipboard, writeTimelineClipboard } from '../timelineWorkspaceSession';
import {
  buildRenderedTracks,
  rollingEditPoints,
  slideEditTriples,
} from './helpers';
import {
  MAX_TRACK_HEIGHT,
  MIN_TRACK_HEIGHT,
  NO_CLIPS,
  type ClipContextMenuState,
  type PendingDestructiveAction,
  type SelectedTimelineGap,
  type SelectedTimelineTransition,
  type TimelineDisplaySettings,
  type TimelineTextDraft,
  type TrimModeEdit,
} from './types';

export function useProjectTimelineState({
  projectId,
  document,
  readOnly,
  nestedSequenceMediaByClipId,
  nestedSequencePending,
  reviewGroup,
  selectedClipId,
  selectedClipIds,
  targetTrackIds,
  syncLockedTrackIds,
  timelineTimeSeconds,
  snapEnabled: controlledSnapEnabled,
  onToggleSnap: controlledOnToggleSnap,
  onSelectClip,
  onSeek,
  onPreviewClips,
  onPreviewRollingEdit,
  onPreviewSlideEdit,
}: {
  readonly projectId: string;
  readonly document: EditingDocument;
  readonly readOnly: boolean;
  readonly nestedSequenceMediaByClipId: ReadonlyMap<string, NestedSequenceMedia>;
  readonly nestedSequencePending: boolean;
  readonly reviewGroup: ProjectChangeGroup | null;
  readonly selectedClipId: string | null;
  readonly selectedClipIds: readonly string[];
  readonly targetTrackIds: readonly string[];
  readonly syncLockedTrackIds: readonly string[];
  readonly timelineTimeSeconds: number;
  readonly snapEnabled?: boolean | undefined;
  readonly onToggleSnap?: (() => void) | undefined;
  readonly onSelectClip: (clipId: string, additive?: boolean, range?: boolean) => void;
  readonly onSeek: (seconds: number) => void;
  readonly onPreviewClips: (clips: readonly TimelineClip[]) => void;
  readonly onPreviewRollingEdit: (preview: TimelineRollingPreview | null) => void;
  readonly onPreviewSlideEdit: (preview: TimelineSlidePreview | null) => void;
}) {
  const [displaySettings, setDisplaySettings] = useState<TimelineDisplaySettings>({
    names: true,
    thumbnailMode: 'frames',
    waveforms: true,
    keyframes: true,
    repeatedFrames: true,
    throughEdits: true,
  });
  const [smoothScrollEnabled, setSmoothScrollEnabled] = useState(false);
  const [advancedOperationsOpen, setAdvancedOperationsOpen] = useState(false);
  const [editTool, setEditTool] = useState<TimelineEditTool>('selection');
  const [localSnapEnabled, setLocalSnapEnabled] = useState(true);
  const snapEnabled = controlledSnapEnabled ?? localSnapEnabled;
  const setSnapEnabled = (updater: boolean | ((current: boolean) => boolean)) => {
    if (controlledOnToggleSnap !== undefined) {
      const next = typeof updater === 'function' ? updater(snapEnabled) : updater;
      if (next !== snapEnabled) controlledOnToggleSnap();
      return;
    }
    setLocalSnapEnabled(updater);
  };
  const [rollingPreviewTime, setRollingPreviewTime] = useState<number | null>(null);
  const [ratePreviewDuration, setRatePreviewDuration] = useState<number | null>(null);
  const [slidePreviewTime, setSlidePreviewTime] = useState<number | null>(null);
  const [changeFilter, setChangeFilter] = useState<'all' | 'selected'>('all');
  const [snapGuideTime, setSnapGuideTime] = useState<number | null>(null);
  const [markerDraft, setMarkerDraft] = useState<EditorMarker | null>(null);
  const [selectedMarkerId, setSelectedMarkerId] = useState<string | null>(null);
  const [selectedEditPoint, setSelectedEditPoint] = useState<{ readonly clipId: string; readonly edge: 'start' | 'end' } | null>(null);
  const [trimModeEdit, setTrimModeEdit] = useState<TrimModeEdit | null>(null);
  const [additionalTrimModeEdits, setAdditionalTrimModeEdits] = useState<readonly TrimModeEdit[]>([]);
  const activeTrimModeEdits = useMemo(
    () => trimModeEdit === null ? [] : [trimModeEdit, ...additionalTrimModeEdits],
    [additionalTrimModeEdits, trimModeEdit],
  );
  const selectedTrimModeEditKeys = useMemo(() => new Set(activeTrimModeEdits.map((edit) => (
    `${edit.trackId}:${edit.leftClipId}:${edit.rightClipId}`
  ))), [activeTrimModeEdits]);
  const [textDraft, setTextDraft] = useState<TimelineTextDraft | null>(null);
  const [nestedSequenceName, setNestedSequenceName] = useState<string | null>(null);
  const [clipContextMenu, setClipContextMenu] = useState<ClipContextMenuState | null>(null);
  const [pendingDestructive, setPendingDestructive] = useState<PendingDestructiveAction | null>(null);
  const [crossTrackTargetId, setCrossTrackTargetId] = useState<string | null>(null);
  const [trackHeights, setTrackHeights] = useState<Readonly<Record<string, number>>>({});
  const [collapsedTrackRows, setCollapsedTrackRows] = useState<ReadonlySet<string>>(new Set());
  const [clipboard, setClipboard] = useState<TimelineClipboard | null>(null);
  const [transitionClipboard, setTransitionClipboard] = useState<TimelineCutTransition | null>(null);
  const [selectedTransition, setSelectedTransition] = useState<SelectedTimelineTransition | null>(null);
  const [selectedGap, setSelectedGap] = useState<SelectedTimelineGap | null>(null);
  const [pasteAttributesOpen, setPasteAttributesOpen] = useState(false);
  const [pasteAttributeSelection, setPasteAttributeSelection] = useState<TimelinePasteAttributeSelection>({
    transform: true,
    effects: true,
    keyframes: true,
    transitions: true,
    audio: false,
  });
  const [clipboardSessionProjectId, setClipboardSessionProjectId] = useState<string | null>(null);

  useEffect(() => {
    // oxlint-disable-next-line react/set-state-in-effect, react/no-deriving-state-in-effects -- reads this Project's clipboard from localStorage when the Project changes
    setClipboard(readTimelineClipboard(projectId, globalThis.localStorage));
    // oxlint-disable-next-line react/no-deriving-state-in-effects -- marks the clipboard read above as done for this Project
    setClipboardSessionProjectId(projectId);
  }, [projectId]);
  useEffect(() => {
    if (clipboardSessionProjectId !== projectId) return;
    writeTimelineClipboard(projectId, globalThis.localStorage, clipboard);
  }, [clipboard, clipboardSessionProjectId, projectId]);
  useEffect(() => {
    if (selectedMarkerId !== null && !document.markers.some((marker) => marker.id === selectedMarkerId)) {
      // oxlint-disable-next-line react/set-state-in-effect -- drops a selected marker the document no longer has
      setSelectedMarkerId(null);
    }
  }, [document.markers, selectedMarkerId]);
  useEffect(() => {
    if (clipContextMenu === null) return undefined;
    const close = () => setClipContextMenu(null);
    const onKey = (event: KeyboardEvent) => { if (event.key === 'Escape') close(); };
    window.addEventListener('pointerdown', close);
    window.addEventListener('keydown', onKey);
    return () => {
      window.removeEventListener('pointerdown', close);
      window.removeEventListener('keydown', onKey);
    };
  }, [clipContextMenu]);

  const story = document.tracks.find((track) => track.id === document.story_track_id) ?? null;
  const clips = story?.clips ?? NO_CLIPS;
  const selectedClip = document.tracks.flatMap((track) => track.clips).find((clip) => clip.id === selectedClipId) ?? null;
  const selectedTrack = document.tracks.find((track) => track.clips.some((clip) => clip.id === selectedClipId)) ?? null;
  const selectedTransitionTrack = selectedTransition === null
    ? null
    : document.tracks.find((track) => track.id === selectedTransition.trackId) ?? null;
  const selectedCutTransition = selectedTransition === null || selectedTransitionTrack === null
    ? null
    : timelineCutTransition(
        selectedTransitionTrack,
        selectedTransition.clipId,
        selectedTransition.channel,
        selectedTransition.edge,
        document.fps,
      );
  const selectedGapTrack = selectedGap === null
    ? null
    : document.tracks.find((track) => track.id === selectedGap.trackId) ?? null;

  useEffect(() => {
    if (selectedTransition === null) return;
    const track = document.tracks.find((candidate) => candidate.id === selectedTransition.trackId);
    if (track === undefined
      || !selectedClipIds.includes(selectedTransition.clipId)
      || !track.clips.some((clip) => clip.id === selectedTransition.clipId)) {
      // oxlint-disable-next-line react/set-state-in-effect -- drops a selected transition whose clip is gone or deselected
      setSelectedTransition(null);
    }
  }, [document.tracks, selectedClipIds, selectedTransition]);
  useEffect(() => {
    if (selectedGap === null) return;
    const exists = selectedGapTrack !== null && timelineGaps(selectedGapTrack.clips).some((gap) => (
      Math.abs(gap.start - selectedGap.start) <= 1e-6 && Math.abs(gap.end - selectedGap.end) <= 1e-6
    ));
    // oxlint-disable-next-line react/set-state-in-effect -- drops a selected gap the track no longer has
    if (!exists) setSelectedGap(null);
  }, [selectedGap, selectedGapTrack]);

  const targetTrackIdSet = useMemo(() => new Set(targetTrackIds), [targetTrackIds]);
  const syncLockedTrackIdSet = useMemo(() => new Set(syncLockedTrackIds), [syncLockedTrackIds]);
  const targetedTracks = useMemo(
    () => document.tracks.filter((track) => targetTrackIdSet.has(track.id)),
    [document.tracks, targetTrackIdSet],
  );
  const selectionState = useMemo(
    () => timelineSelectionState(document, selectedClipIds, readOnly),
    [document, readOnly, selectedClipIds],
  );
  const allTimelineClips = useMemo(() => document.tracks.flatMap((track) => track.clips), [document.tracks]);
  const outOfSyncFramesByClipId = useMemo(() => new Map(allTimelineClips.map((clip) => [
    clip.id,
    timelineClipOutOfSyncFrames(clip, allTimelineClips, document.fps),
  ])), [allTimelineClips, document.fps]);
  const canCreateNestedSequence = !nestedSequencePending && selectionState.canNestSelection;
  const selectedNestedMedia = selectionState.selectedNestedClip === null
    ? null
    : nestedSequenceMediaByClipId.get(selectionState.selectedNestedClip.id) ?? null;
  const playheadSeconds = Math.min(document.duration_seconds, Math.max(0, timelineTimeSeconds));
  const editPlayheadSeconds = snapTimeToFrame(playheadSeconds, document.fps);
  const playheadSecondsRef = useRef(playheadSeconds);
  // oxlint-disable-next-line react/refs -- latest-value ref for handlers and effects; render does not read it
  playheadSecondsRef.current = playheadSeconds;

  const seekIntoClip = (clip: TimelineClip, time: number) => {
    const playhead = playheadSecondsRef.current;
    if (playhead >= clip.placement.start && playhead < clip.placement.start + clip.placement.duration) return;
    onSeek(time);
  };

  const capturedClips = useMemo(() => document.tracks.flatMap((track) =>
    track.hidden || track.kind === 'audio' ? [] : track.clips.filter((clip) => clip.capture_intent && clip.placement.enabled)
  ), [document.tracks]);
  const demoIds = useMemo(() => [...new Set(capturedClips.flatMap((clip) =>
    clip.capture_intent ? [clip.capture_intent.demo_id] : []
  ))], [capturedClips]);
  const { data: events, pending: eventsPending } = useTimelineEvents(demoIds);
  const analyses = useMatchAnalyses(demoIds);
  const combatMarkers = useMemo(() => timelineCombatMarkers(capturedClips, events, analyses), [analyses, capturedClips, events]);
  // Automatic fire can supply a point every few pixels. Only snap to decisive events.
  const combatSnaps = useMemo(() => combatMarkers.filter((marker) => marker.kind !== 'shots'), [combatMarkers]);
  const snapPoints = useMemo(() => [
    ...document.tracks.flatMap((track) => track.clips.flatMap((clip) => [
      { time: clip.placement.start, clipId: clip.id },
      { time: clip.placement.start + clip.placement.duration, clipId: clip.id },
    ])),
    ...combatSnaps,
    ...document.markers.map((marker) => ({ time: marker.time, clipId: null })),
    { time: playheadSeconds, clipId: null },
  ], [combatSnaps, document.markers, document.tracks, playheadSeconds]);
  const playheadSnapTimes = useMemo(() => [
    ...document.tracks.flatMap((track) => track.clips.flatMap((clip) => [
      clip.placement.start,
      clip.placement.start + clip.placement.duration,
    ])),
    ...combatSnaps.map((marker) => marker.time),
    ...document.markers.map((marker) => marker.time),
  ], [combatSnaps, document.markers, document.tracks]);
  const activeSnapPoints = useMemo(() => snapEnabled ? snapPoints : [], [snapEnabled, snapPoints]);
  const renderedTracks = useMemo(() => buildRenderedTracks(document), [document]);
  const nonStoryTrackIds = useMemo(() => [...document.tracks]
    .filter((track) => track.id !== document.story_track_id)
    .toSorted((left, right) => left.order - right.order)
    .map((track) => track.id), [document.story_track_id, document.tracks]);

  const changeProjection = useMemo(
    () => projectStoryTimelineChanges(clips, document.story_track_id, reviewGroup),
    [clips, document.story_track_id, reviewGroup],
  );
  const directChanges = useMemo(
    () => changeProjection.changes.filter((change) => !change.rippleOnly),
    [changeProjection.changes],
  );
  const selectedChange = directChanges.find((change) => change.clipId === selectedClipId) ?? null;
  const displayedChanges = useMemo(() => changeFilter === 'selected'
    ? selectedChange === null ? [] : [selectedChange]
    : directChanges, [changeFilter, directChanges, selectedChange]);
  const changeByClipId = useMemo(
    () => new Map(displayedChanges
      .filter((change) => change.current !== null)
      .map((change) => [change.clipId, change] as const)),
    [displayedChanges],
  );
  const ghostChanges = displayedChanges.filter((change) => change.kind === 'removed'
    || (change.kind === 'modified' && (hasTimelineDelta(change.startDelta) || change.durationDelta < 0)));
  const rippleChange = changeProjection.changes.find((change) => change.rippleOnly) ?? null;
  const reviewChangeCount = Math.max(changeProjection.operationCount, directChanges.length);

  // A file-only sequence has no demo events beyond the clips already shown.
  const eventClips = clips.every((clip) => clip.material.kind === 'asset' && clip.capture_intent === null) ? NO_CLIPS : clips;
  const updateTrackHeight = (rowId: string, height: number) => {
    setCollapsedTrackRows((current) => {
      if (!current.has(rowId)) return current;
      const next = new Set(current);
      next.delete(rowId);
      return next;
    });
    setTrackHeights((current) => ({
      ...current,
      [rowId]: Math.min(MAX_TRACK_HEIGHT, Math.max(MIN_TRACK_HEIGHT, height)),
    }));
  };
  const toggleTrackCollapse = (rowId: string) => {
    setCollapsedTrackRows((current) => {
      const next = new Set(current);
      if (next.has(rowId)) next.delete(rowId);
      else next.add(rowId);
      return next;
    });
  };
  const toggleDisplaySetting = (key: keyof TimelineDisplaySettings) => {
    setDisplaySettings((current) => ({ ...current, [key]: !current[key] }));
  };
  const clearAllToolPreviews = () => {
    onPreviewClips([]);
    setRollingPreviewTime(null);
    setRatePreviewDuration(null);
    setSlidePreviewTime(null);
    onPreviewRollingEdit(null);
    onPreviewSlideEdit(null);
  };
  const selectAdjacentChange = (direction: -1 | 1) => {
    if (directChanges.length === 0) return;
    const index = directChanges.findIndex((change) => change.clipId === selectedClipId);
    const nextIndex = index < 0
      ? direction > 0 ? 0 : directChanges.length - 1
      : (index + direction + directChanges.length) % directChanges.length;
    const next = directChanges[nextIndex];
    if (next?.current === null || next === undefined) return;
    onSelectClip(next.current.id);
    onSeek(next.current.placement.start);
  };

  const canRazorTool = !readOnly && document.tracks.some((track) => !track.locked && track.clips.length > 0);
  const canRippleTool = !readOnly && document.tracks.some((track) => !track.locked && track.clips.length > 0);
  const canSlipTool = !readOnly && document.tracks.some((track) => !track.locked && track.clips.some((clip) => canSlipTimelineClip(clip, document.fps)));
  const canRollTool = !readOnly && document.tracks.some((track) => !track.locked && rollingEditPoints(track.clips, document.fps).length > 0);
  const canRateTool = !readOnly && document.tracks.some((track) => !track.locked && track.clips.some(canRateStretchTimelineClip));
  const canSlideTool = !readOnly && document.tracks.some((track) => !track.locked && slideEditTriples(track.clips, document.fps).length > 0);

  return {
    displaySettings, setDisplaySettings,
    smoothScrollEnabled, setSmoothScrollEnabled,
    advancedOperationsOpen, setAdvancedOperationsOpen,
    editTool, setEditTool,
    snapEnabled, setSnapEnabled,
    rollingPreviewTime, setRollingPreviewTime,
    ratePreviewDuration, setRatePreviewDuration,
    slidePreviewTime, setSlidePreviewTime,
    changeFilter, setChangeFilter,
    snapGuideTime, setSnapGuideTime,
    markerDraft, setMarkerDraft,
    selectedMarkerId, setSelectedMarkerId,
    selectedEditPoint, setSelectedEditPoint,
    trimModeEdit, setTrimModeEdit,
    additionalTrimModeEdits, setAdditionalTrimModeEdits,
    activeTrimModeEdits, selectedTrimModeEditKeys,
    textDraft, setTextDraft,
    nestedSequenceName, setNestedSequenceName,
    clipContextMenu, setClipContextMenu,
    pendingDestructive, setPendingDestructive,
    crossTrackTargetId, setCrossTrackTargetId,
    trackHeights, collapsedTrackRows,
    clipboard, setClipboard,
    transitionClipboard, setTransitionClipboard,
    selectedTransition, setSelectedTransition,
    selectedGap, setSelectedGap,
    pasteAttributesOpen, setPasteAttributesOpen,
    pasteAttributeSelection, setPasteAttributeSelection,
    clips, combatMarkers, eventsPending, eventClips, selectedClip, selectedTrack,
    selectedTransitionTrack, selectedCutTransition, selectedGapTrack,
    targetTrackIdSet, syncLockedTrackIdSet, targetedTracks,
    selectionState, allTimelineClips, outOfSyncFramesByClipId,
    canCreateNestedSequence, selectedNestedMedia,
    playheadSeconds, editPlayheadSeconds, seekIntoClip,
    snapPoints, playheadSnapTimes, activeSnapPoints,
    renderedTracks, nonStoryTrackIds,
    changeProjection, selectedChange, displayedChanges, changeByClipId, ghostChanges, rippleChange, reviewChangeCount,
    updateTrackHeight, toggleTrackCollapse, toggleDisplaySetting,
    clearAllToolPreviews, selectAdjacentChange,
    canRazorTool, canRippleTool, canSlipTool, canRollTool, canRateTool, canSlideTool,
  };
}
