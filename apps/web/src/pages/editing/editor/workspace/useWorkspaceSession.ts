import { t } from '@lingui/core/macro';
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type Dispatch, type RefObject, type SetStateAction } from 'react';
import type { NavigateFunction } from 'react-router-dom';

import type { TimelineTimeDisplayMode } from '../../../../design/timeline';
import type { ProjectWorkspacePanel } from '../../../../domain/editing/projectWorkspaceLayout';
import type { ProjectWorkspaceDockHandle } from '../../../../domain/editing/ProjectWorkspaceDock';
import {
  openSequenceTab,
  readSequenceTabs,
  retainAvailableSequenceTabs,
  writeSequenceTabs,
} from '../../../../domain/editing/sequenceTabs';
import type { SourceMediaFitMode } from '../../../../domain/editing/sourceMediaEditing';
import type { TimelineRollingPreview, TimelineSlidePreview } from '../../../../domain/editing/timelineInteraction';
import {
  readTimelineWorkspaceSession,
  writeTimelineWorkspaceSession,
} from '../../../../domain/editing/timelineWorkspaceSession';
import type { Project, TimelineClip } from '../../../../shared/desktop/dto';
import {
  expandClipSelection,
  isWorkspaceTextEditingTarget,
  type ExternalConfirmation,
  type MatchedSourceFrame,
  type MediaTargetTrackIds,
  type PendingFitEdit,
  type TrimPlaybackRange,
} from './workspaceHelpers';

export interface WorkspaceShortcutState {
  readonly readOnly: boolean;
  readonly canUndo: boolean;
  readonly canRedo: boolean;
  readonly canDelete: boolean;
  readonly togglePlayback: () => void;
  readonly toggleSnap: () => void;
  readonly splitAtPlayhead: (allTracks?: boolean) => void;
  readonly deleteSelected: () => void;
  readonly undo: () => void;
  readonly redo: () => void;
}

