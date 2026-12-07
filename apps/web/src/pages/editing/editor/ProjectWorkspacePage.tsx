import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import {
  CheckCircle2,
  ChevronLeft,
  CircleAlert,
  Download,
  MoreHorizontal,
  LoaderCircle,
  Sparkles,
  Star,
  Video,
  X,
} from 'lucide-react';
import { lazy, memo, Suspense, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { useNavigate, useParams, useSearchParams } from 'react-router-dom';

import {
  useApplyProjectPatch,
  useCreateProject,
  useDeleteProject,
  useProjects,
  useNestedSequenceMedia,
  useCreateNestedSequence,
  useRefreshNestedSequence,
  useCreateMulticam,
  useSwitchMulticamAngle,
  useExportProject,
  useProjectRenderPreviews,
  useRenderProjectPreview,
  useClearProjectRenderPreviews,
  useProject,
  useProjectChangeGroups,
  useProjectDeliveryGate,
  useProjectEditLease,
  useRevertProjectChangeGroup,
  useStartProjectRecording,
} from '../../../data/projects';
import { useDemo } from '../../../data/demos';
import { useAgentStatus } from '../../../data/config';
import { dataErrorMessage } from '../../../data/errors';
import { activityIsActive, useCancelTask, useTask, useTaskFeed } from '../../../data/tasks';
import { ProjectExecutionCard } from '../../../domain/editing/ProjectExecutionCard';
import { ClipCameraInspection } from '../../../domain/editing/ClipCameraInspection';
import { useMapRadarOverview, useMatchReplay } from '../../../data/match';
import { useNativeShell } from '../../../data/nativeShell';
import {
  useDeleteMediaAsset,
  useImportMediaAsset,
  useGenerateMediaProxy,
  useCleanupMediaProxies,
  useMediaAssets,
  useReplaceMediaAssetMarkers,
  useRelinkMediaAsset,
} from '../../../data/mediaAssets';
import {
  useAgentChatStream,
  useAgentSession,
  useAppendAgentSessionEntry,
  useCreateAgentSession,
} from '../../../data/sessions';
import { Empty, Skeleton } from '../../../design/data';
import { Alert, Dialog, Drawer, toast } from '../../../design/feedback';
import { OverflowMenu, Page, Toolbar } from '../../../design/layout';
import { Button, Input, NativeSelect, Surface, cn } from '../../../design/primitives';
import { formatMillisecondTimecode } from '../../../design/timeline/timeScale';
import type { TimelineTimeDisplayMode } from '../../../design/timeline';
import { ClipInspector } from '../../../domain/editing/ClipInspector';
import { pendingDeliveryGroup } from '../../../domain/editing/projectAgentReview';
import { AudioTrackMixer } from '../../../domain/editing/AudioTrackMixer';
import {
  ProjectMediaWorkspace,
  type ProjectMediaWorkspaceProps,
  type ProjectSourcePatch,
  type ProjectSourcePatchTargets,
  type ProjectSourceRange,
} from '../../../domain/editing/ProjectMediaWorkspace';
import { ProjectTimeline } from '../../../domain/editing/ProjectTimeline';
import { ProjectWorkspaceDock, type ProjectWorkspaceDockHandle } from '../../../domain/editing/ProjectWorkspaceDock';
import { TimelineProgramMonitor } from '../../../domain/editing/TimelineProgramMonitor';
import { planAutomateToSequence } from '../../../domain/editing/automateSequence';
import { mediaAssetEditDuration, projectMediaAssetKind } from '../../../domain/editing/mediaDrag';
import { projectHistoryCommands } from '../../../domain/editing/projectHistory';
import type { ProjectWorkspacePanel } from '../../../domain/editing/projectWorkspaceLayout';
import { ProjectWorkspaceLayoutMenu, ProjectWorkspaceLayoutProvider } from '../../../domain/editing/ProjectWorkspaceManager';
import {
  closeSequenceTab,
  openSequenceTab,
  readSequenceTabs,
  retainAvailableSequenceTabs,
  writeSequenceTabs,
} from '../../../domain/editing/sequenceTabs';
import {
  planSourceMediaEdit,
  replaceTimelineClipSource,
  resolveSourceMediaFit,
  type SourceMediaFitMode,
} from '../../../domain/editing/sourceMediaEditing';
import {
  deleteRippleClips,
  sameTimelineClip,
  trimRippleClip,
  type TimelineCrossTrackMovePlan,
} from '../../../domain/editing/timelineEditing';
import {
  clipDemoTickAtTimelineTime,
  clipSourceTimeAtLocalTime,
  clipLocalTimeAtSourceTime,
  snapTimeToFrame,
  type TimelineRollingPreview,
  type TimelineSlidePreview,
} from '../../../domain/editing/timelineInteraction';
import {
  exportTimelineInterchange,
  importTimelineInterchange,
  interchangeFormatFromPath,
  type TimelineInterchangeFormat,
} from '../../../domain/editing/timelineInterchange';
import { planHumanTrackEdit } from '../../../domain/editing/humanTrackEdit';
import {
  readTimelineWorkspaceSession,
  writeTimelineWorkspaceSession,
} from '../../../domain/editing/timelineWorkspaceSession';
import { MapCanvas, PathLayer, type MapCanvasProjection } from '../../../domain/map';
import type {
  EditorMarker,
  Project,
  ProjectEditOperation,
  ProjectPatchResult,
  ProjectPatchScope,
  RadarTransformResponse,
  AgentToolDecisionKind,
  MediaAsset,
  TimelineClip,
  TimelineTrack,
  ReplayFrameRecord,
} from '../../../shared/desktop/dto';
import type { ActivityItem } from '../../../shared/desktop/viewModels';
import { deliveryDecisionToolCallId } from '../../../shared/desktop/deliveryReview';
import { RouteLink } from '../../shared/navigation/RouteLink';
import { RecordingConfirmDialog } from './RecordingConfirmDialog';
import { PlayerLayer, ReplayBombMarker } from '../../../domain/map/ReplayCanvas';
import { buildPlayerTracks, clampTick, frameIndexAtTick, playerMarkers, sliceReplay, type PlayerMarker } from '../../../domain/map/replayModel';

const AgentPanel = lazy(() => import('../../../domain/editing/ProjectAgentPanel').then((module) => ({ default: module.AgentPanel })));

type EditingLens = 'quick' | 'multitrack';
interface ProjectExportDraft {
  readonly encoder: 'auto' | 'libopenh264';
  readonly quality: number;
  readonly sourceRange: 'sequence' | 'in_out';
}
type ExternalConfirmation =
  | { readonly kind: 'recording'; readonly clipIds: readonly string[] }
  | { readonly kind: 'export'; readonly draft: ProjectExportDraft };

interface TacticalScene {
  readonly sceneKey: string;
  readonly mapName: string;
  readonly radarSrc: string;
  readonly transform: RadarTransformResponse | null | undefined;
  readonly label: string;
  readonly selectedPlayerId: string;
  readonly status: 'ready' | 'empty';
  readonly tracks: ReturnType<typeof buildPlayerTracks>['paths'];
  readonly markers: readonly PlayerMarker[];
  readonly bomb: ReplayFrameRecord['bomb'];
  readonly tick: number;
}

const radarImageReadiness = new Map<string, Promise<void>>();
const StableMapCanvas = memo(MapCanvas);
const TRANSPARENT_MAP_BASEMAP = <span className="block size-full" aria-hidden="true" />;

function preloadRadarImage(src: string): Promise<void> {
  const existing = radarImageReadiness.get(src);
  if (existing !== undefined) return existing;
  const pending = new Promise<void>((resolve, reject) => {
    const image = new Image();
    image.addEventListener('load', () => {
      if (typeof image.decode !== 'function') {
        resolve();
        return;
      }
      void image.decode().then(resolve, resolve);
    });
    image.addEventListener('error', () => reject(new Error('radar image failed to preload')));
    image.src = src;
  });
  radarImageReadiness.set(src, pending);
  return pending;
}

export function ProjectWorkspacePage() {
  const [taskDetailsOpen, setTaskDetailsOpen] = useState(false);
  const { projectId = '' } = useParams<{ projectId: string }>();
  const navigate = useNavigate();
  const [searchParams, setSearchParams] = useSearchParams();
  const create = useCreateProject();
  const deleteProject = useDeleteProject();
  const newProjectRequested = useRef(false);
  const canonicalId = projectId === 'new' ? null : projectId;
  const projects = useProjects();
  const project = useProject(canonicalId);
  const deliveryGate = useProjectDeliveryGate(canonicalId);
  const deliveryStateByClipId = useMemo(() => {
    const gate = deliveryGate.data;
    return new Map(
      gate !== undefined && gate.revision === project.data?.revision
        ? gate.blockers.map((blocker) => [blocker.clip_id, blocker.state] as const)
        : [],
    );
  }, [deliveryGate.data, project.data?.revision]);
  const allClips = useMemo(
    () => project.data?.document.tracks.flatMap((track) => track.clips) ?? [],
    [project.data?.document.tracks],
  );
  const clipById = useMemo(() => new Map(allClips.map((clip) => [clip.id, clip])), [allClips]);
  const groups = useProjectChangeGroups(canonicalId);
  const lease = useProjectEditLease(canonicalId);
  const mediaAssets = useMediaAssets(canonicalId, { enabled: canonicalId !== null });
  const importMedia = useImportMediaAsset();
  const relinkMedia = useRelinkMediaAsset();
  const deleteMedia = useDeleteMediaAsset();
  const replaceAssetMarkers = useReplaceMediaAssetMarkers();
  const generateMediaProxy = useGenerateMediaProxy();
  const cleanupMediaProxies = useCleanupMediaProxies();
  const mediaAssetsById = useMemo(
    () => new Map((mediaAssets.data?.items ?? []).map((asset) => [asset.id, asset] as const)),
    [mediaAssets.data?.items],
  );
  const sourceMarkersByAssetId = useMemo(
    () => new Map([...mediaAssetsById].map(([id, asset]) => [id, asset.markers] as const)),
    [mediaAssetsById],
  );
  const nativeShell = useNativeShell();
  const apply = useApplyProjectPatch();
  const revertChange = useRevertProjectChangeGroup(canonicalId ?? '');
  const startRecording = useStartProjectRecording();
  const exportProject = useExportProject();
  const renderPreviews = useProjectRenderPreviews(canonicalId);
  const renderPreview = useRenderProjectPreview(canonicalId ?? '');
  const clearRenderPreviews = useClearProjectRenderPreviews(canonicalId ?? '');
  const nestedSequenceMedia = useNestedSequenceMedia(canonicalId);
  const createNestedSequence = useCreateNestedSequence(canonicalId ?? '');
  const refreshNestedSequence = useRefreshNestedSequence(canonicalId ?? '');
  const createMulticam = useCreateMulticam(canonicalId ?? '');
  const switchMulticamAngle = useSwitchMulticamAngle(canonicalId ?? '');
  const nestedSequenceMediaByClipId = useMemo(
    () => new Map((nestedSequenceMedia.data ?? []).map((item) => [item.clip_id, item] as const)),
    [nestedSequenceMedia.data],
  );
  const cancelTask = useCancelTask();
  const workspaceDock = useRef<ProjectWorkspaceDockHandle>(null);
  const showSourcePanel = useCallback(() => workspaceDock.current?.showPanel('source'), []);
  const [agentDraft, setAgentDraft] = useState('');
  const lens: EditingLens = 'multitrack';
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
  const [mediaTargetTrackIds, setMediaTargetTrackIds] = useState<Readonly<{
    readonly video: string | null;
    readonly audio: string | null;
  }>>({ video: null, audio: null });
  const [linkedSelectionEnabled, setLinkedSelectionEnabled] = useState(true);
  const [timelineTimeSeconds, setTimelineTimeSeconds] = useState(0);
  const [seekRevision, setSeekRevision] = useState(0);
  const [rangeInSeconds, setRangeInSeconds] = useState<number | null>(null);
  const [rangeOutSeconds, setRangeOutSeconds] = useState<number | null>(null);
  const [playing, setPlaying] = useState(false);
  const [playbackRate, setPlaybackRate] = useState(1);
  const [timeDisplayMode, setTimeDisplayMode] = useState<TimelineTimeDisplayMode>('timecode');
  const [loopPlaybackEnabled, setLoopPlaybackEnabled] = useState(false);
  const [timelineSessionReadyProjectId, setTimelineSessionReadyProjectId] = useState<string | null>(null);
  const [timelinePreviewClips, setTimelinePreviewClips] = useState<readonly TimelineClip[]>([]);
  const [timelineRollingPreview, setTimelineRollingPreview] = useState<TimelineRollingPreview | null>(null);
  const [timelineSlidePreview, setTimelineSlidePreview] = useState<TimelineSlidePreview | null>(null);
  const [trimPlaybackRange, setTrimPlaybackRange] = useState<{ readonly start: number; readonly end: number } | null>(null);
  const [sourceActive, setSourceActive] = useState(false);
  const handlePanelVisibilityChange = useCallback((visible: ReadonlySet<ProjectWorkspacePanel>) => {
    setSourceActive(visible.has('source'));
  }, []);
  const [mediaPanelEpoch, setMediaPanelEpoch] = useState(0);
  const [matchedSourceFrame, setMatchedSourceFrame] = useState<{ readonly clipId: string; readonly sourceTime: number } | null>(null);
  const [externalConfirm, setExternalConfirm] = useState<ExternalConfirmation | null>(null);
  const [renameDialogOpen, setRenameDialogOpen] = useState(false);
  const [renameDraft, setRenameDraft] = useState('');
  const [deleteDialogOpen, setDeleteDialogOpen] = useState(false);
  const [dismissedQueryErrorKey, setDismissedQueryErrorKey] = useState<string | null>(null);
  const [agentSessionClearedEpoch, setAgentSessionClearedEpoch] = useState(0);
  const [pendingFitEdit, setPendingFitEdit] = useState<{
    readonly asset: MediaAsset;
    readonly mode: 'insert' | 'overwrite';
    readonly sourceRange: ProjectSourceRange;
    readonly sourcePatch: ProjectSourcePatch;
  } | null>(null);
  const [sourceFitMode, setSourceFitMode] = useState<SourceMediaFitMode>('fit_to_fill');
  const explicitAgentSessionId = searchParams.get('session');
  const restoredAgentSessionId = useMemo(() => canonicalId === null
    ? null
    : readTimelineWorkspaceSession(canonicalId, globalThis.localStorage)?.agentSessionId ?? null,
  // oxlint-disable-next-line react-hooks/exhaustive-deps -- a changed `?session=` or session reset re-reads the saved session for this Project
  [canonicalId, explicitAgentSessionId, agentSessionClearedEpoch]);
  const agentSessionId = explicitAgentSessionId ?? restoredAgentSessionId;
  const loadedProjectId = project.data?.id;
  useEffect(() => {
    if (loadedProjectId !== undefined && explicitAgentSessionId !== null) {
      workspaceDock.current?.showPanel('agent');
    }
  }, [explicitAgentSessionId, loadedProjectId]);
  const persistedAgentSessionRef = useRef<{ readonly projectId: string; readonly sessionId: string } | null>(null);
  const agentSession = useAgentSession(agentSessionId);
  const createAgentSession = useCreateAgentSession();
  const appendAgentEntry = useAppendAgentSessionEntry();
  const agentChat = useAgentChatStream({
    sessionId: agentSessionId,
  });
  const agentStatus = useAgentStatus();
  const loadedDurationSeconds = project.data?.document.duration_seconds;
  const agentWorkspaceContext = useMemo(() => ({
    projectId: project.data?.id ?? projectId,
    lens,
    selectedClipId,
    selectedClipIds: [...selectedClipIds],
    targetTrackId,
    targetTrackIds: targetTrackIdList,
    playheadSeconds: loadedDurationSeconds === undefined
      ? null
      : Math.min(loadedDurationSeconds, Math.max(0, timelineTimeSeconds)),
    rangeInSeconds,
    rangeOutSeconds,
  }), [project.data?.id, loadedDurationSeconds, projectId, lens,
    selectedClipId, selectedClipIds, targetTrackId, targetTrackIdList,
    timelineTimeSeconds, rangeInSeconds, rangeOutSeconds]);
  const projectTasks = useTaskFeed(
    { ...(canonicalId === null ? {} : { project_id: canonicalId }), page: 1, page_size: 20 },
    { enabled: canonicalId !== null, pollWhileActiveMs: 1_000 },
  );
  const startedRecordingId = startRecording.variables?.projectId === canonicalId ? startRecording.data?.job_id : undefined;
  const startedExportId = exportProject.variables?.projectId === canonicalId ? exportProject.data?.job_id : undefined;
  const recordingTask = useTask('recording', startedRecordingId ?? projectTasks.data?.items.find((item) => item.kind === 'recording')?.job_id ?? null, { pollWhileActiveMs: 1_000 });
  const exportTask = useTask('export', startedExportId ?? projectTasks.data?.items.find((item) => item.kind === 'export')?.job_id ?? null, { pollWhileActiveMs: 1_000 });
  const externalExecutions = useMemo(() => {
    const byId = new Map<string, ActivityItem>();
    for (const item of projectTasks.data?.items ?? []) {
      if (item.kind === 'recording' || item.kind === 'export') byId.set(item.id, item);
    }
    if (recordingTask.data !== undefined) byId.set(recordingTask.data.id, recordingTask.data);
    if (exportTask.data !== undefined) byId.set(exportTask.data.id, exportTask.data);
    return [...byId.values()].toSorted(
      (a, b) => Number(activityIsActive(b)) - Number(activityIsActive(a)) || b.updated_at.localeCompare(a.updated_at),
    );
  }, [exportTask.data, projectTasks.data?.items, recordingTask.data]);
  const agentExternalExecutions = useMemo(() => [recordingTask.data, exportTask.data]
    .filter((item): item is ActivityItem => item !== undefined)
    .toSorted((a, b) => Number(activityIsActive(b)) - Number(activityIsActive(a)) || b.updated_at.localeCompare(a.updated_at)), [exportTask.data, recordingTask.data]);
  const agentInitiatedJobIds = useRef(new Set<string>());
  const reportedExecutionIds = useRef(new Set<string>());
  const refreshedRecordingJobs = useRef(new Set<string>());
  const nestedSequenceStatusKey = (nestedSequenceMedia.data ?? [])
    .map((item) => `${item.clip_id}:${item.current_revision}:${item.status}:${item.preview_job_id ?? ''}`)
    .join('|');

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
    if (projects.data === undefined) return;
    const availableProjectIds = new Set(projects.data.map((item) => item.id));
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
  }, [canonicalId, projects.data]);

  useEffect(() => {
    if (nestedSequenceMedia.data === undefined) return;
    void deliveryGate.refetch();
  // oxlint-disable-next-line react-hooks/exhaustive-deps -- the status key is the trigger; TanStack Query keeps `refetch` stable
  }, [nestedSequenceStatusKey]);

  useEffect(() => {
    const task = recordingTask.data;
    if (task === undefined
      || task.job_id === null
      || !['completed', 'failed', 'cancelled'].includes(task.status)
      || refreshedRecordingJobs.current.has(task.job_id)) {
      return;
    }
    refreshedRecordingJobs.current.add(task.job_id);
    // Recording attaches Takes in a new revision. Refresh the gate after that
    // Head read, replacing any in-flight gate query from the previous revision.
    void Promise.all([
      project.refetch().then(() => deliveryGate.refetch({ cancelRefetch: true })),
      mediaAssets.refetch(),
    ]);
  // oxlint-disable-next-line react-hooks/exhaustive-deps -- TanStack Query keeps each `refetch` stable; the deps name them directly
  }, [deliveryGate.refetch, mediaAssets.refetch, project.refetch, recordingTask.data]);

  useEffect(() => {
    const projectId = project.data?.id;
    if (projectId === undefined || agentSessionId === null || agentChat.streaming) return;
    const next = [recordingTask.data, exportTask.data].find(
      (item): item is ActivityItem => item !== undefined
        && item.job_id !== null
        && agentInitiatedJobIds.current.has(item.job_id)
        && (item.status === 'completed' || item.status === 'failed' || item.status === 'cancelled')
        && !reportedExecutionIds.current.has(item.id),
    );
    if (next === undefined) return;
    reportedExecutionIds.current.add(next.id);
    const outcome = next.status === 'completed'
      ? t`${next.kind === 'recording' ? '录制' : '导出'}任务已完成。请重新读取作品和交付状态，然后继续。`
      : t`${next.kind === 'recording' ? '录制' : '导出'}任务${next.status === 'cancelled' ? '已取消' : '失败'}：${next.error ?? '未提供错误详情'}。请说明影响和下一步。`;
    void agentChat.send({
      sessionId: agentSessionId,
      projectId,
      message: outcome,
      workspaceContext: agentWorkspaceContext,
    }).catch(() => reportedExecutionIds.current.delete(next.id));
  }, [agentChat, agentSessionId, agentWorkspaceContext, exportTask.data, project.data?.id, recordingTask.data]);

  const createNewProject = useCallback(() => {
    create.mutate(
      { name: t`新作品`, width: 1920, height: 1080, fps: 60, source_demo_ids: [] },
      { onSuccess: (created) => void navigate(`/projects/${encodeURIComponent(created.id)}`, { replace: true }) },
    );
  // oxlint-disable-next-line react-hooks/exhaustive-deps -- TanStack Query keeps `mutate` stable; the mutation object changes every render
  }, [create.mutate, navigate]);

  useEffect(() => {
    if (projectId !== 'new') {
      newProjectRequested.current = false;
      if (!create.isIdle) create.reset();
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
  }, [create.isIdle, create.reset, createNewProject, projectId]);

  useLayoutEffect(() => {
    const loaded = project.data;
    if (loaded === undefined || timelineSessionReadyProjectId === loaded.id) return;
    const session = readTimelineWorkspaceSession(loaded.id, globalThis.localStorage);
    if (session !== null) {
      const allClipIds = new Set(loaded.document.tracks.flatMap((track) => track.clips.map((clip) => clip.id)));
      const editableTrackIds = new Set(loaded.document.tracks.filter((track) => !track.locked).map((track) => track.id));
      const allTrackIds = new Set(loaded.document.tracks.map((track) => track.id));
      const targets = session.targetTrackIds.filter((trackId) => editableTrackIds.has(trackId));
      const targetTracks = targets.map((trackId) => loaded.document.tracks.find((track) => track.id === trackId)!);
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
      setTimelineTimeSeconds(Math.min(loaded.document.duration_seconds, session.timelineTimeSeconds));
      setRangeInSeconds(session.rangeInSeconds === null ? null : Math.min(loaded.document.duration_seconds, session.rangeInSeconds));
      setRangeOutSeconds(session.rangeOutSeconds === null ? null : Math.min(loaded.document.duration_seconds, session.rangeOutSeconds));
      setLoopPlaybackEnabled(session.loopPlaybackEnabled);
      initializedSelectionProjectId.current = loaded.id;
      initializedTargetProjectId.current = loaded.id;
      initializedSyncLockProjectId.current = loaded.id;
      knownSyncLockTrackIds.current = allTrackIds;
    }
    setTimelineSessionReadyProjectId(loaded.id);
  }, [project.data, timelineSessionReadyProjectId]);

  useEffect(() => {
    const loaded = project.data;
    if (loaded === undefined || timelineSessionReadyProjectId !== loaded.id) return undefined;
    const persist = () => writeTimelineWorkspaceSession(
      loaded.id,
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
    if (agentSessionId !== null && (persistedAgentSessionRef.current?.projectId !== loaded.id
      || persistedAgentSessionRef.current.sessionId !== agentSessionId)) {
      persist();
      persistedAgentSessionRef.current = { projectId: loaded.id, sessionId: agentSessionId };
    }
    const timer = globalThis.setTimeout(persist, 250);
    return () => globalThis.clearTimeout(timer);
  }, [
    agentSessionId,
    linkedSelectionEnabled,
    loopPlaybackEnabled,
    project.data,
    rangeInSeconds,
    rangeOutSeconds,
    selectedClipIds,
    syncLockedTrackIds,
    targetTrackIds,
    timelineSessionReadyProjectId,
    timelineTimeSeconds,
  ]);

  useEffect(() => {
    const loaded = project.data;
    if (loaded === undefined) return;
    const allIds = new Set(loaded.document.tracks.flatMap((track) => track.clips.map((clip) => clip.id)));
    const firstClip = loaded.document.tracks
      .find((track) => track.id === loaded.document.story_track_id)
      ?.clips[0];
    setSelectedClipIds((currentSelection) => {
      if (initializedSelectionProjectId.current !== loaded.id) {
        initializedSelectionProjectId.current = loaded.id;
        return firstClip === undefined
          ? []
          : expandClipSelection(loaded, [firstClip.id], linkedSelectionEnabled);
      }
      const next = currentSelection.filter((clipId) => allIds.has(clipId));
      return next.length === currentSelection.length ? currentSelection : next;
    });
  }, [linkedSelectionEnabled, project.data]);

  useEffect(() => {
    if (!linkedSelectionEnabled || project.data === undefined) return;
    // oxlint-disable-next-line react/set-state-in-effect -- expands the selection to linked clips when linking is on or the document changes
    setSelectedClipIds((currentSelection) => expandClipSelection(project.data, currentSelection, true));
  }, [linkedSelectionEnabled, project.data]);

  useEffect(() => {
    const loaded = project.data;
    if (loaded === undefined) return;
    if (initializedTargetProjectId.current !== loaded.id) {
      initializedTargetProjectId.current = loaded.id;
      const story = loaded.document.tracks.find((track) => track.id === loaded.document.story_track_id);
      const audio = loaded.document.tracks.find((track) => track.kind === 'audio' && !track.locked);
      setTargetTrackId(story?.locked === false ? story.id : null);
      setTargetTrackIds(new Set(story?.locked === false ? [story.id] : []));
      setMediaTargetTrackIds({
        video: story?.locked === false ? story.id : null,
        audio: audio?.id ?? null,
      });
      return;
    }
    if (targetTrackId === null) return;
    const target = loaded.document.tracks.find((track) => track.id === targetTrackId);
    // oxlint-disable-next-line react/set-state-in-effect -- drops target tracks that were removed or locked
    if (target === undefined || target.locked) setTargetTrackId(null);
    setTargetTrackIds((currentTargets) => {
      const next = new Set([...currentTargets].filter((trackId) => (
        loaded.document.tracks.some((track) => track.id === trackId && !track.locked)
      )));
      return next.size === currentTargets.size && [...next].every((trackId) => currentTargets.has(trackId))
        ? currentTargets
        : next;
    });
    setMediaTargetTrackIds((targets) => {
      const video = loaded.document.tracks.find((track) => track.id === targets.video && track.kind === 'video' && !track.locked)
        ?? loaded.document.tracks.find((track) => track.id === loaded.document.story_track_id && !track.locked)
        ?? null;
      const audio = loaded.document.tracks.find((track) => track.id === targets.audio && track.kind === 'audio' && !track.locked)
        ?? loaded.document.tracks.find((track) => track.kind === 'audio' && !track.locked)
        ?? null;
      if (video?.id === targets.video && audio?.id === targets.audio) return targets;
      return { video: video?.id ?? null, audio: audio?.id ?? null };
    });
  }, [project.data, targetTrackId]);

  useLayoutEffect(() => {
    const loaded = project.data;
    if (loaded === undefined) return;
    const trackIds = new Set(loaded.document.tracks.map((track) => track.id));
    if (initializedSyncLockProjectId.current !== loaded.id) {
      initializedSyncLockProjectId.current = loaded.id;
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
  }, [project.data]);

  useEffect(() => {
    const duration = project.data?.document.duration_seconds;
    if (duration === undefined) return;
    // oxlint-disable-next-line react/set-state-in-effect -- clamps the playhead to the document's new duration
    setTimelineTimeSeconds((time) => Math.min(duration, Math.max(0, time)));
  }, [project.data?.document.duration_seconds]);

  useEffect(() => {
    // oxlint-disable-next-line react/set-state-in-effect -- drops gesture previews once a new revision or trim range arrives
    setTimelinePreviewClips([]);
    if (trimPlaybackRange === null) setTimelineRollingPreview(null);
    setTimelineSlidePreview(null);
  }, [project.data?.revision, trimPlaybackRange]);

  const shortcutStateRef = useRef<{
    readonly readOnly: boolean;
    readonly canUndo: boolean;
    readonly canRedo: boolean;
    readonly togglePlayback: () => void;
    readonly undo: () => void;
    readonly redo: () => void;
  }>({
    readOnly: true,
    canUndo: false,
    canRedo: false,
    togglePlayback: () => undefined,
    undo: () => undefined,
    redo: () => undefined,
  });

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
  }, []);

  if (projectId === 'new' && create.isError) {
    return (
      <Page toolbar={<Toolbar title={<Trans>作品工作区</Trans>} />}>
        <div className="p-6">
          <Empty
            headingLevel={2}
            variant="error"
            title={<Trans>没有创建作品</Trans>}
            description={dataErrorMessage(create.error)}
            actions={(
              <>
                <Button variant="primary" onClick={createNewProject}><Trans>重试</Trans></Button>
                <RouteLink to="/projects"><Trans>返回作品列表</Trans></RouteLink>
              </>
            )}
          />
        </div>
      </Page>
    );
  }
  if (projectId === 'new' || project.isPending) {
    const stageCaption = projectId === 'new' ? <Trans>正在创建作品…</Trans> : <Trans>正在加载作品…</Trans>;
    return (
      <Page className="review-workbench" scroll={false} toolbar={<Toolbar title={<Trans>作品工作区</Trans>} />}>
        <div
          className="flex min-h-0 flex-1 flex-col overflow-hidden bg-surface-chrome"
          role="status"
          aria-busy="true"
          data-project-workspace-skeleton
        >
          <div className="flex h-[var(--h-panel-head)] flex-none items-center justify-between gap-3 border-b border-divider bg-bg px-3" aria-hidden="true">
            <div className="flex items-center gap-2">
              <Skeleton width="6rem" className="h-4" />
              <Skeleton width="4rem" className="h-3" />
            </div>
            <div className="flex items-center gap-2">
              <Skeleton width="4.5rem" className="h-[var(--h-ctl-sm)] rounded-md" />
              <Skeleton width="4.5rem" className="h-[var(--h-ctl-sm)] rounded-md" />
            </div>
          </div>

          <div className="grid min-h-0 flex-1 grid-rows-[minmax(0,3fr)_minmax(0,2fr)] gap-1 bg-divider p-1">
            {/* Upper 60%: balanced 3-column NLE top row (Media | Monitor | Inspector) */}
            <div className="grid min-h-0 grid-cols-1 gap-1 md:grid-cols-[minmax(13rem,0.24fr)_minmax(0,0.52fr)_minmax(13rem,0.24fr)]">
              <div className="hidden min-h-0 flex-col overflow-hidden rounded-sm border border-divider bg-bg md:flex" aria-hidden="true">
                <div className="flex h-[var(--h-panel-head)] flex-none items-center gap-2 border-b border-divider bg-surface-chrome px-3">
                  <Skeleton width="4.5rem" className="h-3" />
                </div>
                <div className="flex flex-none flex-col gap-2 border-b border-divider px-3 py-2">
                  <div className="flex items-center gap-2">
                    <Skeleton width="4.5rem" className="h-[var(--h-ctl-sm)] rounded-md" />
                    <Skeleton width="3.5rem" className="h-[var(--h-ctl-sm)] rounded-md" />
                  </div>
                  <Skeleton className="h-[var(--h-ctl-sm)] w-full rounded-md" />
                </div>
                <div className="flex min-h-0 flex-1 flex-col divide-y divide-divider">
                  {[0, 1, 2, 3].map((index) => (
                    <div key={index} className="grid h-[var(--h-row-compact)] grid-cols-[1rem_minmax(0,1fr)_auto] items-center gap-2 px-3">
                      <Skeleton className="size-3.5 rounded-sm" />
                      <Skeleton width={index % 2 === 0 ? '72%' : '56%'} className="h-3" />
                      <Skeleton width="2.25rem" className="h-3" />
                    </div>
                  ))}
                </div>
              </div>

              <div className="flex min-h-0 flex-col overflow-hidden rounded-sm border border-divider bg-bg">
                <div className="flex h-[var(--h-panel-head)] flex-none items-center gap-2 border-b border-divider bg-surface-chrome px-3" aria-hidden="true">
                  <Skeleton width="4.5rem" className="h-3" />
                  <Skeleton width="3.5rem" className="h-3" />
                </div>
                <div className="flex min-h-0 flex-1 items-center justify-center bg-media p-4">
                  <div className="flex aspect-video max-h-full w-full max-w-2xl items-center justify-center rounded-sm border border-media-divider bg-media/80 px-4">
                    <span className="inline-flex items-center gap-2 rounded-full border border-media-divider bg-media/90 px-3 py-1.5 text-xs text-on-media">
                      <LoaderCircle className="size-3.5 animate-spin" aria-hidden="true" />
                      {stageCaption}
                    </span>
                  </div>
                </div>
                <div className="grid h-[var(--h-bar)] flex-none grid-cols-[minmax(0,1fr)_auto_minmax(0,1fr)] items-center gap-2 border-t border-divider bg-surface-chrome/60 px-3" aria-hidden="true">
                  <div className="flex items-center gap-2">
                    <Skeleton width="4.5rem" className="h-5 rounded-sm" />
                    <Skeleton width="40%" className="h-3" />
                  </div>
                  <div className="flex items-center gap-1">
                    {[0, 1, 2, 3, 4].map((index) => <Skeleton key={index} className={index === 2 ? 'size-7 rounded-md' : 'size-6 rounded-sm'} />)}
                  </div>
                  <div className="ml-auto flex items-center gap-2">
                    <Skeleton width="5rem" className="h-5 rounded-sm" />
                  </div>
                </div>
              </div>

              <div className="hidden min-h-0 flex-col overflow-hidden rounded-sm border border-divider bg-bg md:flex" aria-hidden="true">
                <div className="flex h-[var(--h-panel-head)] flex-none items-center gap-2 border-b border-divider bg-surface-chrome px-3">
                  <Skeleton width="4.5rem" className="h-3" />
                </div>
                <div className="flex min-h-0 flex-1 flex-col gap-3 p-3">
                  <Skeleton width="55%" className="h-4" />
                  <Skeleton className="h-8 w-full rounded-md" />
                  <Skeleton className="h-8 w-full rounded-md" />
                  <Skeleton width="70%" className="h-3" />
                </div>
              </div>
            </div>

            {/* Lower 40%: Timeline toolbar, ruler, track headers, and clip strips */}
            <div className="flex min-h-0 flex-col overflow-hidden rounded-sm border border-divider bg-bg" aria-hidden="true">
              <div className="flex h-[var(--h-panel-head)] flex-none items-center justify-between gap-2 border-b border-divider bg-surface-chrome px-3">
                <div className="flex items-center gap-1.5">
                  {[0, 1, 2, 3].map((index) => <Skeleton key={index} className="size-6 rounded-sm" />)}
                </div>
                <div className="flex items-center gap-2">
                  <Skeleton width="5.5rem" className="h-3" />
                  <Skeleton width="3.5rem" className="h-5 rounded-sm" />
                </div>
              </div>
              <div className="grid h-7 flex-none grid-cols-[10rem_minmax(0,1fr)] border-b border-divider bg-surface-chrome/60">
                <div className="flex items-center border-r border-divider px-3">
                  <Skeleton width="4rem" className="h-3" />
                </div>
                <div className="flex items-center justify-between px-4">
                  {[0, 1, 2, 3, 4].map((index) => <Skeleton key={index} width="2.5rem" className="h-2.5" />)}
                </div>
              </div>
              <div className="flex min-h-0 flex-1 flex-col divide-y divide-divider">
                <div className="grid min-h-14 flex-1 grid-cols-[10rem_minmax(0,1fr)]">
                  <div className="flex items-center gap-2 border-r border-divider bg-surface-chrome/40 px-3">
                    <Skeleton width="2rem" className="h-5 rounded-sm" />
                    <Skeleton width="4.5rem" className="h-3" />
                  </div>
                  <div className="flex items-center gap-1.5 px-3 py-2">
                    <Skeleton width="24%" className="h-8 rounded-sm" />
                    <Skeleton width="30%" className="h-8 rounded-sm" />
                    <Skeleton width="18%" className="h-8 rounded-sm" />
                  </div>
                </div>
                <div className="grid min-h-14 flex-1 grid-cols-[10rem_minmax(0,1fr)]">
                  <div className="flex items-center gap-2 border-r border-divider bg-surface-chrome/40 px-3">
                    <Skeleton width="2rem" className="h-5 rounded-sm" />
                    <Skeleton width="4rem" className="h-3" />
                  </div>
                  <div className="flex items-center gap-2 px-3 py-2">
                    <Skeleton width="22%" className="ml-12 h-8 rounded-sm" />
                    <Skeleton width="16%" className="h-8 rounded-sm" />
                  </div>
                </div>
                <div className="grid min-h-14 flex-1 grid-cols-[10rem_minmax(0,1fr)]">
                  <div className="flex items-center gap-2 border-r border-divider bg-surface-chrome/40 px-3">
                    <Skeleton width="2rem" className="h-5 rounded-sm" />
                    <Skeleton width="3.5rem" className="h-3" />
                  </div>
                  <div className="flex items-center gap-1.5 px-3 py-2">
                    <Skeleton width="38%" className="h-8 rounded-sm" />
                    <Skeleton width="26%" className="h-8 rounded-sm" />
                  </div>
                </div>
              </div>
            </div>
          </div>
        </div>
      </Page>
    );
  }
  if (project.error !== null || project.data === undefined) {
    return (
      <Page toolbar={<Toolbar title={<Trans>作品工作区</Trans>} />}>
        <div className="p-6">
          <Empty
            headingLevel={2}
            variant="error"
            title={<Trans>无法打开作品</Trans>}
            description={<Trans>无法读取作品数据，请重新加载。</Trans>}
            actions={(
              <>
                <Button variant="primary" disabled={project.isFetching} onClick={() => void project.refetch()}><Trans>重新加载</Trans></Button>
                <RouteLink to="/projects"><Trans>返回作品列表</Trans></RouteLink>
              </>
            )}
          />
        </div>
      </Page>
    );
  }

  const current = project.data;
  const openSequenceWorkspace = (id: string) => {
    setSequenceTabIds((tabs) => {
      const next = openSequenceTab(tabs, id);
      writeSequenceTabs(globalThis.localStorage, next);
      return next;
    });
    void navigate(`/projects/${id}`);
  };
  const closeSequenceWorkspace = (id: string) => {
    setSequenceTabIds((tabs) => {
      const result = closeSequenceTab(tabs, id);
      writeSequenceTabs(globalThis.localStorage, result.tabs);
      if (id === current.id) void navigate(result.nextActiveId === null ? '/projects' : `/projects/${result.nextActiveId}`);
      return result.tabs;
    });
  };
  const previewProject = projectWithPreviewClips(current, timelinePreviewClips);
  const readOnly = agentChat.streaming || (lease.data !== null && lease.data !== undefined);
  const selected = findClip(current, selectedClipId);
  const transportTimeSeconds = Math.min(
    current.document.duration_seconds,
    Math.max(0, timelineTimeSeconds),
  );
  const exportRangeStart = rangeInSeconds === null || rangeOutSeconds === null
    ? null
    : Math.min(rangeInSeconds, rangeOutSeconds);
  const exportRangeEnd = rangeInSeconds === null || rangeOutSeconds === null
    ? null
    : Math.max(rangeInSeconds, rangeOutSeconds);
  const hasExportRange = exportRangeStart !== null
    && exportRangeEnd !== null
    && exportRangeEnd - exportRangeStart >= 1 / current.document.fps;
  const pendingFitResolution = pendingFitEdit === null || exportRangeStart === null || exportRangeEnd === null
    ? null
    : resolveSourceMediaFit({
        sourceRange: pendingFitEdit.sourceRange,
        sequenceRange: { start: exportRangeStart, end: exportRangeEnd },
        mediaDuration: mediaAssetEditDuration(pendingFitEdit.asset) ?? 0,
        mode: sourceFitMode,
      });
  const loopPlaybackRange = !loopPlaybackEnabled
    ? null
    : hasExportRange
      ? { start: exportRangeStart, end: exportRangeEnd }
      : { start: 0, end: current.document.duration_seconds };
  const activePlaybackRange = trimPlaybackRange ?? loopPlaybackRange;
  const transportClip = previewProject.document.tracks
    .find((track) => track.id === previewProject.document.story_track_id)
    ?.clips.find((clip) => transportTimeSeconds >= clip.placement.start
      && transportTimeSeconds < clip.placement.start + clip.placement.duration) ?? null;
  const latestAgentChangeGroup = (groups.data ?? []).find((group) => group.author.kind === 'agent') ?? null;
  const pendingAgentReviewGroup = pendingDeliveryGroup(groups.data ?? [], agentSession.data ?? null);
  const historyCommands = projectHistoryCommands(groups.data ?? []);
  const currentDeliveryGate = deliveryGate.data?.revision === current.revision ? deliveryGate.data : null;
  const deliveryGatePending = deliveryGate.isPending || (deliveryGate.error === null && currentDeliveryGate === null);
  const deliveryBlockers = currentDeliveryGate?.blockers ?? [];
  const recordableClipIds = deliveryBlockers.flatMap((blocker) => {
    if (blocker.state !== 'unrecorded' && blocker.state !== 'stale') return [];
    const clip = clipById.get(blocker.clip_id);
    return clip?.capture_intent === null || clip?.capture_intent === undefined ? [] : [blocker.clip_id];
  });
  const timelineEmpty = currentDeliveryGate !== null && !currentDeliveryGate.ready && deliveryBlockers.length === 0;
  const recordDisabledReason = readOnly
    ? t`Agent 正在编辑，完成后再录制`
    : deliveryGatePending
      ? t`正在检查交付状态`
      : startRecording.isPending
        ? t`正在开始录制`
        : currentDeliveryGate === null
          ? t`没能检查交付状态`
          : recordableClipIds.length === 0
            ? (deliveryBlockers.length === 0 ? t`没有需要录制的片段` : t`这些片段不能录制，点「定位未就绪片段」逐个检查素材`)
            : undefined;
  const exportDisabledReason = readOnly
    ? t`Agent 正在编辑，完成后再导出`
    : deliveryGatePending
      ? t`正在检查交付状态`
      : exportProject.isPending
        ? t`正在开始导出`
        : currentDeliveryGate === null
          ? t`没能检查交付状态`
          : timelineEmpty
            ? t`时间线还没有片段`
            : currentDeliveryGate.ready
              ? undefined
              : recordableClipIds.length > 0
                ? t`${recordableClipIds.length} 个片段需要录制，录制后再检查素材状态`
                : t`${deliveryBlockers.length} 个素材未就绪，点「定位未就绪片段」在时间线上找到它们`;
  /* Export blockers name clips the user has to find; one action selects
     them on the timeline and moves the playhead to the earliest one, so a
     disabled export never leaves the user hunting for red marks. */
  const blockedClips = deliveryBlockers.flatMap((blocker) => {
    const clip = clipById.get(blocker.clip_id);
    return clip === undefined ? [] : [clip];
  });
  const locateBlockedClips = () => {
    selectTimelineClips(blockedClips.map((clip) => clip.id));
    seekTimeline(Math.min(...blockedClips.map((clip) => clip.placement.start)));
  };
  const mutate = (
    summary: string,
    scope: ProjectPatchScope,
    operations: ProjectEditOperation[],
    onSuccess?: (result: ProjectPatchResult) => void,
  ) => {
    if (readOnly) return;
    /* One patch at a time: the next one is built against the revision this
       one produces. Saying so beats dropping an edit without a word — a field
       that committed on blur keeps its text and commits again on the next. */
    if (apply.isPending) {
      toast.info(t`上一个修改还在保存，稍后再改`);
      return;
    }
    apply.mutate({
      project_id: current.id,
      base_revision: current.revision,
      scope,
      author: { kind: 'human' },
      reverts_change_group_id: null,
      summary,
      operations,
    }, onSuccess === undefined ? undefined : { onSuccess });
  };
  const exportInterchange = async (format: TimelineInterchangeFormat) => {
    if (!nativeShell.available || readOnly) return;
    const result = exportTimelineInterchange(current, mediaAssets.data?.items ?? [], format);
    // Windows forbids these characters, the C0 controls included, in file names.
    // oxlint-disable-next-line eslint/no-control-regex -- the control range is the point of the pattern
    const baseName = current.name.trim().replace(/[<>:"/\\|?*\u0000-\u001F]/gu, '-').slice(0, 100) || 'timeline';
    const path = await nativeShell.saveBytes({
      title: t`导出时间轴互换文件`,
      defaultFileName: `${baseName}.${format}`,
      filters: [{ name: format === 'otio' ? 'OpenTimelineIO' : format === 'xml' ? 'Final Cut Pro XML' : 'CMX3600 EDL', extensions: [format] }],
      bytes: new TextEncoder().encode(result.text),
    });
    if (path !== null) toast.success(t`时间轴互换文件已导出`, {
      description: result.warnings.length === 0 ? path : `${path}\n${result.warnings.join('\n')}`,
    });
  };
  const importInterchange = async () => {
    if (!nativeShell.available || readOnly) return;
    const path = await nativeShell.chooseFile({
      title: t`导入时间轴互换文件`,
      filters: [
        { name: 'Timeline interchange', extensions: ['otio', 'xml', 'edl'] },
      ],
    });
    if (path === null) return;
    const format = interchangeFormatFromPath(path);
    if (format === null) throw new Error('Unsupported timeline interchange extension.');
    const bytes = await nativeShell.readBytes(path);
    const text = new TextDecoder('utf-8', { fatal: true }).decode(bytes).replace(/^\uFEFF/u, '');
    const result = importTimelineInterchange(
      text,
      format,
      current.document,
      mediaAssets.data?.items ?? [],
      () => globalThis.crypto.randomUUID(),
    );
    mutate(
      `导入 ${format.toUpperCase()} 时间轴`,
      { kind: 'project' },
      [...result.operations],
      () => toast.success(t`时间轴互换文件已导入`, {
        description: result.warnings.length === 0
          ? `${result.trackCount} tracks · ${result.clipCount} clips`
          : result.warnings.join('\n'),
      }),
    );
  };
  const mutateTrackEdit = (
    summary: string,
    operations: readonly ProjectEditOperation[],
    onSuccess?: (result: ProjectPatchResult) => void,
  ) => {
    const edit = planHumanTrackEdit(current.document, operations, syncLockedTrackIds);
    mutate(summary, edit.scope, edit.operations, onSuccess);
  };
  const mutateTrackClipUpdates = (
    updates: readonly { readonly trackId: string; readonly clips: readonly TimelineClip[] }[],
    explicitMarkers?: readonly EditorMarker[],
  ) => {
    mutateTrackEdit(
      updates.length === 1 ? `调整轨道片段` : `调整 ${updates.length} 条轨道的片段`,
      [
        ...updates.map((update): ProjectEditOperation => ({ op: 'replace_track_clips', track_id: update.trackId, clips: [...update.clips] })),
        ...(explicitMarkers === undefined ? [] : [{ op: 'replace_markers' as const, markers: [...explicitMarkers] }]),
      ],
    );
  };
  const seekTimeline = (seconds: number, source?: 'playback') => {
    if (source !== 'playback') setSeekRevision((revision) => revision + 1);
    setTimelineTimeSeconds(Math.min(
      current.document.duration_seconds,
      Math.max(0, seconds),
    ));
  };
  const togglePlayback = () => {
    setPlaybackRate((rate) => rate === 0 ? 1 : rate);
    setPlaying((value) => !value);
  };
  const shuttlePlayback = (direction: -1 | 0 | 1) => {
    if (direction === 0) {
      setPlaying(false);
      return;
    }
    setPlaybackRate((rate) => {
      if (!playing || Math.sign(rate) !== direction) return direction;
      return direction * Math.min(4, Math.max(1, Math.abs(rate) * 2));
    });
    setPlaying(true);
  };
  const stepTimelineFrame = (direction: -1 | 1) => {
    setPlaying(false);
    seekTimeline(transportTimeSeconds + direction / current.document.fps);
  };
  const selectTimelineClip = (clipId: string, additive = false, range = false) => {
    setSelectedClipIds((currentSelection) => {
      if (range) {
        const anchorId = currentSelection[currentSelection.length - 1];
        const track = current.document.tracks.find((candidate) => candidate.clips.some((clip) => clip.id === clipId)
          && candidate.clips.some((clip) => clip.id === anchorId));
        if (track === undefined || anchorId === undefined) {
          return expandClipSelection(current, [clipId], linkedSelectionEnabled);
        }
        const anchorIndex = track.clips.findIndex((clip) => clip.id === anchorId);
        const targetIndex = track.clips.findIndex((clip) => clip.id === clipId);
        const from = Math.min(anchorIndex, targetIndex);
        const to = Math.max(anchorIndex, targetIndex);
        const rangeIds = track.clips.slice(from, to + 1).map((clip) => clip.id);
        return expandClipSelection(current, rangeIds, linkedSelectionEnabled);
      }
      const group = expandClipSelection(current, [clipId], linkedSelectionEnabled);
      if (!additive) return group;
      return group.every((groupId) => currentSelection.includes(groupId))
        ? currentSelection.filter((selectedId) => !group.includes(selectedId))
        : [...new Set([...currentSelection, ...group])];
    });
  };
  const selectTimelineClips = (clipIds: readonly string[]) => {
    setSelectedClipIds(expandClipSelection(current, clipIds, linkedSelectionEnabled));
  };
  const promoteTimelineClip = (clipId: string) => {
    setSelectedClipIds((currentSelection) => currentSelection.includes(clipId)
      ? [...currentSelection.filter((selectedId) => selectedId !== clipId), clipId]
      : currentSelection);
  };
  const replaceTimelineClip = (clip: TimelineClip) => {
    const track = current.document.tracks.find((candidate) => candidate.clips.some((item) => item.id === clip.id));
    const currentClip = track?.clips.find((item) => item.id === clip.id);
    if (track?.locked !== false || currentClip === undefined || sameTimelineClip(currentClip, clip)) return;
    mutate(
      `调整 ${clip.name}`,
      { kind: 'time_range', start: clip.placement.start, end: clip.placement.start + clip.placement.duration },
      [{ op: 'replace_clip', clip_id: clip.id, clip }],
    );
  };
  const mediaTargetTrack = (asset: MediaAsset, preferredTrackId = targetTrackId): TimelineTrack | null => {
    const desiredKind = projectMediaAssetKind(asset);
    if (preferredTrackId === null) return null;
    const explicit = current.document.tracks.find((track) => track.id === preferredTrackId) ?? null;
    return explicit?.kind === desiredKind ? explicit : null;
  };
  const sourcePatchTrackPlan = (asset: MediaAsset, sourcePatch: ProjectSourcePatch) => {
    const videoTrack = sourcePatch.video
      ? current.document.tracks.find((track) => track.id === mediaTargetTrackIds.video && track.kind === 'video' && !track.locked) ?? null
      : null;
    const embeddedAudio = sourcePatch.audio
      && sourcePatch.video
      && asset.has_audio
      && videoTrack?.id === current.document.story_track_id;
    const audioTrack = sourcePatch.audio && !embeddedAudio
      ? current.document.tracks.find((track) => track.id === mediaTargetTrackIds.audio && track.kind === 'audio' && !track.locked)
        ?? current.document.tracks.find((track) => track.kind === 'audio' && !track.locked)
        ?? null
      : null;
    return { videoTrack, audioTrack, embeddedAudio };
  };
  const sourcePatchTargets = (asset: MediaAsset, sourcePatch: ProjectSourcePatch): ProjectSourcePatchTargets => {
    const plan = sourcePatchTrackPlan(asset, sourcePatch);
    return {
      video: sourcePatch.video ? plan.videoTrack?.name ?? null : null,
      audio: sourcePatch.audio
        ? plan.embeddedAudio
          ? t`Story（内嵌音频）`
          : plan.audioTrack?.name ?? t`新建音频轨道`
        : null,
    };
  };
  const canApplySourcePatch = (asset: MediaAsset, sourcePatch: ProjectSourcePatch) => {
    if (!sourcePatch.video && !sourcePatch.audio) return false;
    if (sourcePatch.video && (projectMediaAssetKind(asset) !== 'video' || sourcePatchTrackPlan(asset, sourcePatch).videoTrack === null)) return false;
    return !sourcePatch.audio || asset.has_audio;
  };
  const addMediaAsset = (
    asset: MediaAsset,
    mode: 'insert' | 'overwrite',
    placement?: { readonly trackId: string; readonly timeSeconds: number },
    sourceRange?: ProjectSourceRange,
    sourcePatch: ProjectSourcePatch = {
      video: projectMediaAssetKind(asset) === 'video',
      audio: projectMediaAssetKind(asset) === 'audio',
    },
    fitMode?: SourceMediaFitMode,
  ) => {
    const mediaDuration = mediaAssetEditDuration(asset);
    if (mediaDuration === null) return;
    const sequenceRange = hasExportRange ? { start: exportRangeStart, end: exportRangeEnd } : null;
    const sourceDuration = sourceRange === undefined ? null : sourceRange.sourceOut - sourceRange.sourceIn;
    if (placement === undefined
      && sourceRange !== undefined
      && sequenceRange !== null
      && fitMode === undefined
      && sourceDuration !== null
      && Math.abs(sourceDuration - (sequenceRange.end - sequenceRange.start)) > 0.5 / current.document.fps) {
      setPendingFitEdit({ asset, mode, sourceRange, sourcePatch });
      setSourceFitMode('fit_to_fill');
      return;
    }
    const fit = placement === undefined && sourceRange !== undefined && sequenceRange !== null
      ? resolveSourceMediaFit({ sourceRange, sequenceRange, mediaDuration, mode: fitMode ?? 'fit_to_fill' })
      : null;
    if (placement === undefined && sourceRange !== undefined && sequenceRange !== null && fit === null) return;
    const editTimeSeconds = snapTimeToFrame(
      fit?.editTimeSeconds ?? placement?.timeSeconds ?? transportTimeSeconds,
      current.document.fps,
    );
    const effectiveSourceRange = fit?.sourceRange ?? sourceRange;
    const directTarget = placement === undefined ? null : mediaTargetTrack(asset, placement.trackId);
    const effectivePatch = placement === undefined ? sourcePatch : {
      video: directTarget?.kind === 'video',
      audio: directTarget?.kind === 'audio'
        || (directTarget?.kind === 'video' && asset.has_audio),
    };
    if (placement === undefined && !canApplySourcePatch(asset, effectivePatch)) return;
    const patchPlan = sourcePatchTrackPlan(asset, effectivePatch);
    const directAudioPlan = sourcePatchTrackPlan(asset, { video: false, audio: effectivePatch.audio });
    const plan = placement === undefined ? patchPlan : {
      videoTrack: directTarget?.kind === 'video' ? directTarget : null,
      audioTrack: directTarget?.kind === 'audio' ? directTarget : directAudioPlan.audioTrack,
      embeddedAudio: directTarget?.id === current.document.story_track_id && effectivePatch.audio,
    };
    const editPlan = planSourceMediaEdit({
      document: current.document,
      asset,
      sourcePatch: effectivePatch,
      tracks: plan,
      mode,
      editTimeSeconds,
      sourceRange: effectiveSourceRange,
      ...(fit === null ? {} : { timelineDurationSeconds: fit.timelineDurationSeconds, speed: fit.speed }),
      newAudioTrackName: t`音频轨道 ${current.document.tracks.filter((candidate) => candidate.kind === 'audio').length + 1}`,
      createId: () => globalThis.crypto.randomUUID(),
    });
    if (editPlan === null) return;
    mutateTrackEdit(
      `${mode === 'insert' ? '插入' : '覆盖'}素材 ${asset.name}`,
      editPlan.operations,
      editPlan.insertedAudioTrackIndex === null ? undefined : ({ project: updated }) => {
        const insertedTrack = updated.document.tracks[editPlan.insertedAudioTrackIndex!];
        const insertedClip = insertedTrack?.clips.find((clip) => (
          clip.material.kind === 'asset'
          && clip.material.asset_id === asset.id
          && Math.abs(clip.placement.start - editTimeSeconds) <= 1 / current.document.fps
        ));
        if (insertedTrack === undefined || insertedClip === undefined) return;
        setMediaTargetTrackIds((targets) => ({ ...targets, audio: insertedTrack.id }));
        setSelectedClipIds([insertedClip.id]);
      },
    );
    if (editPlan.selectedAudioTrackId !== null) {
      setMediaTargetTrackIds((targets) => ({ ...targets, audio: editPlan.selectedAudioTrackId }));
    }
    setSelectedClipIds(editPlan.insertedClipIds);
  };
  const replacementClipForAsset = (asset: MediaAsset, sourceRange: ProjectSourceRange) => selected === null
    ? null
    : replaceTimelineClipSource({
        clip: selected.clip,
        track: selected.track,
        asset,
        sourceRange,
      });
  const replaceSelectedClipSource = (asset: MediaAsset, sourceRange: ProjectSourceRange) => {
    const replacement = replacementClipForAsset(asset, sourceRange);
    if (replacement === null) return;
    mutate(
      `用 ${asset.name} 替换片段 ${selected?.clip.name ?? replacement.name}`,
      {
        kind: 'time_range',
        start: replacement.placement.start,
        end: replacement.placement.start + replacement.placement.duration,
      },
      [{ op: 'replace_clip', clip_id: replacement.id, clip: replacement }],
    );
    setSelectedClipIds([replacement.id]);
  };
  const importProjectMedia = async () => {
    if (!nativeShell.available) return;
    try {
      const paths = await nativeShell.chooseFiles({ title: t`导入项目素材` });
      if (paths.length === 0) return;
      const results = await Promise.allSettled(
        paths.map((path) => importMedia.mutateAsync({ path, projectId: current.id })),
      );
      const succeeded = results.filter((entry) => entry.status === 'fulfilled').length;
      const failed = results.length - succeeded;
      if (succeeded > 0 && failed === 0) {
        toast.success(t`已导入 ${succeeded} 个项目素材`);
      } else if (succeeded > 0 && failed > 0) {
        toast.info(t`已导入 ${succeeded} 个素材，${failed} 个导入失败`);
      } else if (failed > 0) {
        const firstRejected = results.find((entry): entry is PromiseRejectedResult => entry.status === 'rejected');
        toast.error(t`导入项目素材失败`, { description: dataErrorMessage(firstRejected?.reason) ?? undefined });
      }
    } catch (cause: unknown) {
      toast.error(t`未能打开素材选择器`, { description: dataErrorMessage(cause) ?? undefined });
    }
  };
  const relinkProjectMedia = async (asset: MediaAsset) => {
    if (!nativeShell.available) return;
    try {
      const [path] = await nativeShell.chooseFiles({ title: t`重新定位 ${asset.name}` });
      if (path === undefined) return;
      await relinkMedia.mutateAsync({ id: asset.id, path });
      setMediaPanelEpoch((epoch) => epoch + 1);
      toast.success(t`已重新定位「${asset.name}」`);
    } catch (cause: unknown) {
      toast.error(t`重新定位素材失败`, { description: dataErrorMessage(cause) ?? undefined });
    }
  };
  const sendToAgent = async (message: string, agentSelectedClipId: string | null) => {
    let sessionId = agentSessionId;
    if (sessionId === null) {
      const session = await createAgentSession.mutateAsync(`Agent · ${current.name}`);
      sessionId = session.id;
      setSearchParams({ session: session.id }, { replace: true });
    }
    await agentChat.send({
      sessionId,
      projectId: current.id,
      message,
      workspaceContext: { ...agentWorkspaceContext, selectedClipId: agentSelectedClipId },
    });
  };
  const appendToolDecision = async (
    toolCallId: string,
    decision: AgentToolDecisionKind,
    content: string,
  ) => {
    if (agentSessionId === null) return;
    await appendAgentEntry.mutateAsync({
      sessionId: agentSessionId,
      draft: { kind: 'tool_decision', tool_call_id: toolCallId, decision, content },
    });
  };
  const mutationError = [
    apply.error,
    revertChange.error,
    startRecording.error,
    exportProject.error,
    renderPreview.error,
    clearRenderPreviews.error,
    createNestedSequence.error,
    refreshNestedSequence.error,
    createMulticam.error,
    switchMulticamAngle.error,
    cancelTask.error,
    importMedia.error,
    relinkMedia.error,
    deleteMedia.error,
    replaceAssetMarkers.error,
    generateMediaProxy.error,
    cleanupMediaProxies.error,
    appendAgentEntry.error,
  ].find((error) => error !== null) ?? null;
  const resetAllMutationErrors = () => {
    apply.reset();
    revertChange.reset();
    startRecording.reset();
    exportProject.reset();
    renderPreview.reset();
    clearRenderPreviews.reset();
    createNestedSequence.reset();
    refreshNestedSequence.reset();
    createMulticam.reset();
    switchMulticamAngle.reset();
    cancelTask.reset();
    importMedia.reset();
    relinkMedia.reset();
    deleteMedia.reset();
    replaceAssetMarkers.reset();
    generateMediaProxy.reset();
    cleanupMediaProxies.reset();
    appendAgentEntry.reset();
  };
  const queryError = [
    deliveryGate.error,
    renderPreviews.error,
    nestedSequenceMedia.error,
  ].find((error) => error !== null) ?? null;
  const queryErrorKey = queryError === null
    ? null
    : `${deliveryGate.errorUpdatedAt}:${renderPreviews.errorUpdatedAt}:${nestedSequenceMedia.errorUpdatedAt}`;
  const visibleQueryError = queryError !== null && queryErrorKey !== dismissedQueryErrorKey ? queryError : null;
  const retryFailedQueries = () => {
    if (deliveryGate.error !== null) void deliveryGate.refetch();
    if (renderPreviews.error !== null) void renderPreviews.refetch();
    if (nestedSequenceMedia.error !== null) void nestedSequenceMedia.refetch();
  };
  const suppressDialogMutationBanner = (externalConfirm?.kind === 'recording' && startRecording.error !== null)
    || (externalConfirm?.kind === 'export' && exportProject.error !== null)
    || (renameDialogOpen && apply.error !== null)
    || (deleteDialogOpen && deleteProject.error !== null);
  const visibleMutationError = suppressDialogMutationBanner ? null : mutationError;
  const mutationErrorDetail = dataErrorMessage(visibleMutationError);
  const queryErrorDetail = dataErrorMessage(visibleQueryError);
  const undoEdit = () => {
    if (historyCommands.undo === null || readOnly) return;
    revertChange.mutate({
      changeGroupId: historyCommands.undo.id,
      expectedRevision: current.revision,
    });
  };
  const redoEdit = () => {
    if (historyCommands.redo === null || readOnly) return;
    revertChange.mutate({
      changeGroupId: historyCommands.redo.id,
      expectedRevision: current.revision,
    });
  };
  const revertAgentReview = () => {
    if (latestAgentChangeGroup === null || readOnly) return;
    revertChange.mutate({
      changeGroupId: latestAgentChangeGroup.id,
      expectedRevision: current.revision,
    });
  };
  // oxlint-disable-next-line react/refs -- latest-value ref read only by the global keydown listener
  shortcutStateRef.current = {
    readOnly: readOnly || apply.isPending || revertChange.isPending,
    canUndo: historyCommands.undo !== null,
    canRedo: historyCommands.redo !== null,
    togglePlayback,
    undo: undoEdit,
    redo: redoEdit,
  };
  const cancelExecution = (execution: ActivityItem): Promise<void> | undefined => {
    if (execution.job_id === null || !execution.available_actions.includes('cancel')) return undefined;
    return cancelTask.mutateAsync(
      { kind: execution.kind, jobId: execution.job_id },
      {
        onSuccess: () => toast.info(t`已发送取消请求`),
        onError: (error) => toast.error(t`没能取消任务`, { description: dataErrorMessage(error) ?? undefined }),
      },
    );
  };
  const retryExecution = (execution: ActivityItem) => {
    setTaskDetailsOpen(false);
    startRecording.reset();
    exportProject.reset();
    setExternalConfirm(execution.kind === 'recording'
      ? { kind: 'recording', clipIds: recordableClipIds }
      : { kind: 'export', draft: { encoder: 'auto', quality: 80, sourceRange: hasExportRange ? 'in_out' : 'sequence' } });
  };
  const isRetryExecutionDisabled = (execution: ActivityItem) => (
    readOnly || deliveryGatePending || (execution.kind === 'recording' ? recordableClipIds.length === 0 : currentDeliveryGate?.ready !== true)
  );
  const startNewAgentSession = () => {
    if (agentChat.streaming || readOnly || createAgentSession.isPending) return;
    persistedAgentSessionRef.current = null;
    writeTimelineWorkspaceSession(current.id, globalThis.localStorage, {
      agentSessionId: null,
      selectedClipIds,
      targetTrackIds: [...targetTrackIds],
      syncLockedTrackIds: [...syncLockedTrackIds],
      linkedSelectionEnabled,
      timelineTimeSeconds,
      rangeInSeconds,
      rangeOutSeconds,
      loopPlaybackEnabled,
    });
    if (searchParams.has('session')) {
      const next = new URLSearchParams(searchParams);
      next.delete('session');
      setSearchParams(next, { replace: true });
    }
    setAgentSessionClearedEpoch((epoch) => epoch + 1);
    setAgentDraft('');
    toast.info(t`已开始新的 Agent 对话`);
  };
  const deleteClipById = (clipId: string) => {
    if (readOnly) return;
    const found = findClip(current, clipId);
    if (found === null || found.track.locked) return;
    const ids = new Set([clipId]);
    const nextClips = found.track.id === current.document.story_track_id
      ? deleteRippleClips(found.track.clips, ids)
      : found.track.clips.filter((clip) => !ids.has(clip.id));
    mutateTrackClipUpdates([{ trackId: found.track.id, clips: nextClips }]);
    const nextClip = allClips.find((clip) => clip.id !== clipId);
    setSelectedClipIds(nextClip === undefined ? [] : [nextClip.id]);
  };
  const openRenameProject = () => {
    if (readOnly) return;
    apply.reset();
    setRenameDraft(current.name);
    setRenameDialogOpen(true);
  };
  const trimmedProjectName = renameDraft.trim();
  const renameProjectDisabledReason = trimmedProjectName === ''
    ? t`请输入作品名称`
    : trimmedProjectName === current.name
      ? t`名称没有变化`
      : readOnly
        ? t`Agent 正在编辑，完成后才能重命名`
        : undefined;
  const confirmRenameProject = () => {
    if (renameProjectDisabledReason !== undefined || apply.isPending) return;
    const nextName = trimmedProjectName;
    void apply.mutateAsync({
      project_id: current.id,
      base_revision: current.revision,
      scope: { kind: 'project' },
      author: { kind: 'human' },
      reverts_change_group_id: null,
      summary: t`重命名作品为 ${nextName}`,
      operations: [{ op: 'rename_project', name: nextName }],
    }).then(() => {
      setRenameDialogOpen(false);
      toast.success(t`已重命名为「${nextName}」`);
    }, () => undefined);
  };
  const confirmDeleteProject = () => {
    if (deleteProject.isPending) return;
    const deletedName = current.name;
    void deleteProject.mutateAsync(current.id).then(() => {
      setDeleteDialogOpen(false);
      toast.success(t`已删除作品「${deletedName}」`);
      void navigate('/projects', { replace: true });
    }, () => undefined);
  };
  const renderMediaWorkspace = (children: ProjectMediaWorkspaceProps['children']) => (
    <ProjectMediaWorkspace
      previewEpoch={mediaPanelEpoch}
      sourceActive={sourceActive}
      onShowSource={showSourcePanel}
      assets={mediaAssets.data?.items ?? []}
      timelineTracks={current.document.tracks}
      deliveryStateByClipId={deliveryStateByClipId}
      projectFps={current.document.fps}
      selectedTimelineClipId={selectedClipId}
      matchedSourceFrame={matchedSourceFrame}
      pending={mediaAssets.isPending}
      readOnly={readOnly}
      busy={apply.isPending || relinkMedia.isPending || deleteMedia.isPending || replaceAssetMarkers.isPending || generateMediaProxy.isPending || createMulticam.isPending}
      proxiesEnabled={current.document.settings.use_media_proxies}
      generatingProxyAssetId={generateMediaProxy.variables ?? null}
      proxyCleanupBusy={cleanupMediaProxies.isPending}
      sequenceMarkerCount={current.document.markers.length}
      canEditAsset={canApplySourcePatch}
      sourcePatchTargets={sourcePatchTargets}
      importAvailable={nativeShell.available}
      relinkAvailable={nativeShell.available}
      importing={importMedia.isPending}
      onCreateFromDemo={() => void navigate(`/library?project=${encodeURIComponent(current.id)}`)}
      onSelectTimelineClip={(clipId, startSeconds) => {
        setPlaying(false);
        setSelectedClipIds([clipId]);
        seekTimeline(startSeconds);
      }}
      onRequestRecording={(clipId) => {
        startRecording.reset();
        setExternalConfirm({ kind: 'recording', clipIds: [clipId] });
      }}
      onImport={() => void importProjectMedia()}
      onInsert={(asset, sourceRange, sourcePatch) => addMediaAsset(asset, 'insert', undefined, sourceRange, sourcePatch)}
      onOverwrite={(asset, sourceRange, sourcePatch) => addMediaAsset(asset, 'overwrite', undefined, sourceRange, sourcePatch)}
      canReplace={(asset, sourceRange) => replacementClipForAsset(asset, sourceRange) !== null}
      onReplace={replaceSelectedClipSource}
      onRelink={(asset) => void relinkProjectMedia(asset)}
      onDelete={(asset) => deleteMedia.mutateAsync(asset.id).then(() => {
        toast.success(t`已从项目移除「${asset.name}」`);
      })}
      onReplaceAssetMarkers={(asset, markers) => replaceAssetMarkers.mutate({ id: asset.id, markers })}
      onGenerateProxy={(asset) => generateMediaProxy.mutate(asset.id, {
        onSuccess: () => toast.success(t`已开始或完成「${asset.name}」的代理生成`),
      })}
      onCleanupProxies={() => cleanupMediaProxies.mutate(undefined, {
        onSuccess: () => toast.success(t`代理媒体已清理`),
      })}
      onToggleProxies={() => mutate(
        `切换代理预览`,
        { kind: 'project' },
        [{
          op: 'replace_settings',
          settings: {
            ...current.document.settings,
            use_media_proxies: !current.document.settings.use_media_proxies,
          },
        }],
      )}
      onAutomateToSequence={(request) => {
        const plan = planAutomateToSequence({
          document: current.document,
          assets: request.assets,
          placement: request.placement,
          method: request.method,
          startTime: transportTimeSeconds,
          applyDefaultTransitions: request.applyDefaultTransitions,
          createId: () => globalThis.crypto.randomUUID(),
        });
        if (plan === null) return;
        const operation = plan.operations[0];
        if (operation?.op !== 'replace_track_clips') return;
        mutateTrackClipUpdates([{ trackId: operation.track_id, clips: operation.clips }]);
        setSelectedClipIds(plan.insertedClipIds);
      }}
      onCreateMulticam={(request) => createMulticam.mutate({
        base_revision: current.revision,
        asset_ids: request.assets.map((asset) => asset.id),
        sync_method: request.syncMethod,
        marker_label: request.markerLabel,
        switch_audio: request.switchAudio,
      }, {
        onSuccess: () => toast.success(t`多机位源序列已创建`),
      })}
    >{children}</ProjectMediaWorkspace>
  );
  const programPanel = (
    <TimelineProgramMonitor
      showHeader={false}
      project={previewProject}
      deliveryStateByClipId={deliveryStateByClipId}
      mediaAssetsById={mediaAssetsById}
      useMediaProxies={current.document.settings.use_media_proxies}
      renderPreviews={renderPreviews.data ?? []}
      nestedSequenceMediaByClipId={nestedSequenceMediaByClipId}
      timelineTimeSeconds={transportTimeSeconds}
      seekRevision={seekRevision}
      timeDisplayMode={timeDisplayMode}
      selectedClipId={selectedClipId}
      readOnly={readOnly || apply.isPending || selected?.track.locked === true}
      playing={playing}
      playbackRate={playbackRate}
      rollingPreview={timelineRollingPreview}
      slidePreview={timelineSlidePreview}
      playbackRange={activePlaybackRange}
      onTogglePlayback={togglePlayback}
      onShuttle={shuttlePlayback}
      onStepFrame={stepTimelineFrame}
      onTimelineTimeChange={seekTimeline}
      onPlaybackEnd={() => setPlaying(false)}
      onReplaceClip={replaceTimelineClip}
      multicamSwitchPending={switchMulticamAngle.isPending}
      onSwitchMulticamAngle={(groupId, angle, time) => switchMulticamAngle.mutate({
        baseRevision: current.revision,
        groupId,
        angle,
        timelineTime: time,
      })}
    />
  );
  const tacticalPanel = (
    <TacticalPreview
      selected={transportClip}
      timelineTimeSeconds={transportTimeSeconds}
      showHeader={false}
    />
  );
  const timelinePanel = (
    <ProjectTimeline
      docked
      project={{
        id: current.id,
        revision: current.revision,
        document: current.document,
        readOnly: readOnly || apply.isPending || revertChange.isPending,
      }}
      evidence={{
        deliveryStateByClipId: deliveryStateByClipId,
        sourceMarkersByAssetId: sourceMarkersByAssetId,
        renderPreviews: renderPreviews.data ?? [],
        renderPreviewPending: renderPreview.isPending || clearRenderPreviews.isPending,
        nestedSequenceMediaByClipId: nestedSequenceMediaByClipId,
        nestedSequencePending: createNestedSequence.isPending || refreshNestedSequence.isPending,
        reviewGroup: latestAgentChangeGroup,
      }}
      selection={{
        selectedClipId: selectedClipId,
        selectedClipIds: selectedClipIds,
        targetTrackId: targetTrackId,
        targetTrackIds: targetTrackIdList,
        syncLockedTrackIds: syncLockedTrackIdList,
        linkedSelectionEnabled: linkedSelectionEnabled,
        onSelectClip: selectTimelineClip,
        onSelectClips: selectTimelineClips,
        onPromoteClip: promoteTimelineClip,
        onTargetTrack: (trackId, kind) => {
          const enable = !targetTrackIds.has(trackId);
          setTargetTrackIds((currentTargets) => {
            const next = new Set(currentTargets);
            if (enable) next.add(trackId);
            else next.delete(trackId);
            return next;
          });
          setTargetTrackId((currentTarget) => enable
            ? trackId
            : currentTarget === trackId ? [...targetTrackIds].findLast((id) => id !== trackId) ?? null : currentTarget);
          if (enable && (kind === 'video' || kind === 'audio')) {
            setMediaTargetTrackIds((targets) => ({
              ...targets,
              [kind]: trackId,
            }));
          }
        },
        onToggleSyncLock: (trackId, kind, allOfKind) => {
          setSyncLockedTrackIds((currentIds) => {
            const enable = !currentIds.has(trackId);
            const affected = allOfKind
              ? current.document.tracks.filter((track) => track.kind === kind).map((track) => track.id)
              : [trackId];
            const next = new Set(currentIds);
            for (const affectedId of affected) {
              if (enable) next.add(affectedId);
              else next.delete(affectedId);
            }
            return next;
          });
        },
        onToggleLinkedSelection: () => setLinkedSelectionEnabled((value) => !value),
        onInspectClip: (clipId) => {
          setSelectedClipIds([clipId]);
          workspaceDock.current?.showPanel('inspector');
        },
        onMatchFrame: (clipId, sourceTime) => {
          setPlaying(false);
          setSelectedClipIds([clipId]);
          setMatchedSourceFrame({ clipId, sourceTime });
        },
      }}
      transport={{
        timelineTimeSeconds: transportTimeSeconds,
        timeDisplayMode,
        onTimeDisplayModeChange: setTimeDisplayMode,
        rangeInSeconds: rangeInSeconds,
        rangeOutSeconds: rangeOutSeconds,
        playing: playing,
        loopPlaybackEnabled: loopPlaybackEnabled,
        onSeek: (seconds) => {
          setPlaying(false);
          seekTimeline(seconds);
        },
        onRangeChange: (rangeIn, rangeOut) => {
          setRangeInSeconds(rangeIn);
          setRangeOutSeconds(rangeOut);
        },
        onTogglePlayback: togglePlayback,
        onToggleLoopPlayback: () => setLoopPlaybackEnabled((enabled) => !enabled),
        onShuttle: shuttlePlayback,
      }}
      editing={{
        onReplaceClip: replaceTimelineClip,
        onReplaceTrack: (track) => mutate(
          `修改轨道 ${track.name}`,
          { kind: 'track', track_id: track.id },
          [{ op: 'replace_track', track_id: track.id, track }],
        ),
        onReplaceTrackClips: (trackId, clips) => mutateTrackClipUpdates([{ trackId, clips }]),
        onReplaceTrackClipGroups: mutateTrackClipUpdates,
        onApplyCrossTrackMove: (plan: TimelineCrossTrackMovePlan) => {
          mutateTrackEdit(
            `跨轨移动片段`,
            [
              ...(plan.insertedTrack === null ? [] : [{
                op: 'insert_track' as const,
                index: plan.insertedTrack.index,
                track: plan.insertedTrack.track,
              }]),
              ...plan.updates.map((update) => ({
                op: 'replace_track_clips' as const,
                track_id: update.trackId,
                clips: [...update.clips],
              })),
            ],
          );
        },
        onReplaceClips: (clips, intent) => mutate(
          intent === 'group'
            ? clips.every((clip) => clip.group_id === null) ? `取消组合片段` : `组合片段`
            : clips.every((clip) => clip.link_group_id === null) ? `取消链接片段` : `链接片段`,
          { kind: 'project' },
          clips.map((clip) => ({ op: 'replace_clip', clip_id: clip.id, clip })),
        ),
        onPreviewClips: setTimelinePreviewClips,
        onPreviewRollingEdit: setTimelineRollingPreview,
        onPreviewSlideEdit: setTimelineSlidePreview,
        onTrimPlaybackRangeChange: setTrimPlaybackRange,
        onInsertTrack: (track, index) => mutate(
          `添加轨道 ${track.name}`,
          { kind: 'project' },
          [{ op: 'insert_track', index, track }],
        ),
        onRemoveTrack: (trackId) => mutate(
          `删除轨道`,
          { kind: 'track', track_id: trackId },
          [{ op: 'remove_track', track_id: trackId }],
        ),
        onReorderTracks: (trackIds) => mutate(
          `重排轨道`,
          { kind: 'project' },
          [{ op: 'reorder_tracks', track_ids: [...trackIds] }],
        ),
        onReplaceMarkers: (markers) => mutate(
          `更新标记`,
          { kind: 'project' },
          [{ op: 'replace_markers', markers: [...markers] }],
        ),
        onReplaceSettings: (settings) => mutate(
          `更新时间轴设置`,
          { kind: 'project' },
          [{ op: 'replace_settings', settings }],
        ),
        onDropMediaAsset: ({ assetId, trackId, timeSeconds, mode }) => {
          const asset = mediaAssets.data?.items.find((candidate) => candidate.id === assetId);
          const track = current.document.tracks.find((candidate) => candidate.id === trackId);
          if (asset === undefined || track === undefined || track.locked || track.kind !== projectMediaAssetKind(asset)) return;
          addMediaAsset(asset, mode, { trackId, timeSeconds });
        },
      }}
      services={{
        onRenderPreview: (start, end) => renderPreview.mutate({
          rangeStartSeconds: start,
          rangeEndSeconds: end,
        }, {
          onSuccess: () => toast.info(t`已开始渲染入点到出点预览`),
        }),
        onClearRenderPreviews: () => clearRenderPreviews.mutate(undefined, {
          onSuccess: () => toast.success(t`时间轴预览文件已删除`),
        }),
        onCreateNestedSequence: (clipIds, name) => createNestedSequence.mutate({
          baseRevision: current.revision,
          name,
          clipIds,
        }, {
          onSuccess: ({ nested_project: nested }) => {
            toast.success(t`已创建嵌套序列「${nested.name}」`);
            openSequenceWorkspace(nested.id);
          },
        }),
        onOpenNestedSequence: openSequenceWorkspace,
        onRefreshNestedSequence: (clipId) => refreshNestedSequence.mutate({
          clipId,
          baseRevision: current.revision,
        }, {
          onSuccess: () => toast.info(t`已开始刷新嵌套序列`),
        }),
      }}
      history={{
        canRevertReview: latestAgentChangeGroup !== null && latestAgentChangeGroup.operations.length > 0,
        onRevertReview: revertAgentReview,
        canUndo: historyCommands.undo !== null,
        onUndo: undoEdit,
        canRedo: historyCommands.redo !== null,
        onRedo: redoEdit,
      }}
    />
  );
  const agentPanel = (
    <Suspense fallback={(
      <div className="p-3" role="status" aria-label={t`加载中`} aria-busy="true">
        <Skeleton className="h-20" />
      </div>
    )}>
    <AgentPanel
      draftMessage={agentDraft}
      onDraftChange={setAgentDraft}
      showHeader={false}
      session={agentSession.data ?? null}
      chat={agentChat}
      creatingSession={createAgentSession.isPending}
      selectedClipId={selectedClipId}
      onSend={sendToAgent}
      changeGroups={groups.data ?? []}
      readOnly={readOnly}
      agentReady={agentStatus.data?.configured === true}
      agentStatusPending={agentStatus.isPending}
      deliveryReady={currentDeliveryGate?.ready === true}
      deliveryGatePending={deliveryGatePending}
      externalExecutions={agentExternalExecutions}
      executionActionPending={cancelTask.isPending}
      onCancelExecution={cancelExecution}
      onRetryExecution={retryExecution}
      retryExecutionDisabled={isRetryExecutionDisabled}
      onOpenOutputs={() => void navigate(`/delivery?project=${encodeURIComponent(current.id)}`)}
      onOpenAgentSettings={() => void navigate('/settings?section=ai&item=model')}
      onOpenExternalUrl={nativeShell.openExternalUrl}
      confirming={appendAgentEntry.isPending || startRecording.isPending || exportProject.isPending}
      projectId={current.id}
      projectRevision={current.revision}
      canRevertReview={latestAgentChangeGroup !== null && latestAgentChangeGroup.operations.length > 0}
      onRevertReview={revertAgentReview}
      onNewSession={startNewAgentSession}
      onConfirmRecording={async (toolCallId, confirmation) => {
        if (confirmation.projectId !== current.id || confirmation.baseRevision !== current.revision) return;
        const job = await startRecording.mutateAsync({
          projectId: confirmation.projectId,
          expectedRevision: confirmation.baseRevision,
          clipIds: confirmation.clipIds,
        });
        agentInitiatedJobIds.current.add(job.job_id);
        await appendToolDecision(toolCallId, 'approved', t`允许 Agent 请求的录制操作。`);
        toast.success(t`录制任务已启动`, {
          action: { label: <Trans>查看任务</Trans>, onAction: () => setTaskDetailsOpen(true) },
        });
      }}
      onConfirmExport={async (toolCallId, confirmation) => {
        if (confirmation.projectId !== current.id
          || confirmation.baseRevision !== current.revision
          || deliveryGatePending
          || currentDeliveryGate?.ready !== true) return;
        const job = await exportProject.mutateAsync({
          projectId: confirmation.projectId,
          expectedRevision: confirmation.baseRevision,
        });
        agentInitiatedJobIds.current.add(job.job_id);
        await appendToolDecision(toolCallId, 'approved', t`允许 Agent 请求的导出操作。`);
        toast.success(t`导出任务已启动`, {
          action: { label: <Trans>查看任务</Trans>, onAction: () => setTaskDetailsOpen(true) },
        });
      }}
      onRejectConfirmation={async (toolCallId) => {
        await appendToolDecision(toolCallId, 'rejected', t`拒绝这次外部执行请求。`);
      }}
      onAcceptDelivery={(groupId) => appendToolDecision(
        deliveryDecisionToolCallId(groupId),
        'approved',
        t`已接受这组 Agent 修改。`,
      )}
      onReturnDelivery={async (groupId, feedback, agentSelectedClipId) => {
        await appendToolDecision(
          deliveryDecisionToolCallId(groupId),
          'rejected',
          t`已退回这组 Agent 修改。修改意见：${feedback}`,
        );
        await sendToAgent(t`退回修改意见：${feedback}`, agentSelectedClipId);
      }}
      onDirectEdit={(groupId, agentSelectedClipId) => {
        const clipId = agentSelectedClipId ?? allClips[0]?.id ?? null;
        setSelectedClipIds(clipId === null ? [] : [clipId]);
        if (clipId !== null) workspaceDock.current?.showPanel('inspector');
        return appendToolDecision(
          deliveryDecisionToolCallId(groupId),
          'rejected',
          t`我已接管这组 Agent 修改，改为手动编辑。`,
        );
      }}
    />
    </Suspense>
  );
  const mixerPanel = (
    <AudioTrackMixer
      tracks={current.document.tracks}
      storyTrackId={current.document.story_track_id}
      timelineTimeSeconds={transportTimeSeconds}
      durationSeconds={current.document.duration_seconds}
      fps={current.document.fps}
      playing={playing}
      readOnly={readOnly}
      showHeader={false}
      onReplaceTrack={(track) => mutate(
        `混音轨 ${track.name}`,
        { kind: 'track', track_id: track.id },
        [{ op: 'replace_track', track_id: track.id, track }],
      )}
    />
  );
  const inspectorPanel = (
    <section className="h-full min-h-0 overflow-y-auto p-3" aria-label={t`片段属性`}>
        <ClipInspector
          cameraPreview={selected?.clip.capture_intent != null
            ? <ClipCameraInspection projectId={current.id} revision={current.revision} clipId={selected.clip.id}
                sourceTimeSeconds={clipSourceTimeAtLocalTime(selected.clip, transportTimeSeconds - selected.clip.placement.start)}
                playing={playing} seekRevision={seekRevision}
                sourceRange={{ start: selected.clip.placement.source_in, end: selected.clip.placement.source_out }}
                onSourceTimeChange={(seconds) => seekTimeline(selected.clip.placement.start + clipLocalTimeAtSourceTime(selected.clip, seconds))} />
            : null}
          selected={selected}
          readOnly={readOnly || selected?.track.locked === true}
          timelineTimeSeconds={transportTimeSeconds}
          fps={current.document.fps}
          onSeek={seekTimeline}
          onDelete={deleteClipById}
          onReplace={(clip) => {
            const track = selected?.track ?? null;
            const currentClip = track?.clips.find((candidate) => candidate.id === clip.id);
            if (track === null || track.locked || currentClip === undefined || sameTimelineClip(currentClip, clip)) return;
            if (track.id === current.document.story_track_id) {
              mutateTrackClipUpdates([{ trackId: track.id, clips: trimRippleClip(track.clips, clip) }]);
            } else {
              mutate(
                `修改 ${clip.name}`,
                { kind: 'track', track_id: track?.id ?? current.document.story_track_id },
                [{ op: 'replace_clip', clip_id: clip.id, clip }],
              );
            }
          }}
        />
    </section>
  );
  const panelLabels: Readonly<Record<ProjectWorkspacePanel, string>> = {
    project: t`项目素材`,
    program: t`成片预览`,
    source: t`源预览`,
    tactical: t`战术示意`,
    timeline: t`时间轴`,
    inspector: t`片段属性`,
    agent: t`Agent`,
    mixer: t`音轨混音器`,
  };
  const dockPanels = {
    inspector: inspectorPanel,
    program: programPanel,
    tactical: tacticalPanel,
    timeline: timelinePanel,
    agent: agentPanel,
    mixer: mixerPanel,
  } as const;
  const activeExecutions = externalExecutions.filter(activityIsActive);

  return (
    <ProjectWorkspaceLayoutProvider key={current.id} projectId={current.id}>
    <Page
      className="review-workbench"
      scroll={false}
      toolbar={(
        <header className="flex min-h-[var(--h-topbar)] flex-none items-center gap-2 border-b border-divider bg-bg px-3 py-1.5 lg:gap-2.5">
          <div className="flex min-w-0 flex-1 items-center gap-2 lg:gap-2.5">
            <Button
              size="sm"
              variant="ghost"
              type="button"
              data-window-no-drag
              title={t`返回作品列表`}
              className="flex-none gap-1 px-2 text-neutral-700"
              onClick={() => void navigate('/projects')}
            >
              <ChevronLeft className="size-4" strokeWidth={1.6} aria-hidden="true" />
              <span className="max-lg:sr-only"><Trans>作品</Trans></span>
            </Button>
            <span className="h-4 w-px flex-none bg-divider" aria-hidden="true" />
            <h1 title={current.name} className="min-w-0 shrink truncate text-md font-semibold leading-5">
              <Button
                variant="ghost"
                size="xs"
                data-window-no-drag
                disabled={readOnly}
                title={readOnly ? t`Agent 正在编辑，完成后才能重命名` : t`点击重命名作品`}
                className="h-auto max-w-full justify-start truncate rounded-sm border-0 px-1 py-0.5 text-left text-md font-semibold leading-5 text-text hover:not-disabled:bg-action-hover active:not-disabled:bg-action-pressed disabled:no-underline"
                onClick={openRenameProject}
              >
                {current.name}
              </Button>
            </h1>
            <div className="flex flex-none items-center gap-1.5 text-xs tabular-nums">
              <span className="whitespace-nowrap rounded-sm border border-divider/80 bg-surface-chrome px-1.5 py-0.5 font-medium leading-4 text-neutral-600">
                <Trans>第 {current.revision} 版</Trans>
              </span>
              {deliveryGatePending ? (
                <span className="inline-flex items-center gap-1 whitespace-nowrap rounded-sm border border-divider/80 bg-surface-chrome px-2 py-0.5 leading-4 text-neutral-600">
                  <LoaderCircle className="size-3.5 flex-none animate-spin" strokeWidth={1.6} aria-hidden="true" />
                  <span><Trans>检查素材</Trans></span>
                </span>
              ) : deliveryGate.error !== null ? (
                <span className="inline-flex items-center whitespace-nowrap rounded-sm border border-warn-border bg-warn-surface px-2 py-0.5 font-medium leading-4 text-warn-text">
                  <Trans>素材状态暂时不可用</Trans>
                </span>
              ) : currentDeliveryGate?.ready === true ? (
                <span className="inline-flex items-center gap-1 whitespace-nowrap rounded-sm border border-ok-border bg-ok-surface px-2 py-0.5 font-medium leading-4 text-ok-text">
                  <CheckCircle2 className="size-3.5 flex-none" strokeWidth={1.75} aria-hidden="true" />
                  <span><Trans>素材就绪</Trans></span>
                </span>
              ) : timelineEmpty ? (
                <span className="inline-flex items-center gap-1 whitespace-nowrap rounded-sm border border-divider/80 bg-surface-chrome px-2 py-0.5 leading-4 text-neutral-600">
                  <CircleAlert className="size-3.5 flex-none" strokeWidth={1.6} aria-hidden="true" />
                  <span><Trans>时间线还没有片段</Trans></span>
                </span>
              ) : blockedClips.length > 0 ? (
                <Button
                  size="xs"
                  variant="ghost"
                  type="button"
                  data-window-no-drag
                  title={t`定位未就绪片段`}
                  aria-label={t`定位 ${blockedClips.length} 个未就绪片段`}
                  className="h-6 gap-1 rounded-sm border border-warn-border bg-warn-surface px-2 text-xs font-medium leading-4 text-warn-text hover:not-disabled:bg-warn-border/25 active:not-disabled:bg-warn-border/40"
                  onClick={locateBlockedClips}
                >
                  <CircleAlert className="size-3.5 flex-none" strokeWidth={1.75} aria-hidden="true" />
                  <span className="tabular-nums"><Trans>{deliveryBlockers.length} 个素材未就绪</Trans></span>
                </Button>
              ) : (
                <span className="inline-flex items-center gap-1 whitespace-nowrap rounded-sm border border-warn-border bg-warn-surface px-2 py-0.5 font-medium leading-4 text-warn-text">
                  <CircleAlert className="size-3.5 flex-none" strokeWidth={1.75} aria-hidden="true" />
                  <span className="tabular-nums"><Trans>{deliveryBlockers.length} 个素材未就绪</Trans></span>
                </span>
              )}
              {readOnly ? (
                <span className="hidden whitespace-nowrap rounded-sm border border-warn-border bg-warn-surface px-2 py-0.5 font-medium leading-4 text-warn-text xl:inline-flex">
                  <Trans>Agent 编辑中 · 只读</Trans>
                </span>
              ) : null}
            </div>
          </div>
          <div className="ml-auto flex flex-none items-center justify-end gap-1.5">
            {pendingAgentReviewGroup === null ? null : (
              <Button size="sm" variant="secondary" onClick={() => workspaceDock.current?.showPanel('agent')}>
                <Trans>审阅 Agent 修改</Trans>
              </Button>
            )}
            {activeExecutions.length > 0 ? (
              <Button size="sm" variant="ghost" className="gap-1.5" onClick={() => setTaskDetailsOpen(true)}>
                <LoaderCircle className="size-3.5 animate-spin" aria-hidden="true" />
                <Trans>作品任务 {activeExecutions.length}</Trans>
              </Button>
            ) : null}
            <div className="flex flex-none items-center gap-1">
              <ProjectWorkspaceLayoutMenu labels={panelLabels} />
              <Button
                size="sm"
                variant="ghost"
                title={t`Agent`}
                className="gap-1.5 max-lg:px-2"
                onClick={() => workspaceDock.current?.showPanel('agent')}
              >
                <Sparkles className="size-4" aria-hidden="true" />
                <span className="max-lg:sr-only"><Trans>Agent</Trans></span>
              </Button>
              <span data-window-no-drag>
                <OverflowMenu
                  label={t`更多作品操作`}
                  triggerLabel={<MoreHorizontal className="size-4" aria-hidden="true" />}
                  iconOnly
                  align="end"
                  triggerClassName="h-[var(--h-ctl-sm)] rounded-sm hover:bg-action-hover"
                  items={[
                    { id: 'tasks', label: t`作品任务`, onSelect: () => setTaskDetailsOpen(true) },
                    { id: 'outputs', label: t`查看成品`, onSelect: () => void navigate(`/delivery?project=${encodeURIComponent(current.id)}`) },
                    {
                      id: 'rename',
                      label: t`重命名作品…`,
                      separatorBefore: true,
                      disabled: readOnly,
                      disabledReason: readOnly ? t`Agent 正在编辑` : undefined,
                      onSelect: openRenameProject,
                    },
                    {
                      id: 'import',
                      label: t`导入 OTIO / XML / EDL…`,
                      separatorBefore: true,
                      disabled: readOnly || !nativeShell.available,
                      disabledReason: readOnly ? t`Agent 正在编辑` : !nativeShell.available ? t`仅桌面端支持` : undefined,
                      onSelect: () => void importInterchange().catch((error: unknown) => toast.error(t`时间轴互换文件导入失败`, { description: dataErrorMessage(error) ?? undefined })),
                    },
                    {
                      id: 'export-otio',
                      label: t`导出 OpenTimelineIO…`,
                      disabled: readOnly || !nativeShell.available,
                      disabledReason: readOnly ? t`Agent 正在编辑` : !nativeShell.available ? t`仅桌面端支持` : undefined,
                      onSelect: () => void exportInterchange('otio').catch((error: unknown) => toast.error(t`时间轴互换文件导出失败`, { description: dataErrorMessage(error) ?? undefined })),
                    },
                    {
                      id: 'export-xml',
                      label: t`导出 Final Cut Pro XML…`,
                      disabled: readOnly || !nativeShell.available,
                      disabledReason: readOnly ? t`Agent 正在编辑` : !nativeShell.available ? t`仅桌面端支持` : undefined,
                      onSelect: () => void exportInterchange('xml').catch((error: unknown) => toast.error(t`时间轴互换文件导出失败`, { description: dataErrorMessage(error) ?? undefined })),
                    },
                    {
                      id: 'export-edl',
                      label: t`导出 CMX3600 EDL…`,
                      disabled: readOnly || !nativeShell.available,
                      disabledReason: readOnly ? t`Agent 正在编辑` : !nativeShell.available ? t`仅桌面端支持` : undefined,
                      onSelect: () => void exportInterchange('edl').catch((error: unknown) => toast.error(t`时间轴互换文件导出失败`, { description: dataErrorMessage(error) ?? undefined })),
                    },
                    {
                      id: 'delete-project',
                      label: t`删除作品…`,
                      tone: 'destructive',
                      separatorBefore: true,
                      disabled: readOnly || deleteProject.isPending,
                      disabledReason: readOnly ? t`Agent 正在编辑` : undefined,
                      onSelect: () => {
                        deleteProject.reset();
                        setDeleteDialogOpen(true);
                      },
                    },
                  ]}
                />
              </span>
            </div>
            <span className="mx-0.5 h-5 w-px flex-none bg-divider" aria-hidden="true" />
            <div className="flex flex-none items-center gap-1.5">
              <Button size="sm" variant={recordableClipIds.length > 0 ? 'primary' : 'secondary'}
                type="button"
                data-window-no-drag
                title={t`录制缺失片段`}
                className="gap-1.5 max-sm:px-2"
                disabled={recordDisabledReason !== undefined}
                disabledReason={recordDisabledReason}
                onClick={() => {
                  startRecording.reset();
                  setExternalConfirm({ kind: 'recording', clipIds: recordableClipIds });
                }}
              >
                <Video className="size-4" aria-hidden="true" />
                <span className="max-sm:sr-only"><Trans>录制缺失片段</Trans></span>
              </Button>
              <Button size="sm" variant={currentDeliveryGate?.ready === true ? 'primary' : 'secondary'}
                type="button"
                data-window-no-drag
                className="gap-1.5"
                disabled={exportDisabledReason !== undefined}
                disabledReason={exportDisabledReason}
                onClick={() => {
                  exportProject.reset();
                  setExternalConfirm({
                    kind: 'export',
                    draft: { encoder: 'auto', quality: 80, sourceRange: hasExportRange ? 'in_out' : 'sequence' },
                  });
                }}
              >
                <Download className="size-4" aria-hidden="true" />
                <Trans>导出成片</Trans>
              </Button>
            </div>
          </div>
        </header>
      )}
    >
      <ProjectSequenceTabs
        ids={sequenceTabIds}
        activeId={current.id}
        projects={projects.data ?? []}
        onOpen={openSequenceWorkspace}
        onClose={closeSequenceWorkspace}
      />
      {renderMediaWorkspace((mediaPanels) => (
        <ProjectWorkspaceDock
          ref={workspaceDock}
          projectId={current.id}
          panels={{ ...dockPanels, ...mediaPanels }}
          labels={panelLabels}
          onPanelVisibilityChange={handlePanelVisibilityChange}
        />
      ))}
      <Dialog
        open={pendingFitEdit !== null}
        title={<Trans>两个选段时长不同</Trans>}
        confirmLabel={<Trans>应用四点编辑</Trans>}
        confirmDisabled={pendingFitResolution === null}
        onConfirm={() => {
          if (pendingFitEdit === null || pendingFitResolution === null) return;
          const edit = pendingFitEdit;
          setPendingFitEdit(null);
          addMediaAsset(edit.asset, edit.mode, undefined, edit.sourceRange, edit.sourcePatch, sourceFitMode);
        }}
        onClose={() => setPendingFitEdit(null)}
      >
        <p className="mb-3"><Trans>素材选段与时间线选段长度不同，请选择处理方式。</Trans></p>
        <div className="space-y-2">
          {([
            ['fit_to_fill', t`更改片段速度（Fit to Fill）`],
            ['trim_head', t`裁切片段头部（左侧）`],
            ['trim_tail', t`裁切片段尾部（右侧）`],
            ['ignore_sequence_in', t`忽略时间线入点`],
            ['ignore_sequence_out', t`忽略时间线出点`],
          ] as const).map(([mode, label]) => {
            const available = pendingFitEdit !== null && exportRangeStart !== null && exportRangeEnd !== null
              && resolveSourceMediaFit({
                sourceRange: pendingFitEdit.sourceRange,
                sequenceRange: { start: exportRangeStart, end: exportRangeEnd },
                mediaDuration: mediaAssetEditDuration(pendingFitEdit.asset) ?? 0,
                mode,
              }) !== null;
            const selected = sourceFitMode === mode;
            return (
              <Surface
                key={mode}
                asChild
                interactive={available}
                selected={selected}
              >
                <label
                  className={cn(
                    'flex items-center gap-2 rounded-sm px-3 py-2 text-xs focus-within:outline focus-within:outline-2 focus-within:outline-accent',
                    !available && 'cursor-not-allowed opacity-45',
                  )}
                >
                  <input
                    type="radio"
                    name="source-fit-mode"
                    value={mode}
                    checked={selected}
                    disabled={!available}
                    className="sr-only"
                    onChange={() => setSourceFitMode(mode)}
                  />
                  <span
                    aria-hidden="true"
                    className={cn(
                      'grid size-3.5 flex-none place-items-center rounded-full border',
                      selected ? 'border-accent' : 'border-neutral-400',
                    )}
                  >
                    {selected ? <span className="size-2 rounded-full bg-accent" /> : null}
                  </span>
                  <span>{label}</span>
                </label>
              </Surface>
            );
          })}
        </div>
      </Dialog>
      <RecordingConfirmDialog
        projectId={current.id}
        revision={current.revision}
        open={externalConfirm?.kind === 'recording'}
        clips={externalConfirm?.kind === 'recording'
          ? externalConfirm.clipIds.flatMap((clipId) => clipById.get(clipId) ?? [])
          : []}
        selectedClipIds={selectedClipIds}
        busy={startRecording.isPending}
        error={startRecording.error === null ? null : dataErrorMessage(startRecording.error) ?? t`启动录制失败，请检查录制环境后重试。`}
        confirmDisabled={deliveryGatePending
          || externalConfirm?.kind !== 'recording'
          || externalConfirm.clipIds.some((clipId) => !recordableClipIds.includes(clipId))
          || startRecording.isPending}
        confirmDisabledReason={deliveryGatePending ? t`正在检查交付状态` : undefined}
        onConfirm={(clipIds) => {
          if (deliveryGatePending || startRecording.isPending || clipIds.some((clipId) => !recordableClipIds.includes(clipId))) return;
          void startRecording.mutateAsync({ projectId: current.id, expectedRevision: current.revision, clipIds: [...clipIds] })
            .then(() => {
              setExternalConfirm(null);
              toast.success(t`录制任务已启动`, {
                description: t`可在「作品任务」里查看进度与结果。`,
                action: { label: <Trans>查看任务</Trans>, onAction: () => setTaskDetailsOpen(true) },
              });
            }, () => undefined);
        }}
        onClose={() => {
          if (startRecording.isPending) return;
          startRecording.reset();
          setExternalConfirm(null);
        }}
      />
      <Dialog
        open={externalConfirm?.kind === 'export'}
        title={<Trans>导出设置</Trans>}
        confirmLabel={<Trans>开始导出</Trans>}
        busy={exportProject.isPending}
        confirmDisabled={deliveryGatePending
          || currentDeliveryGate?.ready !== true
          || externalConfirm?.kind !== 'export'
          || (externalConfirm.draft.sourceRange === 'in_out' && !hasExportRange)
          || exportProject.isPending}
        confirmDisabledReason={deliveryGatePending
          ? t`正在检查交付状态`
          : currentDeliveryGate?.ready !== true
            ? t`时间线仍有未就绪素材`
            : externalConfirm?.kind === 'export' && externalConfirm.draft.sourceRange === 'in_out' && !hasExportRange
              ? t`请先在时间轴上设置有效的入点和出点`
              : undefined}
        onConfirm={() => {
          if (deliveryGatePending || exportProject.isPending || currentDeliveryGate?.ready !== true || externalConfirm?.kind !== 'export') return;
          const draft = externalConfirm.draft;
          if (draft.sourceRange === 'in_out' && !hasExportRange) return;
          void exportProject.mutateAsync({
            projectId: current.id,
            expectedRevision: current.revision,
            encoder: draft.encoder,
            quality: draft.quality,
            ...(draft.sourceRange === 'in_out' && exportRangeStart !== null && exportRangeEnd !== null
              ? { rangeStartSeconds: exportRangeStart, rangeEndSeconds: exportRangeEnd }
              : {}),
          }).then(() => {
            setExternalConfirm(null);
            toast.success(t`导出任务已启动`, {
              description: t`可在「作品任务」里查看进度，完成后可在成品文件中查看。`,
              action: { label: <Trans>查看任务</Trans>, onAction: () => setTaskDetailsOpen(true) },
            });
          }, () => undefined);
        }}
        onClose={() => {
          if (exportProject.isPending) return;
          exportProject.reset();
          setExternalConfirm(null);
        }}
      >
        {externalConfirm?.kind !== 'export' ? <span /> : (
          <div className="space-y-4 text-sm">
            <section className="grid grid-cols-[112px_minmax(0,1fr)] gap-x-3 gap-y-2 border-b border-divider pb-4">
              <span className="text-neutral-500"><Trans>格式</Trans></span>
              <strong className="font-medium">H.264 · MP4</strong>
              <span className="text-neutral-500"><Trans>序列</Trans></span>
              <span className="font-mono">{current.document.width}×{current.document.height} · {current.document.fps} fps</span>
            </section>
            <label className="grid grid-cols-[112px_minmax(0,1fr)] items-center gap-3">
              <Trans>编码性能</Trans>
              <NativeSelect
                aria-label={t`编码性能`}
                disabled={exportProject.isPending}
                value={externalConfirm.draft.encoder}
                onChange={(event) => setExternalConfirm({
                  kind: 'export',
                  draft: { ...externalConfirm.draft, encoder: event.currentTarget.value as ProjectExportDraft['encoder'] },
                })}
              >
                <option value="auto"><Trans>自动（硬件优先，软件回退）</Trans></option>
                <option value="libopenh264"><Trans>软件编码</Trans></option>
              </NativeSelect>
            </label>
            <label className="grid grid-cols-[112px_minmax(0,1fr)_44px] items-center gap-3">
              <Trans>质量</Trans>
              <input
                type="range"
                min={1}
                max={100}
                step={1}
                disabled={exportProject.isPending}
                className="min-w-0 accent-accent"
                aria-label={t`导出质量`}
                aria-describedby="export-quality-help"
                value={externalConfirm.draft.quality}
                onChange={(event) => setExternalConfirm({
                  kind: 'export',
                  draft: { ...externalConfirm.draft, quality: event.currentTarget.valueAsNumber },
                })}
              />
              <span className="text-right font-mono">{externalConfirm.draft.quality}</span>
            </label>
            <label className="grid grid-cols-[112px_minmax(0,1fr)] items-center gap-3">
              <Trans>源范围</Trans>
              <NativeSelect
                aria-label={t`导出源范围`}
                aria-describedby={!hasExportRange ? 'export-range-help' : undefined}
                disabled={exportProject.isPending}
                value={externalConfirm.draft.sourceRange}
                onChange={(event) => setExternalConfirm({
                  kind: 'export',
                  draft: { ...externalConfirm.draft, sourceRange: event.currentTarget.value as ProjectExportDraft['sourceRange'] },
                })}
              >
                <option value="sequence"><Trans>完整序列</Trans> · {formatMillisecondTimecode(current.document.duration_seconds)}</option>
                <option value="in_out" disabled={!hasExportRange}>
                  <Trans>序列入点到出点</Trans>{!hasExportRange || exportRangeStart === null || exportRangeEnd === null
                    ? ''
                    : ` · ${formatMillisecondTimecode(exportRangeStart)}–${formatMillisecondTimecode(exportRangeEnd)}`}
                </option>
              </NativeSelect>
            </label>
            {!hasExportRange ? <p id="export-range-help" className="text-base text-neutral-600"><Trans>要导出部分序列，请先在时间轴上用 I 和 O 设置入点、出点。</Trans></p> : null}
            <p id="export-quality-help" className="text-base text-neutral-600"><Trans>质量越高，画质越好，文件通常越大。</Trans></p>
            {exportProject.error === null ? null : (
              <Alert variant="danger" onDismiss={() => exportProject.reset()}>
                {dataErrorMessage(exportProject.error) ?? t`启动导出失败，请检查编码环境和交付状态后重试。`}
              </Alert>
            )}
          </div>
        )}
      </Dialog>
      <Dialog
        open={renameDialogOpen}
        title={<Trans>重命名作品</Trans>}
        confirmLabel={<Trans>保存名称</Trans>}
        busy={apply.isPending}
        confirmDisabled={renameProjectDisabledReason !== undefined}
        confirmDisabledReason={renameProjectDisabledReason}
        onConfirm={confirmRenameProject}
        onClose={() => {
          if (apply.isPending) return;
          setRenameDialogOpen(false);
        }}
      >
        <div className="flex flex-col gap-3">
          <label className="flex flex-col gap-1.5 text-sm">
            <span className="text-xs text-neutral-600"><Trans>作品名称</Trans></span>
            <Input
              autoFocus
              size="md"
              ground="bg"
              maxLength={120}
              disabled={apply.isPending}
              aria-label={t`作品名称`}
              value={renameDraft}
              onChange={(event) => setRenameDraft(event.currentTarget.value)}
              onKeyDown={(event) => {
                if (event.key === 'Enter' && !event.nativeEvent.isComposing) {
                  event.preventDefault();
                  confirmRenameProject();
                }
              }}
            />
          </label>
          {apply.error === null ? null : (
            <Alert variant="danger" action={{ label: <Trans>重试</Trans>, onAction: confirmRenameProject, disabled: apply.isPending }}>
              {dataErrorMessage(apply.error) ?? t`没能重命名作品，请重试。`}
            </Alert>
          )}
        </div>
      </Dialog>
      <Dialog
        open={deleteDialogOpen}
        tone="destructive"
        title={<Trans>删除这个作品？</Trans>}
        confirmLabel={<Trans>删除作品</Trans>}
        busy={deleteProject.isPending}
        onConfirm={confirmDeleteProject}
        onClose={() => {
          if (deleteProject.isPending) return;
          deleteProject.reset();
          setDeleteDialogOpen(false);
        }}
      >
        <div className="flex flex-col gap-3">
          <p className="break-words leading-normal">
            <Trans>「{current.name}」及其时间轴编辑记录会被永久删除，无法恢复。</Trans>
          </p>
          {deleteProject.error === null ? null : (
            <Alert variant="danger" action={{ label: <Trans>重试</Trans>, onAction: confirmDeleteProject, disabled: deleteProject.isPending }}>
              {dataErrorMessage(deleteProject.error) ?? t`没能删除作品，请重试。`}
            </Alert>
          )}
        </div>
      </Dialog>
      <Drawer
        open={taskDetailsOpen}
        title={<Trans>作品任务</Trans>}
        description={current.name}
        width="standard"
        onClose={() => setTaskDetailsOpen(false)}
        footer={
          <Button asChild variant="secondary" size="sm" block>
            <RouteLink to="/tasks" className="no-underline" onClick={() => setTaskDetailsOpen(false)}>
              <Trans>查看全部任务</Trans>
            </RouteLink>
          </Button>
        }
      >
        <div className="space-y-4">
          {externalExecutions.map((execution) => (
            <ProjectExecutionCard
              key={execution.id}
              execution={execution}
              pending={cancelTask.isPending}
              onCancel={cancelExecution}
              onOpenOutputs={() => void navigate(`/delivery?project=${encodeURIComponent(current.id)}`)}
              retryDisabled={isRetryExecutionDisabled(execution)}
              retryDisabledReason={execution.kind === 'recording' ? recordDisabledReason : exportDisabledReason}
              onRetry={retryExecution}
            />
          ))}
          {projectTasks.isError ? <Alert variant="danger" action={{ label: <Trans>重新加载</Trans>, onAction: () => void projectTasks.refetch() }}><Trans>无法读取作品任务。</Trans></Alert>
            : externalExecutions.length === 0 ? <p className="text-sm text-neutral-600">{projectTasks.isPending ? <Trans>正在读取任务…</Trans> : <Trans>此作品尚无录制或导出任务。</Trans>}</p> : null}
        </div>
      </Drawer>
      {visibleMutationError === null ? null : (
        <Alert
          /* Floats over the dock so a failed edit never reflows the timeline
             the user is working in. */
          className="fixed left-1/2 top-[calc(var(--h-titlebar)+var(--h-topbar)+0.5rem)] z-30 w-[min(40rem,calc(100%-2rem))] -translate-x-1/2 shadow-[var(--shadow-lg)]"
          variant="danger"
          detail={mutationErrorDetail ?? <Trans>检查作品版本、录制环境和交付状态后重试。</Trans>}
          onDismiss={resetAllMutationErrors}
        >
          <Trans>操作没有完成</Trans>
        </Alert>
      )}
      {visibleMutationError !== null || visibleQueryError === null ? null : (
        <Alert
          className="fixed left-1/2 top-[calc(var(--h-titlebar)+var(--h-topbar)+0.5rem)] z-30 w-[min(40rem,calc(100%-2rem))] -translate-x-1/2 shadow-[var(--shadow-lg)]"
          variant="warning"
          detail={queryErrorDetail ?? <Trans>部分作品状态暂时无法读取，可以重试加载。</Trans>}
          action={{ label: <Trans>重新加载</Trans>, onAction: retryFailedQueries }}
          onDismiss={() => setDismissedQueryErrorKey(queryErrorKey)}
        >
          <Trans>作品状态读取失败</Trans>
        </Alert>
      )}
    </Page>
    </ProjectWorkspaceLayoutProvider>
  );
}

function ProjectSequenceTabs({ ids, activeId, projects, onOpen, onClose }: {
  readonly ids: readonly string[];
  readonly activeId: string;
  readonly projects: readonly Project[];
  readonly onOpen: (id: string) => void;
  readonly onClose: (id: string) => void;
}) {
  if (ids.length < 2) return null;
  const projectById = new Map(projects.map((project) => [project.id, project] as const));
  return (
    <nav className="flex h-8 flex-none items-end overflow-x-auto border-b border-divider bg-neutral-50 px-2" aria-label={t`打开的序列`}>
      {ids.map((id) => {
        const item = projectById.get(id);
        const active = id === activeId;
        return (
          <span key={id} className={cn(
            'flex h-7 min-w-28 max-w-56 items-center border-x border-t px-2 text-xs',
            active ? 'border-divider bg-bg font-semibold text-text' : 'border-transparent text-neutral-500 hover:bg-neutral-100',
          )}>
            <Button
              variant="ghost"
              size="xs"
              title={item?.name ?? id}
              className="h-full min-w-0 flex-1 justify-start rounded-none border-0 px-0 text-left text-inherit hover:not-disabled:bg-transparent active:not-disabled:bg-transparent"
              aria-current={active ? 'page' : undefined}
              onClick={() => onOpen(id)}
            >
              <span className="truncate">{item?.name ?? id}</span>
            </Button>
            <Button
              variant="ghost"
              size="xs"
              icon
              className="ml-1 rounded-sm hover:not-disabled:bg-neutral-200"
              aria-label={t`关闭序列 ${item?.name ?? id}`}
              onClick={() => onClose(id)}
            >
              <X className="size-3" aria-hidden="true" />
            </Button>
          </span>
        );
      })}
    </nav>
  );
}

const TacticalPreview = memo(function TacticalPreview({ selected, timelineTimeSeconds, showHeader = true }: {
  readonly selected: TimelineClip | null;
  readonly timelineTimeSeconds: number;
  readonly showHeader?: boolean;
}) {
  const intent = selected?.capture_intent ?? null;
  const demo = useDemo(intent?.demo_id ?? null);
  const mapName = demo.data?.map_name ?? null;
  const radar = useMapRadarOverview(mapName);
  const replay = useMatchReplay(intent?.demo_id ?? null, { enabled: intent !== null });
  const shell = useNativeShell();
  const radarSrc = radar.data?.image_url === null || radar.data?.image_url === undefined
    ? null
    : shell.mediaSrc(radar.data.image_url);
  const bounds = useMemo(
    () => intent === null ? null : { startTick: intent.start_tick, endTick: intent.end_tick },
    [intent],
  );
  const replaySlice = useMemo(() => sliceReplay(replay.data, bounds), [bounds, replay.data]);
  const transportDemoTick = selected === null || replaySlice === null
    ? null
    : clipDemoTickAtTimelineTime(selected, timelineTimeSeconds, replaySlice.tickRate);
  const currentTick = replaySlice === null || transportDemoTick === null
    ? null
    : clampTick(transportDemoTick, replaySlice);
  const frameIndex = replaySlice === null
    ? -1
    : frameIndexAtTick(replaySlice.frames, currentTick ?? replaySlice.startTick);
  const presentedReplayTick = replaySlice === null
    ? null
    : replaySlice.frames[frameIndex]?.tick ?? replaySlice.startTick;
  const tracks = useMemo(
    () => replaySlice === null ? [] : buildPlayerTracks(replaySlice.frames, frameIndex).paths,
    [frameIndex, replaySlice],
  );
  const markers = useMemo(
    () => replaySlice === null || frameIndex < 0 ? [] : playerMarkers(replaySlice.frames[frameIndex] ?? null),
    [frameIndex, replaySlice],
  );
  const candidate = useMemo<TacticalScene | null>(() => {
    if (
      selected === null
      || intent === null
      || mapName === null
      || radarSrc === null
      || presentedReplayTick === null
      || demo.isPending
      || radar.isPending
      || replay.isPending
    ) return null;
    return {
      sceneKey: `${selected.id}:${presentedReplayTick}`,
      mapName,
      radarSrc,
      transform: radar.data?.transform,
      label: t`${selected.name} 战术示意`,
      selectedPlayerId: intent.player_id,
      // A decoded radar remains useful even when this clip has no replay path;
      // empty overlays must not tear down the basemap while scrubbing.
      status: 'ready',
      tracks,
      markers,
      bomb: replaySlice?.frames[frameIndex]?.bomb ?? null,
      tick: presentedReplayTick,
    };
  }, [demo.isPending, intent, mapName, markers, presentedReplayTick, radar.data?.transform, radar.isPending, radarSrc, replay.isPending, replaySlice, frameIndex, selected, tracks]);
  const [displayed, setDisplayed] = useState<TacticalScene | null>(null);
  const [mountedRadarSources, setMountedRadarSources] = useState<readonly string[]>([]);
  const [failedRadarSources, setFailedRadarSources] = useState<readonly string[]>([]);
  // Why no scene can be built for this clip, once every query has settled.
  // Each of these used to leave the pulsing placeholder up for ever.
  const unavailableReason = intent === null
    ? null
    : demo.isError || (!demo.isPending && mapName === null)
      ? t`这段素材没有可用的地图上下文`
      : radar.isError || (!radar.isPending && radarSrc === null)
        ? t`没有 ${mapName ?? ''} 的雷达图`
        : radarSrc !== null && failedRadarSources.includes(radarSrc)
          ? t`雷达图没能加载`
          : replay.isError || (!replay.isPending && replaySlice === null)
            ? t`这段素材在 Demo 里没有可用的回放数据`
            : null;
  const mountedRadarSourcesRef = useRef(new Set<string>());
  const readyRadarSourcesRef = useRef(new Set<string>());
  const pendingRadarScenesRef = useRef(new Map<string, TacticalScene>());
  const selectedSceneKeyRef = useRef(candidate?.sceneKey ?? null);
  // oxlint-disable-next-line react/refs -- latest-value ref for handlers and effects; render does not read it
  selectedSceneKeyRef.current = candidate?.sceneKey ?? null;

  useLayoutEffect(() => {
    if (
      candidate !== null
      && readyRadarSourcesRef.current.has(candidate.radarSrc)
      && displayed?.sceneKey !== candidate.sceneKey
    ) setDisplayed(candidate);
  }, [candidate, displayed?.sceneKey]);

  useEffect(() => {
    if (selected === null || intent === null) {
      // oxlint-disable-next-line react/set-state-in-effect -- clears the displayed scene when nothing is selected
      setDisplayed(null);
      return undefined;
    }
    if (mapName === null) return undefined;
    if (candidate === null) return undefined;
    if (mountedRadarSourcesRef.current.has(candidate.radarSrc)) {
      pendingRadarScenesRef.current.set(candidate.radarSrc, candidate);
      return undefined;
    }
    let cancelled = false;
    void preloadRadarImage(candidate.radarSrc)
      .catch(() => undefined)
      .then(() => {
        if (cancelled) return;
        pendingRadarScenesRef.current.set(candidate.radarSrc, candidate);
        if (mountedRadarSourcesRef.current.has(candidate.radarSrc)) {
          if (selectedSceneKeyRef.current === candidate.sceneKey) setDisplayed(candidate);
          return;
        }
        mountedRadarSourcesRef.current.add(candidate.radarSrc);
        setMountedRadarSources((current) => [...current, candidate.radarSrc]);
      });
    return () => {
      cancelled = true;
    };
  }, [candidate, intent, mapName, selected]);
  const renderTacticalLayers = useCallback((projection: MapCanvasProjection) => displayed === null ? null : (
    <>
      <PathLayer projection={projection} paths={displayed.tracks} selectedPlayerId={displayed.selectedPlayerId} />
      {displayed.bomb === null ? null : <ReplayBombMarker projection={projection} bomb={displayed.bomb} />}
      <PlayerLayer projection={projection} markers={displayed.markers} selectedPlayerId={displayed.selectedPlayerId} />
    </>
  ), [displayed]);

  return (
    <section className="flex min-h-0 min-w-0 flex-col overflow-hidden bg-bg" aria-label={t`战术示意`}>
      {showHeader ? <header className="flex h-[var(--h-ctl-md)] flex-none items-center border-b border-divider bg-bg px-4 text-xs font-semibold text-text">
        <Trans>战术示意</Trans>
      </header> : null}
      {selected === null || intent === null ? (
        <div className="grid min-h-0 flex-1 place-items-center px-5 text-center text-sm text-neutral-600">
          {selected === null ? <Trans>选择片段后显示路径与事件</Trans> : <Trans>这段素材没有可用的地图上下文</Trans>}
        </div>
      ) : (
        <div className="relative min-h-0 flex-1 overflow-hidden bg-media">
          {mountedRadarSources.map((src) => (
            <img
              key={src}
              src={src}
              alt=""
              className="pointer-events-none absolute inset-0 z-0 size-full object-contain brightness-110 contrast-110 transition-opacity duration-75"
              style={{ opacity: displayed?.radarSrc === src ? 1 : 0 }}
              onLoad={() => {
                readyRadarSourcesRef.current.add(src);
                const scene = pendingRadarScenesRef.current.get(src);
                if (scene !== undefined && selectedSceneKeyRef.current === scene.sceneKey) setDisplayed(scene);
              }}
              onError={() => setFailedRadarSources((current) => current.includes(src) ? current : [...current, src])}
            />
          ))}
          {displayed === null && unavailableReason !== null ? (
            <div className="absolute inset-0 z-10 grid place-items-center bg-media px-5 text-center text-sm text-on-media-muted" role="status">
              {unavailableReason}
            </div>
          ) : displayed === null ? (
            <div className="absolute inset-0 z-10 grid place-items-center bg-media p-4" role="status" aria-busy="true">
              <span className="inline-flex items-center gap-2 rounded-full border border-media-divider bg-media/90 px-3 py-1.5 text-xs text-on-media-muted">
                <LoaderCircle className="size-3.5 animate-spin text-on-media" aria-hidden="true" />
                <Trans>正在读取战术图</Trans>
              </span>
            </div>
          ) : (
            <>
              <StableMapCanvas
                mapName={displayed.mapName}
                overviewTransform={displayed.transform}
                label={displayed.label}
                status={displayed.status}
                className="relative z-10 h-full min-h-0 bg-transparent [&>div]:p-0 [&_.blueprint]:aspect-square [&_.blueprint]:h-full [&_.blueprint]:w-auto [&_.blueprint]:max-h-full [&_.blueprint]:max-w-full [&_.blueprint]:bg-transparent [&_figcaption]:hidden"
                basemap={TRANSPARENT_MAP_BASEMAP}
              >
                {renderTacticalLayers}
              </StableMapCanvas>
              {displayed.sceneKey === candidate?.sceneKey ? null : (
                <span
                  role="status"
                  className="pointer-events-none absolute bottom-3 left-3 z-20 inline-flex items-center gap-1.5 rounded-full border border-media-divider bg-media/90 px-2.5 py-1 text-xs text-on-media"
                >
                  <LoaderCircle className="size-3 animate-spin" aria-hidden="true" />
                  <Trans>正在更新战术图</Trans>
                </span>
              )}
              <ul className="absolute inset-x-3 top-3 z-20 flex flex-wrap gap-2 rounded-sm border border-media-divider bg-media/95 p-2 text-xs text-on-media">
                <li className="flex items-center gap-2"><span className="size-3 rounded-full border-2 border-bg bg-accent-500" /><span>CT</span></li>
                <li className="flex items-center gap-2"><span className="size-3 rounded-full border-2 border-bg bg-warn" /><span>T</span></li>
                <li className="flex items-center gap-2"><span className="size-3 bg-fail" /><Trans>炸弹点</Trans></li>
                <li className="flex items-center gap-2"><Star className="size-3.5 text-warn" fill="currentColor" aria-hidden="true" /><Trans>事件</Trans></li>
              </ul>
            </>
          )}
        </div>
      )}
    </section>
  );
});

function projectWithPreviewClips(project: Project, clips: readonly TimelineClip[]): Project {
  if (clips.length === 0) return project;
  const previews = new Map(clips.map((clip) => [clip.id, clip]));
  const tracks = project.document.tracks.map((track) => ({
    ...track,
    clips: track.clips.map((clip) => previews.get(clip.id) ?? clip),
  }));
  return {
    ...project,
    document: {
      ...project.document,
      duration_seconds: tracks.flatMap((track) => track.clips)
        .filter((clip) => clip.placement.enabled)
        .reduce((duration, clip) => Math.max(duration, clip.placement.start + clip.placement.duration), 0),
      tracks,
    },
  };
}

function findClip(project: Project, clipId: string | null) {
  if (clipId === null) return null;
  for (const track of project.document.tracks) {
    const clip = track.clips.find((candidate) => candidate.id === clipId);
    if (clip !== undefined) return { track, clip };
  }
  return null;
}

function isWorkspaceTextEditingTarget(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  return target.isContentEditable || target.matches('input, textarea, select, [role="textbox"]');
}

function expandClipSelection(project: Project, clipIds: readonly string[], includeLinks: boolean): readonly string[] {
  const selected = new Set(clipIds);
  const anchor = clipIds[clipIds.length - 1];
  const clips = project.document.tracks.flatMap((track) => track.clips);
  let changed = true;
  while (changed) {
    changed = false;
    const groups = new Set(clips.filter((clip) => selected.has(clip.id) && clip.group_id !== null).map((clip) => clip.group_id!));
    const links = includeLinks
      ? new Set(clips.filter((clip) => selected.has(clip.id) && clip.link_group_id !== null).map((clip) => clip.link_group_id!))
      : new Set<string>();
    for (const clip of clips) {
      if (selected.has(clip.id)) continue;
      if ((clip.group_id !== null && groups.has(clip.group_id))
        || (clip.link_group_id !== null && links.has(clip.link_group_id))) {
        selected.add(clip.id);
        changed = true;
      }
    }
  }
  const expanded = [...selected];
  return anchor === undefined
    ? expanded
    : [...expanded.filter((clipId) => clipId !== anchor), anchor];
}
