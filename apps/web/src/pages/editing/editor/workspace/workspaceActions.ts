import { t } from '@lingui/core/macro';
import type { NavigateFunction, SetURLSearchParams } from 'react-router-dom';

import { dataErrorMessage } from '../../../../data/errors';
import type { NativeShell } from '../../../../data/nativeShell';
import { toast } from '../../../../design/feedback';
import { planHumanTrackEdit } from '../../../../domain/editing/timelineSyncLock';
import { closeSequenceTab, openSequenceTab, writeSequenceTabs } from '../../../../domain/editing/sequenceTabs';
import { planTimelineAddEdit } from '../../../../domain/editing/timelineAddEdit';
import { deleteRippleClips, sameTimelineClip } from '../../../../domain/editing/timelineEditing';
import { snapTimeToFrame } from '../../../../domain/editing/timelineInteraction';
import { writeTimelineWorkspaceSession } from '../../../../domain/editing/timelineWorkspaceSession';
import type {
  AgentToolDecisionKind,
  EditorMarker,
  Project,
  ProjectChangeGroup,
  ProjectDeliveryGate,
  ProjectEditOperation,
  ProjectPatchResult,
  ProjectPatchScope,
  TimelineClip,
  TimelineTrack,
} from '../../../../shared/desktop/dto';
import type { ActivityItem } from '../../../../shared/desktop/viewModels';
import { exportReadiness } from './oneClickExport';
import type { WorkspaceQueries } from './useWorkspaceQueries';
import type { WorkspaceSession } from './useWorkspaceSession';
import { expandClipSelection, findClip, type EditingLens } from './workspaceHelpers';
import { createWorkspaceMediaActions } from './workspaceMediaActions';

export interface WorkspaceAgentContext {
  readonly projectId: string;
  readonly lens: EditingLens;
  readonly selectedClipId: string | null;
  readonly selectedClipIds: string[];
  readonly targetTrackId: string | null;
  readonly targetTrackIds: string[];
  readonly playheadSeconds: number | null;
  readonly rangeInSeconds: number | null;
  readonly rangeOutSeconds: number | null;
}

