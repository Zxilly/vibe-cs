import { useEffect, useMemo, useRef } from 'react';

import { useAgentStatus } from '../../../../data/config';
import {
  useCleanupMediaProxies,
  useDeleteMediaAsset,
  useGenerateMediaProxy,
  useImportMediaAsset,
  useMediaAssets,
  useRelinkMediaAsset,
  useReplaceMediaAssetMarkers,
} from '../../../../data/mediaAssets';
import {
  useApplyProjectPatch,
  useCancelProjectExportChain,
  useClearProjectRenderPreviews,
  useCreateMulticam,
  useCreateNestedSequence,
  useCreateProject,
  useDeleteProject,
  useExportProject,
  useNestedSequenceMedia,
  useProject,
  useProjectChangeGroups,
  useProjectDeliveryGate,
  useProjectExportChains,
  useProjectRenderPreviews,
  useProjects,
  useRefreshNestedSequence,
  useRenderProjectPreview,
  useRevertProjectChangeGroup,
  useStartProjectRecording,
  useSwitchMulticamAngle,
} from '../../../../data/projects';
import {
  useAgentChatStream,
  useAgentSession,
  useAgentSessionList,
  useAppendAgentSessionEntry,
  useCreateAgentSession,
} from '../../../../data/sessions';
import { activityIsActive, useCancelTask, useTask, useTaskFeed } from '../../../../data/tasks';
import type { AgentToolCall, AgentToolCallStarted } from '../../../../shared/desktop/dto';
import type { ActivityItem } from '../../../../shared/desktop/viewModels';

export function useWorkspaceQueries({
  canonicalId,
  agentSessionId,
  onAgentToolStarted,
  onAgentToolFinished,
}: {
  readonly canonicalId: string | null;
  readonly agentSessionId: string | null;
  readonly onAgentToolStarted?: ((call: AgentToolCallStarted) => void) | undefined;
  readonly onAgentToolFinished?: ((call: AgentToolCall) => void) | undefined;
}) {
  const create = useCreateProject();
  const deleteProject = useDeleteProject();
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
  const apply = useApplyProjectPatch();
  const revertChange = useRevertProjectChangeGroup(canonicalId ?? '');
  const startRecording = useStartProjectRecording();
  const exportProject = useExportProject();
  const exportChains = useProjectExportChains(canonicalId);
  const cancelExportChain = useCancelProjectExportChain(canonicalId ?? '');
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
  const agentSession = useAgentSession(agentSessionId);
  const agentSessions = useAgentSessionList({ limit: 30 });
  const createAgentSession = useCreateAgentSession();
  const appendAgentEntry = useAppendAgentSessionEntry();
  const agentChat = useAgentChatStream({
    sessionId: agentSessionId,
    onToolCallStarted: onAgentToolStarted,
    onToolCallFinished: onAgentToolFinished,
  });
  const agentStatus = useAgentStatus();
  const projectTasks = useTaskFeed(
    { ...(canonicalId === null ? {} : { project_id: canonicalId }), page: 1, page_size: 20 },
    { enabled: canonicalId !== null, pollWhileActiveMs: 1_000 },
  );
  const startedRecordingId = startRecording.variables?.projectId === canonicalId ? startRecording.data?.job_id : undefined;
  const startedExportId = exportProject.variables?.projectId === canonicalId ? exportProject.data?.job_id : undefined;
  const activeChainRecordingId = exportChains.data?.find((chain) => chain.status === 'waiting_for_recording')?.recording_job_id;
  const chainedExportId = exportChains.data?.find(
    (chain) => chain.status === 'export_started' && chain.export_job_id !== null && chain.export_job_id !== undefined,
  )?.export_job_id ?? undefined;
  const recordingTask = useTask('recording', startedRecordingId ?? activeChainRecordingId ?? projectTasks.data?.items.find((item) => item.kind === 'recording')?.job_id ?? null, { pollWhileActiveMs: 1_000 });
  const exportTask = useTask('export', startedExportId ?? projectTasks.data?.items.find((item) => item.kind === 'export')?.job_id ?? chainedExportId ?? null, { pollWhileActiveMs: 1_000 });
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

  const refreshedRecordingJobs = useRef(new Set<string>());
  const nestedSequenceStatusKey = (nestedSequenceMedia.data ?? [])
    .map((item) => `${item.clip_id}:${item.current_revision}:${item.status}:${item.preview_job_id ?? ''}`)
    .join('|');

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
      exportChains.refetch(),
      projectTasks.refetch(),
    ]);
  // oxlint-disable-next-line react-hooks/exhaustive-deps -- TanStack Query keeps each `refetch` stable; the deps name them directly
  }, [deliveryGate.refetch, exportChains.refetch, mediaAssets.refetch, project.refetch, projectTasks.refetch, recordingTask.data]);

  const mutationError = [
    apply.error,
    revertChange.error,
    startRecording.error,
    exportProject.error,
    cancelExportChain.error,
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
    cancelExportChain.reset();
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
    exportChains.error,
    renderPreviews.error,
    nestedSequenceMedia.error,
  ].find((error) => error !== null) ?? null;

  const queryErrorKey = queryError === null
    ? null
    : `${deliveryGate.errorUpdatedAt}:${exportChains.errorUpdatedAt}:${renderPreviews.errorUpdatedAt}:${nestedSequenceMedia.errorUpdatedAt}`;

  const retryFailedQueries = () => {
    if (deliveryGate.error !== null) void deliveryGate.refetch();
    if (exportChains.error !== null) void exportChains.refetch();
    if (renderPreviews.error !== null) void renderPreviews.refetch();
    if (nestedSequenceMedia.error !== null) void nestedSequenceMedia.refetch();
  };

  return {
    create,
    deleteProject,
    projects,
    project,
    deliveryGate,
    deliveryStateByClipId,
    allClips,
    clipById,
    groups,
    mediaAssets,
    importMedia,
    relinkMedia,
    deleteMedia,
    replaceAssetMarkers,
    generateMediaProxy,
    cleanupMediaProxies,
    mediaAssetsById,
    sourceMarkersByAssetId,
    apply,
    revertChange,
    startRecording,
    exportProject,
    exportChains,
    cancelExportChain,
    renderPreviews,
    renderPreview,
    clearRenderPreviews,
    nestedSequenceMedia,
    createNestedSequence,
    refreshNestedSequence,
    createMulticam,
    switchMulticamAngle,
    nestedSequenceMediaByClipId,
    cancelTask,
    agentSession,
    agentSessions,
    createAgentSession,
    appendAgentEntry,
    agentChat,
    agentStatus,
    projectTasks,
    recordingTask,
    exportTask,
    externalExecutions,
    agentExternalExecutions,
    mutationError,
    resetAllMutationErrors,
    queryError,
    queryErrorKey,
    retryFailedQueries,
  };
}

export type WorkspaceQueries = ReturnType<typeof useWorkspaceQueries>;