export function useWorkspaceSession({
  projectId,
  canonicalId,
  explicitAgentSessionId,
  agentSessionId,
  setAgentSessionClearedEpoch,
  loadedProject,
  availableProjects,
  workspaceDock,
  shortcutStateRef,
  navigate,
  createProject,
}: {
  readonly projectId: string;
  readonly canonicalId: string | null;
  readonly explicitAgentSessionId: string | null;
  readonly agentSessionId: string | null;
  readonly setAgentSessionClearedEpoch: Dispatch<SetStateAction<number>>;
  readonly loadedProject: Project | undefined;
  readonly availableProjects: readonly Project[] | undefined;
  readonly workspaceDock: RefObject<ProjectWorkspaceDockHandle | null>;
  readonly shortcutStateRef: RefObject<WorkspaceShortcutState>;
  readonly navigate: NavigateFunction;
  readonly createProject: {
    readonly isIdle: boolean;
    readonly mutate: (
      input: {
        readonly name: string;
        readonly width: number;
        readonly height: number;
        readonly fps: number;
        readonly source_demo_ids: string[];
      },
      options?: { readonly onSuccess?: (created: Project) => void },
    ) => void;
    readonly reset: () => void;
  };
}) {
  const [taskDetailsOpen, setTaskDetailsOpen] = useState(false);
  const newProjectRequested = useRef(false);
  const [agentDraft, setAgentDraft] = useState('');
  const [selectedClipIds, setSelectedClipIds] = useState<readonly string[]>([]);
  const [sequenceTabIds, setSequenceTabIds] = useState<readonly string[]>(() => readSequenceTabs(globalThis.localStorage));
  const selectedClipId = selectedClipIds[selectedClipIds.length - 1] ?? null;
  const initializedSelectionProjectId = useRef<string | null>(null);
  const initializedTargetProjectId = useRef<string | null>(null);
  const initializedSyncLockProjectId = useRef<string | null>(null);
  const knownSyncLockTrackIds = useRef<ReadonlySet<string>>(new Set());
  const [targetTrackId, setTargetTrackId] = useState<string | null>(null);
  const [targetTrackIds, setTargetTrackIds] = useState<ReadonlySet<string>>(() => new Set());
  const targetTrackIdList = useMemo(() => [...targetTrackIds], [targetTrackIds]);
  const [syncLockedTrackIds, setSyncLockedTrackIds] = useState<ReadonlySet<string>>(() => new Set());
  const syncLockedTrackIdList = useMemo(() => [...syncLockedTrackIds], [syncLockedTrackIds]);
  const [mediaTargetTrackIds, setMediaTargetTrackIds] = useState<MediaTargetTrackIds>({ video: null, audio: null });
  const [linkedSelectionEnabled, setLinkedSelectionEnabled] = useState(true);
  const [timelineTimeSeconds, setTimelineTimeSeconds] = useState(0);
  const [seekRevision, setSeekRevision] = useState(0);
  const [rangeInSeconds, setRangeInSeconds] = useState<number | null>(null);
  const [rangeOutSeconds, setRangeOutSeconds] = useState<number | null>(null);
  const [playing, setPlaying] = useState(false);
  const [playbackRate, setPlaybackRate] = useState(1);
  const [timeDisplayMode, setTimeDisplayMode] = useState<TimelineTimeDisplayMode>('timecode');
  const [loopPlaybackEnabled, setLoopPlaybackEnabled] = useState(false);
  const [snapEnabled, setSnapEnabled] = useState(true);
  const [timelineSessionReadyProjectId, setTimelineSessionReadyProjectId] = useState<string | null>(null);
  const [timelinePreviewClips, setTimelinePreviewClips] = useState<readonly TimelineClip[]>([]);
  const [timelineRollingPreview, setTimelineRollingPreview] = useState<TimelineRollingPreview | null>(null);
  const [timelineSlidePreview, setTimelineSlidePreview] = useState<TimelineSlidePreview | null>(null);
  const [trimPlaybackRange, setTrimPlaybackRange] = useState<TrimPlaybackRange | null>(null);
  const [sourceActive, setSourceActive] = useState(false);
  const handlePanelVisibilityChange = useCallback((visible: ReadonlySet<ProjectWorkspacePanel>) => {
    setSourceActive(visible.has('source'));
  }, []);
  const [mediaPanelEpoch, setMediaPanelEpoch] = useState(0);
  const [matchedSourceFrame, setMatchedSourceFrame] = useState<MatchedSourceFrame | null>(null);
  const [externalConfirm, setExternalConfirm] = useState<ExternalConfirmation | null>(null);
  const [renameDialogOpen, setRenameDialogOpen] = useState(false);
  const [renameDraft, setRenameDraft] = useState('');
  const [deleteDialogOpen, setDeleteDialogOpen] = useState(false);
  const [dismissedQueryErrorKey, setDismissedQueryErrorKey] = useState<string | null>(null);
  const [pendingFitEdit, setPendingFitEdit] = useState<PendingFitEdit | null>(null);
  const [sourceFitMode, setSourceFitMode] = useState<SourceMediaFitMode>('fit_to_fill');
  const loadedProjectId = loadedProject?.id;

  useEffect(() => {
    if (loadedProjectId !== undefined && explicitAgentSessionId !== null) {
      workspaceDock.current?.showPanel('agent');
    }
  }, [explicitAgentSessionId, loadedProjectId, workspaceDock]);

  const persistedAgentSessionRef = useRef<{ readonly projectId: string; readonly sessionId: string } | null>(null);

  useEffect(() => {
    if (canonicalId === null) return;
    // oxlint-disable-next-line react/set-state-in-effect -- opens the routed Project as a sequence tab and persists the tab list
    setSequenceTabIds((current) => {
      const next = openSequenceTab(current, canonicalId);
      writeSequenceTabs(globalThis.localStorage, next);
      return next;
    });
  }, [canonicalId]);

  useEffect(() => {
    if (availableProjects === undefined) return;
    const availableProjectIds = new Set(availableProjects.map((item) => item.id));
    if (canonicalId !== null) availableProjectIds.add(canonicalId);
    // oxlint-disable-next-line react/set-state-in-effect -- prunes sequence tabs whose Project no longer exists
    setSequenceTabIds((current) => {
      const next = retainAvailableSequenceTabs(current, availableProjectIds);
      if (next.length === current.length && next.every((item, index) => item === current[index])) {
        return current;
      }
      writeSequenceTabs(globalThis.localStorage, next);
      return next;
    });
  }, [canonicalId, availableProjects]);

  const createNewProject = useCallback(() => {
    createProject.mutate(
      { name: t`新作品`, width: 1920, height: 1080, fps: 60, source_demo_ids: [] },
      { onSuccess: (created) => void navigate(`/projects/${encodeURIComponent(created.id)}`, { replace: true }) },
    );
  // oxlint-disable-next-line react-hooks/exhaustive-deps -- TanStack Query keeps `mutate` stable; the mutation object changes every render
  }, [createProject.mutate, navigate]);

  useEffect(() => {
    if (projectId !== 'new') {
      newProjectRequested.current = false;
      if (!createProject.isIdle) createProject.reset();
      return;
    }
    // A failed request stays on its recovery screen until the user retries.
    if (newProjectRequested.current) return;
    let cancelled = false;
    queueMicrotask(() => {
      if (cancelled) return;
      newProjectRequested.current = true;
      createNewProject();
    });
    return () => { cancelled = true; };
  // oxlint-disable-next-line react-hooks/exhaustive-deps -- TanStack Query keeps `reset` stable; the mutation object changes every render
  }, [createProject.isIdle, createProject.reset, createNewProject, projectId]);

  useLayoutEffect(() => {
    if (loadedProject === undefined || timelineSessionReadyProjectId === loadedProject.id) return;
    const session = readTimelineWorkspaceSession(loadedProject.id, globalThis.localStorage);
    if (session !== null) {
      const allClipIds = new Set(loadedProject.document.tracks.flatMap((track) => track.clips.map((clip) => clip.id)));
      const editableTrackIds = new Set(loadedProject.document.tracks.filter((track) => !track.locked).map((track) => track.id));
      const allTrackIds = new Set(loadedProject.document.tracks.map((track) => track.id));
      const targets = session.targetTrackIds.filter((trackId) => editableTrackIds.has(trackId));
      const targetTracks = targets.map((trackId) => loadedProject.document.tracks.find((track) => track.id === trackId)!);
      // oxlint-disable-next-line react/set-state-in-effect -- restores the saved workspace session once the Project loads
      setLinkedSelectionEnabled(session.linkedSelectionEnabled);
      setSelectedClipIds(session.selectedClipIds.filter((clipId) => allClipIds.has(clipId)));
      setTargetTrackIds(new Set(targets));
      setTargetTrackId(targets.at(-1) ?? null);
      const reversedTargetTracks = targetTracks.toReversed();
      setMediaTargetTrackIds({
        video: reversedTargetTracks.find((track) => track.kind === 'video')?.id ?? null,
        audio: reversedTargetTracks.find((track) => track.kind === 'audio')?.id ?? null,
      });
      setSyncLockedTrackIds(new Set(session.syncLockedTrackIds.filter((trackId) => allTrackIds.has(trackId))));
      setTimelineTimeSeconds(Math.min(loadedProject.document.duration_seconds, session.timelineTimeSeconds));
      setRangeInSeconds(session.rangeInSeconds === null ? null : Math.min(loadedProject.document.duration_seconds, session.rangeInSeconds));
      setRangeOutSeconds(session.rangeOutSeconds === null ? null : Math.min(loadedProject.document.duration_seconds, session.rangeOutSeconds));
      setLoopPlaybackEnabled(session.loopPlaybackEnabled);
      initializedSelectionProjectId.current = loadedProject.id;
      initializedTargetProjectId.current = loadedProject.id;
      initializedSyncLockProjectId.current = loadedProject.id;
      knownSyncLockTrackIds.current = allTrackIds;
    }
    setTimelineSessionReadyProjectId(loadedProject.id);
  }, [loadedProject, timelineSessionReadyProjectId]);

  useEffect(() => {
    if (loadedProject === undefined || timelineSessionReadyProjectId !== loadedProject.id) return undefined;
    const persist = () => writeTimelineWorkspaceSession(
      loadedProject.id,
      globalThis.localStorage,
      {
        agentSessionId,
        selectedClipIds,
        targetTrackIds: [...targetTrackIds],
        syncLockedTrackIds: [...syncLockedTrackIds],
        linkedSelectionEnabled,
        timelineTimeSeconds,
        rangeInSeconds,
        rangeOutSeconds,
        loopPlaybackEnabled,
      },
    );
    // A conversation reference must survive leaving immediately after opening
    // or creating it; playhead and other frequent view changes remain debounced.
    if (agentSessionId !== null && (persistedAgentSessionRef.current?.projectId !== loadedProject.id
      || persistedAgentSessionRef.current.sessionId !== agentSessionId)) {
      persist();
      persistedAgentSessionRef.current = { projectId: loadedProject.id, sessionId: agentSessionId };
    }
    const timer = globalThis.setTimeout(persist, 250);
    return () => globalThis.clearTimeout(timer);
  }, [
    agentSessionId,
    linkedSelectionEnabled,
    loopPlaybackEnabled,
    loadedProject,
    rangeInSeconds,
    rangeOutSeconds,
    selectedClipIds,
    syncLockedTrackIds,
    targetTrackIds,
    timelineSessionReadyProjectId,
    timelineTimeSeconds,
  ]);

  useEffect(() => {
    if (loadedProject === undefined) return;
    const allIds = new Set(loadedProject.document.tracks.flatMap((track) => track.clips.map((clip) => clip.id)));
    const firstClip = loadedProject.document.tracks
      .find((track) => track.id === loadedProject.document.story_track_id)
      ?.clips[0];
    setSelectedClipIds((currentSelection) => {
      if (initializedSelectionProjectId.current !== loadedProject.id) {
        initializedSelectionProjectId.current = loadedProject.id;
        return firstClip === undefined
          ? []
          : expandClipSelection(loadedProject, [firstClip.id], linkedSelectionEnabled);
      }
      const next = currentSelection.filter((clipId) => allIds.has(clipId));
      return next.length === currentSelection.length ? currentSelection : next;
    });
  }, [linkedSelectionEnabled, loadedProject]);

  useEffect(() => {
    if (!linkedSelectionEnabled || loadedProject === undefined) return;
    // oxlint-disable-next-line react/set-state-in-effect -- expands the selection to linked clips when linking is on or the document changes
    setSelectedClipIds((currentSelection) => expandClipSelection(loadedProject, currentSelection, true));
  }, [linkedSelectionEnabled, loadedProject]);

  useEffect(() => {
    if (loadedProject === undefined) return;
    if (initializedTargetProjectId.current !== loadedProject.id) {
      initializedTargetProjectId.current = loadedProject.id;
      const story = loadedProject.document.tracks.find((track) => track.id === loadedProject.document.story_track_id);
      const audio = loadedProject.document.tracks.find((track) => track.kind === 'audio' && !track.locked);
      setTargetTrackId(story?.locked === false ? story.id : null);
      setTargetTrackIds(new Set(story?.locked === false ? [story.id] : []));
      setMediaTargetTrackIds({
        video: story?.locked === false ? story.id : null,
        audio: audio?.id ?? null,
      });
      return;
    }
    if (targetTrackId === null) return;
    const target = loadedProject.document.tracks.find((track) => track.id === targetTrackId);
    // oxlint-disable-next-line react/set-state-in-effect -- drops target tracks that were removed or locked
    if (target === undefined || target.locked) setTargetTrackId(null);
    setTargetTrackIds((currentTargets) => {
      const next = new Set([...currentTargets].filter((trackId) => (
        loadedProject.document.tracks.some((track) => track.id === trackId && !track.locked)
      )));
      return next.size === currentTargets.size && [...next].every((trackId) => currentTargets.has(trackId))
        ? currentTargets
        : next;
    });
    setMediaTargetTrackIds((targets) => {
      const video = loadedProject.document.tracks.find((track) => track.id === targets.video && track.kind === 'video' && !track.locked)
        ?? loadedProject.document.tracks.find((track) => track.id === loadedProject.document.story_track_id && !track.locked)
        ?? null;
      const audio = loadedProject.document.tracks.find((track) => track.id === targets.audio && track.kind === 'audio' && !track.locked)
        ?? loadedProject.document.tracks.find((track) => track.kind === 'audio' && !track.locked)
        ?? null;
      if (video?.id === targets.video && audio?.id === targets.audio) return targets;
      return { video: video?.id ?? null, audio: audio?.id ?? null };
    });
  }, [loadedProject, targetTrackId]);

  useLayoutEffect(() => {
    if (loadedProject === undefined) return;
    const trackIds = new Set(loadedProject.document.tracks.map((track) => track.id));
    if (initializedSyncLockProjectId.current !== loadedProject.id) {
      initializedSyncLockProjectId.current = loadedProject.id;
      knownSyncLockTrackIds.current = trackIds;
      setSyncLockedTrackIds(trackIds);
      return;
    }
    const previousTrackIds = knownSyncLockTrackIds.current;
    knownSyncLockTrackIds.current = trackIds;
    setSyncLockedTrackIds((currentIds) => {
      const next = new Set([...currentIds].filter((trackId) => trackIds.has(trackId)));
      for (const trackId of trackIds) {
        if (!previousTrackIds.has(trackId)) next.add(trackId);
      }
      return next.size === currentIds.size && [...next].every((trackId) => currentIds.has(trackId))
        ? currentIds
        : next;
    });
  }, [loadedProject]);

  useEffect(() => {
    const duration = loadedProject?.document.duration_seconds;
    if (duration === undefined) return;
    // oxlint-disable-next-line react/set-state-in-effect -- clamps the playhead to the document's new duration
    setTimelineTimeSeconds((time) => Math.min(duration, Math.max(0, time)));
  }, [loadedProject?.document.duration_seconds]);

  useEffect(() => {
    // oxlint-disable-next-line react/set-state-in-effect -- drops gesture previews once a new revision or trim range arrives
    setTimelinePreviewClips([]);
    if (trimPlaybackRange === null) setTimelineRollingPreview(null);
    setTimelineSlidePreview(null);
  }, [loadedProject?.revision, trimPlaybackRange]);

  useEffect(() => {
    const handleGlobalKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented) return;
      if (isWorkspaceTextEditingTarget(event.target)) return;
      if (globalThis.document.querySelector('[data-overlay="dialog-backdrop"], [data-overlay="drawer"]') !== null) return;
      const state = shortcutStateRef.current;
      if (event.key === ' ' && !event.ctrlKey && !event.metaKey && !event.altKey) {
        if (event.target instanceof HTMLButtonElement || event.target instanceof HTMLAnchorElement) return;
        event.preventDefault();
        state.togglePlayback();
        return;
      }
      if (event.key.toLowerCase() === 's' && !event.ctrlKey && !event.metaKey && !event.altKey && !event.shiftKey) {
        event.preventDefault();
        state.toggleSnap();
        return;
      }
      if (event.key.toLowerCase() === 'k' && (event.ctrlKey || event.metaKey) && !event.altKey && !state.readOnly) {
        event.preventDefault();
        state.splitAtPlayhead(event.shiftKey);
        return;
      }
      if ((event.key === 'Delete' || event.key === 'Backspace') && !event.ctrlKey && !event.metaKey && !event.altKey && !state.readOnly && state.canDelete) {
        event.preventDefault();
        state.deleteSelected();
        return;
      }
      if (event.key.toLowerCase() === 'z' && (event.ctrlKey || event.metaKey) && !event.altKey && !state.readOnly) {
        if (event.shiftKey) {
          if (!state.canRedo) return;
          event.preventDefault();
          state.redo();
        } else {
          if (!state.canUndo) return;
          event.preventDefault();
          state.undo();
        }
      }
    };
    globalThis.addEventListener('keydown', handleGlobalKeyDown);
    return () => globalThis.removeEventListener('keydown', handleGlobalKeyDown);
  }, [shortcutStateRef]);

  return {
    taskDetailsOpen, setTaskDetailsOpen,
    agentDraft, setAgentDraft,
    selectedClipIds, setSelectedClipIds, selectedClipId,
    sequenceTabIds, setSequenceTabIds,
    targetTrackId, setTargetTrackId,
    targetTrackIds, setTargetTrackIds, targetTrackIdList,
    syncLockedTrackIds, setSyncLockedTrackIds, syncLockedTrackIdList,
    mediaTargetTrackIds, setMediaTargetTrackIds,
    linkedSelectionEnabled, setLinkedSelectionEnabled,
    timelineTimeSeconds, setTimelineTimeSeconds,
    seekRevision, setSeekRevision,
    rangeInSeconds, setRangeInSeconds,
    rangeOutSeconds, setRangeOutSeconds,
    playing, setPlaying,
    playbackRate, setPlaybackRate,
    timeDisplayMode, setTimeDisplayMode,
    loopPlaybackEnabled, setLoopPlaybackEnabled,
    snapEnabled, setSnapEnabled,
    timelinePreviewClips, setTimelinePreviewClips,
    timelineRollingPreview, setTimelineRollingPreview,
    timelineSlidePreview, setTimelineSlidePreview,
    trimPlaybackRange, setTrimPlaybackRange,
    sourceActive, handlePanelVisibilityChange,
    mediaPanelEpoch, setMediaPanelEpoch,
    matchedSourceFrame, setMatchedSourceFrame,
    externalConfirm, setExternalConfirm,
    renameDialogOpen, setRenameDialogOpen,
    renameDraft, setRenameDraft,
    deleteDialogOpen, setDeleteDialogOpen,
    dismissedQueryErrorKey, setDismissedQueryErrorKey,
    setAgentSessionClearedEpoch,
    pendingFitEdit, setPendingFitEdit,
    sourceFitMode, setSourceFitMode,
    agentSessionId,
    persistedAgentSessionRef,
    createNewProject,
  };
}

export type WorkspaceSession = ReturnType<typeof useWorkspaceSession>;