export function createWorkspaceActions({
  current,
  queries,
  session,
  nativeShell,
  navigate,
  searchParams,
  setSearchParams,
  selected,
  transportTimeSeconds,
  exportRangeStart,
  exportRangeEnd,
  hasExportRange,
  currentDeliveryGate,
  deliveryGatePending,
  recordableClipIds,
  blockedClips,
  latestAgentChangeGroup,
  historyCommands,
  agentWorkspaceContext,
}: {
  readonly current: Project;
  readonly queries: WorkspaceQueries;
  readonly session: WorkspaceSession;
  readonly nativeShell: NativeShell;
  readonly navigate: NavigateFunction;
  readonly searchParams: URLSearchParams;
  readonly setSearchParams: SetURLSearchParams;
  readonly selected: { readonly track: TimelineTrack; readonly clip: TimelineClip } | null;
  readonly transportTimeSeconds: number;
  readonly exportRangeStart: number | null;
  readonly exportRangeEnd: number | null;
  readonly hasExportRange: boolean;
  readonly currentDeliveryGate: ProjectDeliveryGate | null;
  readonly deliveryGatePending: boolean;
  readonly recordableClipIds: readonly string[];
  readonly blockedClips: readonly TimelineClip[];
  readonly latestAgentChangeGroup: ProjectChangeGroup | null;
  readonly historyCommands: { readonly undo: ProjectChangeGroup | null; readonly redo: ProjectChangeGroup | null };
  readonly agentWorkspaceContext: WorkspaceAgentContext;
}) {
  const openSequenceWorkspace = (id: string) => {
    session.setSequenceTabIds((tabs) => {
      const next = openSequenceTab(tabs, id);
      writeSequenceTabs(globalThis.localStorage, next);
      return next;
    });
    void navigate(`/projects/${id}`);
  };
  const closeSequenceWorkspace = (id: string) => {
    session.setSequenceTabIds((tabs) => {
      const result = closeSequenceTab(tabs, id);
      writeSequenceTabs(globalThis.localStorage, result.tabs);
      if (id === current.id) void navigate(result.nextActiveId === null ? '/projects' : `/projects/${result.nextActiveId}`);
      return result.tabs;
    });
  };
  const mutate = (
    summary: string,
    scope: ProjectPatchScope,
    operations: ProjectEditOperation[],
    onSuccess?: (result: ProjectPatchResult) => void,
  ) => {
    /* One patch at a time: the next one is built against the revision this
       one produces. Saying so beats dropping an edit without a word — a field
       that committed on blur keeps its text and commits again on the next. */
    if (queries.apply.isPending) {
      toast.info(t`上一个修改还在保存，稍后再改`);
      return;
    }
    queries.apply.mutate({
      project_id: current.id,
      base_revision: current.revision,
      scope,
      author: { kind: 'human' },
      reverts_change_group_id: null,
      summary,
      operations,
    }, onSuccess === undefined ? undefined : { onSuccess });
  };
  const mutateTrackEdit = (
    summary: string,
    operations: readonly ProjectEditOperation[],
    onSuccess?: (result: ProjectPatchResult) => void,
  ) => {
    const edit = planHumanTrackEdit(current.document, operations, session.syncLockedTrackIds);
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
    if (source !== 'playback') session.setSeekRevision((revision) => revision + 1);
    session.setTimelineTimeSeconds(Math.min(
      current.document.duration_seconds,
      Math.max(0, seconds),
    ));
  };
  const togglePlayback = () => {
    session.setPlaybackRate((rate) => rate === 0 ? 1 : rate);
    session.setPlaying((value) => !value);
  };
  const shuttlePlayback = (direction: -1 | 0 | 1) => {
    if (direction === 0) {
      session.setPlaying(false);
      return;
    }
    session.setPlaybackRate((rate) => {
      if (!session.playing || Math.sign(rate) !== direction) return direction;
      return direction * Math.min(4, Math.max(1, Math.abs(rate) * 2));
    });
    session.setPlaying(true);
  };
  const stepTimelineFrame = (direction: -1 | 1) => {
    session.setPlaying(false);
    seekTimeline(transportTimeSeconds + direction / current.document.fps);
  };
  const selectTimelineClip = (clipId: string, additive = false, range = false) => {
    session.setSelectedClipIds((currentSelection) => {
      if (range) {
        const anchorId = currentSelection[currentSelection.length - 1];
        const track = current.document.tracks.find((candidate) => candidate.clips.some((clip) => clip.id === clipId)
          && candidate.clips.some((clip) => clip.id === anchorId));
        if (track === undefined || anchorId === undefined) {
          return expandClipSelection(current, [clipId], session.linkedSelectionEnabled);
        }
        const anchorIndex = track.clips.findIndex((clip) => clip.id === anchorId);
        const targetIndex = track.clips.findIndex((clip) => clip.id === clipId);
        const from = Math.min(anchorIndex, targetIndex);
        const to = Math.max(anchorIndex, targetIndex);
        const rangeIds = track.clips.slice(from, to + 1).map((clip) => clip.id);
        return expandClipSelection(current, rangeIds, session.linkedSelectionEnabled);
      }
      const group = expandClipSelection(current, [clipId], session.linkedSelectionEnabled);
      if (!additive) return group;
      return group.every((groupId) => currentSelection.includes(groupId))
        ? currentSelection.filter((selectedId) => !group.includes(selectedId))
        : [...new Set([...currentSelection, ...group])];
    });
  };
  const selectTimelineClips = (clipIds: readonly string[]) => {
    session.setSelectedClipIds(expandClipSelection(current, clipIds, session.linkedSelectionEnabled));
  };
  const promoteTimelineClip = (clipId: string) => {
    session.setSelectedClipIds((currentSelection) => currentSelection.includes(clipId)
      ? [...currentSelection.filter((selectedId) => selectedId !== clipId), clipId]
      : currentSelection);
  };
  const locateBlockedClips = () => {
    selectTimelineClips(blockedClips.map((clip) => clip.id));
    seekTimeline(Math.min(...blockedClips.map((clip) => clip.placement.start)));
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
  const mediaActions = createWorkspaceMediaActions({
    current,
    queries,
    session,
    nativeShell,
    selected,
    transportTimeSeconds,
    exportRangeStart,
    exportRangeEnd,
    hasExportRange,
    mutate,
    mutateTrackEdit,
  });
  const sendToAgent = async (message: string, agentSelectedClipId: string | null) => {
    let sessionId = session.agentSessionId;
    if (sessionId === null) {
      const createdSession = await queries.createAgentSession.mutateAsync(`Agent · ${current.name}`);
      sessionId = createdSession.id;
      setSearchParams({ session: createdSession.id }, { replace: true });
    }
    await queries.agentChat.send({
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
    if (session.agentSessionId === null) return;
    await queries.appendAgentEntry.mutateAsync({
      sessionId: session.agentSessionId,
      draft: { kind: 'tool_decision', tool_call_id: toolCallId, decision, content },
    });
  };
  const undoEdit = () => {
    if (historyCommands.undo === null) return;
    queries.revertChange.mutate({
      changeGroupId: historyCommands.undo.id,
      expectedRevision: current.revision,
    });
  };
  const redoEdit = () => {
    if (historyCommands.redo === null) return;
    queries.revertChange.mutate({
      changeGroupId: historyCommands.redo.id,
      expectedRevision: current.revision,
    });
  };
  const revertAgentReview = () => {
    const targetGroup = latestAgentChangeGroup
      ?? (queries.groups.data ?? []).find((group) => group.author.kind === 'agent' && group.operations.length > 0)
      ?? null;
    if (targetGroup === null) return;
    queries.revertChange.mutate({
      changeGroupId: targetGroup.id,
      expectedRevision: current.revision,
    });
  };
  const cancelExecution = (execution: ActivityItem): Promise<void> | undefined => {
    if (execution.job_id === null || !execution.available_actions.includes('cancel')) return undefined;
    return queries.cancelTask.mutateAsync(
      { kind: execution.kind, jobId: execution.job_id },
      {
        onSuccess: () => toast.info(t`已发送取消请求`),
        onError: (error) => toast.error(t`没能取消任务`, { description: dataErrorMessage(error) ?? undefined }),
      },
    );
  };
  // Recording only runs as part of an export, so retrying either kind reopens the export confirmation.
  const retryExecution = () => {
    session.setTaskDetailsOpen(false);
    queries.startRecording.reset();
    queries.exportProject.reset();
    session.setExternalConfirm({ kind: 'export', draft: { encoder: 'auto', quality: 80, sourceRange: hasExportRange ? 'in_out' : 'sequence' } });
  };
  const isRetryExecutionDisabled = () => (
    deliveryGatePending || exportReadiness(currentDeliveryGate, recordableClipIds).kind === 'blocked'
  );
  const startNewAgentSession = () => {
    if (queries.agentChat.streaming || queries.createAgentSession.isPending) return;
    session.persistedAgentSessionRef.current = null;
    writeTimelineWorkspaceSession(current.id, globalThis.localStorage, {
      agentSessionId: null,
      selectedClipIds: session.selectedClipIds,
      targetTrackIds: [...session.targetTrackIds],
      syncLockedTrackIds: [...session.syncLockedTrackIds],
      linkedSelectionEnabled: session.linkedSelectionEnabled,
      timelineTimeSeconds: session.timelineTimeSeconds,
      rangeInSeconds: session.rangeInSeconds,
      rangeOutSeconds: session.rangeOutSeconds,
      loopPlaybackEnabled: session.loopPlaybackEnabled,
    });
    if (searchParams.has('session')) {
      const next = new URLSearchParams(searchParams);
      next.delete('session');
      setSearchParams(next, { replace: true });
    }
    session.setAgentSessionClearedEpoch((epoch) => epoch + 1);
    session.setAgentDraft('');
    toast.info(t`已开始新的 Agent 对话`);
  };
  const selectAgentSession = (nextSessionId: string) => {
    if (queries.agentChat.streaming || queries.createAgentSession.isPending || nextSessionId === '') return;
    session.persistedAgentSessionRef.current = { projectId: current.id, sessionId: nextSessionId };
    writeTimelineWorkspaceSession(current.id, globalThis.localStorage, {
      agentSessionId: nextSessionId,
      selectedClipIds: session.selectedClipIds,
      targetTrackIds: [...session.targetTrackIds],
      syncLockedTrackIds: [...session.syncLockedTrackIds],
      linkedSelectionEnabled: session.linkedSelectionEnabled,
      timelineTimeSeconds: session.timelineTimeSeconds,
      rangeInSeconds: session.rangeInSeconds,
      rangeOutSeconds: session.rangeOutSeconds,
      loopPlaybackEnabled: session.loopPlaybackEnabled,
    });
    const next = new URLSearchParams(searchParams);
    next.set('session', nextSessionId);
    setSearchParams(next, { replace: true });
  };
  const deleteClipById = (clipId: string) => {
    const found = findClip(current, clipId);
    if (found === null || found.track.locked) return;
    const ids = new Set([clipId]);
    const nextClips = found.track.id === current.document.story_track_id
      ? deleteRippleClips(found.track.clips, ids)
      : found.track.clips.filter((clip) => !ids.has(clip.id));
    mutateTrackClipUpdates([{ trackId: found.track.id, clips: nextClips }]);
    const nextClip = queries.allClips.find((clip) => clip.id !== clipId);
    session.setSelectedClipIds(nextClip === undefined ? [] : [nextClip.id]);
  };
  const selectedClipIdSet = new Set(session.selectedClipIds);
  const editableSelectedTrackGroups = current.document.tracks
    .filter((track) => !track.locked)
    .map((track) => ({ track, clips: track.clips.filter((clip) => selectedClipIdSet.has(clip.id)) }))
    .filter((group) => group.clips.length > 0);
  const canDeleteSelectedClips = editableSelectedTrackGroups.length > 0;
  const deleteSelectedClips = () => {
    if (!canDeleteSelectedClips) return;
    const updates = editableSelectedTrackGroups.map(({ track, clips: selectedClips }) => {
      const ids = new Set(selectedClips.map((clip) => clip.id));
      return {
        trackId: track.id,
        clips: track.id === current.document.story_track_id
          ? deleteRippleClips(track.clips, ids)
          : track.clips.filter((clip) => !ids.has(clip.id)),
      };
    });
    const remaining = current.document.tracks.flatMap((track) => track.clips.filter((clip) => !selectedClipIdSet.has(clip.id)));
    const nextSelection = remaining[0] ?? null;
    mutateTrackClipUpdates(updates);
    if (nextSelection !== null) selectTimelineClip(nextSelection.id, false);
    else selectTimelineClips([]);
  };
  const splitAtPlayhead = (allTracks = false) => {
    const plan = planTimelineAddEdit({
      tracks: current.document.tracks,
      targetTrackIds: session.targetTrackIds,
      timelineTime: snapTimeToFrame(transportTimeSeconds, current.document.fps),
      fps: current.document.fps,
      allTracks,
      followLinkedClips: true,
      createId: () => globalThis.crypto.randomUUID(),
    });
    if (plan === null) return;
    mutateTrackClipUpdates(plan.updates);
    selectTimelineClips(plan.rightClipIds);
  };
  const openRenameProject = () => {
    queries.apply.reset();
    session.setRenameDraft(current.name);
    session.setRenameDialogOpen(true);
  };
  const trimmedProjectName = session.renameDraft.trim();
  const renameProjectDisabledReason = trimmedProjectName === ''
    ? t`请输入作品名称`
    : trimmedProjectName === current.name
      ? t`名称没有变化`
      : undefined;
  const confirmRenameProject = () => {
    if (renameProjectDisabledReason !== undefined || queries.apply.isPending) return;
    const nextName = trimmedProjectName;
    void queries.apply.mutateAsync({
      project_id: current.id,
      base_revision: current.revision,
      scope: { kind: 'project' },
      author: { kind: 'human' },
      reverts_change_group_id: null,
      summary: t`重命名作品为 ${nextName}`,
      operations: [{ op: 'rename_project', name: nextName }],
    }).then(() => {
      session.setRenameDialogOpen(false);
      toast.success(t`已重命名为「${nextName}」`);
    }, () => undefined);
  };
  const confirmDeleteProject = () => {
    if (queries.deleteProject.isPending) return;
    const deletedName = current.name;
    void queries.deleteProject.mutateAsync(current.id).then(() => {
      session.setDeleteDialogOpen(false);
      toast.success(t`已删除作品「${deletedName}」`);
      void navigate('/projects', { replace: true });
    }, () => undefined);
  };

  return {
    openSequenceWorkspace,
    closeSequenceWorkspace,
    mutate,
    mutateTrackEdit,
    mutateTrackClipUpdates,
    seekTimeline,
    togglePlayback,
    shuttlePlayback,
    stepTimelineFrame,
    selectTimelineClip,
    selectTimelineClips,
    promoteTimelineClip,
    locateBlockedClips,
    replaceTimelineClip,
    ...mediaActions,
    sendToAgent,
    appendToolDecision,
    undoEdit,
    redoEdit,
    revertAgentReview,
    cancelExecution,
    retryExecution,
    isRetryExecutionDisabled,
    startNewAgentSession,
    selectAgentSession,
    deleteClipById,
    canDeleteSelectedClips,
    deleteSelectedClips,
    splitAtPlayhead,
    openRenameProject,
    renameProjectDisabledReason,
    confirmRenameProject,
    confirmDeleteProject,
  };
}

export type WorkspaceActions = ReturnType<typeof createWorkspaceActions>;
