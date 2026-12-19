import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { useNavigate, useParams, useSearchParams } from 'react-router-dom';

import { useNativeShell } from '../../../data/nativeShell';
import { activityIsActive } from '../../../data/tasks';
import { toast } from '../../../design/feedback';
import { Page, TitleBarPortal } from '../../../design/layout';
import { useAgentStore } from '../../../domain/agent/agentStore';
import {
  deriveAgentCursorFromToolCall,
  dispatchAgentUiCommand,
  extractUiCommandFromToolCall,
  subscribeAgentUiCommands,
} from '../../../domain/agent/agentUiBridge';
import { mediaAssetEditDuration } from '../../../domain/editing/mediaDrag';
import { latestActiveAgentChangeGroup, projectHistoryCommands } from '../../../domain/editing/projectHistory';
import type { ProjectWorkspaceDockHandle } from '../../../domain/editing/ProjectWorkspaceDock';
import {
  browserWorkspaceStorage,
  loadProjectEditingLens,
  saveProjectEditingLens,
  type ProjectWorkspacePanel,
} from '../../../domain/editing/projectWorkspaceLayout';
import { ProjectWorkspaceLayoutProvider } from '../../../domain/editing/ProjectWorkspaceManager';
import { resolveSourceMediaFit } from '../../../domain/editing/sourceMediaEditing';
import { clipIndexAtTimelineTime } from '../../../domain/editing/programMonitor/programMonitorHelpers';
import { readTimelineWorkspaceSession } from '../../../domain/editing/timelineWorkspaceSession';
import type { ActivityItem } from '../../../shared/desktop/viewModels';
import { ProjectSequenceTabs } from './workspace/ProjectSequenceTabs';
import { ProjectWorkspaceDialogs } from './workspace/ProjectWorkspaceDialogs';
import { ProjectWorkspaceHeader } from './workspace/ProjectWorkspaceHeader';
import {
  ProjectWorkspaceCreateError,
  ProjectWorkspaceLoadError,
  ProjectWorkspaceSkeleton,
} from './workspace/ProjectWorkspaceSkeleton';
import { useWorkspaceQueries } from './workspace/useWorkspaceQueries';
import { useWorkspaceSession, type WorkspaceShortcutState } from './workspace/useWorkspaceSession';
import { deliveryForRange, exportReadiness } from './workspace/oneClickExport';
import { useOneClickExport } from './workspace/useOneClickExport';
import { createWorkspaceActions } from './workspace/workspaceActions';
import { WorkspaceDockContent } from './workspace/WorkspaceDockContent';
import {
  exportTimelineInterchangeFile,
  findClip,
  importTimelineInterchangeFile,
  projectWithPreviewClips,
  type EditingLens,
} from './workspace/workspaceHelpers';

export function ProjectWorkspacePage() {
  const { projectId = '' } = useParams<{ projectId: string }>();
  const navigate = useNavigate();
  const [searchParams, setSearchParams] = useSearchParams();
  const canonicalId = projectId === 'new' ? null : projectId;
  const explicitAgentSessionId = searchParams.get('session');
  const [agentSessionClearedEpoch, setAgentSessionClearedEpoch] = useState(0);
  const restoredAgentSessionId = useMemo(() => canonicalId === null
    ? null
    : readTimelineWorkspaceSession(canonicalId, globalThis.localStorage)?.agentSessionId ?? null,
  // oxlint-disable-next-line react-hooks/exhaustive-deps -- a changed `?session=` or session reset re-reads the saved session for this Project
  [canonicalId, explicitAgentSessionId, agentSessionClearedEpoch]);
  const agentSessionId = explicitAgentSessionId ?? restoredAgentSessionId;

  const nativeShell = useNativeShell();
  const workspaceDock = useRef<ProjectWorkspaceDockHandle>(null);
  const shortcutStateRef = useRef<WorkspaceShortcutState>({
    readOnly: true,
    canUndo: false,
    canRedo: false,
    canDelete: false,
    togglePlayback: () => undefined,
    toggleSnap: () => undefined,
    splitAtPlayhead: () => undefined,
    deleteSelected: () => undefined,
    undo: () => undefined,
    redo: () => undefined,
  });
  const showSourcePanel = useCallback(() => workspaceDock.current?.showPanel('source'), []);
  const [lens, setLensState] = useState<EditingLens>(() => loadProjectEditingLens(browserWorkspaceStorage()));
  const changeLens = useCallback((next: EditingLens) => {
    setLensState(next);
    saveProjectEditingLens(browserWorkspaceStorage(), next);
    workspaceDock.current?.chooseLayout(next === 'quick' ? 'simple' : 'editing');
  }, []);

  const rawAgentCursor = useAgentStore((state) => state.agentCursor);
  const followAgent = useAgentStore((state) => state.followAgent);
  const toggleFollowAgent = useAgentStore((state) => state.toggleFollowAgent);
  const setAgentCursor = useAgentStore((state) => state.setAgentCursor);
  const projectAgentCursor = useMemo(
    () => (rawAgentCursor !== null && (rawAgentCursor.projectId === null || rawAgentCursor.projectId === canonicalId)
      ? rawAgentCursor
      : null),
    [canonicalId, rawAgentCursor],
  );

  const queries = useWorkspaceQueries({
    canonicalId,
    agentSessionId,
    onAgentToolStarted: (call) => {
      const cursor = deriveAgentCursorFromToolCall(canonicalId, call);
      if (cursor !== null) setAgentCursor(cursor);
    },
    onAgentToolFinished: (call) => {
      const cursor = deriveAgentCursorFromToolCall(canonicalId, call);
      if (cursor !== null) setAgentCursor(cursor);
      const command = extractUiCommandFromToolCall(call, agentSessionId);
      if (command !== null) dispatchAgentUiCommand(command);
    },
  });
  const session = useWorkspaceSession({
    projectId,
    canonicalId,
    explicitAgentSessionId,
    agentSessionId,
    setAgentSessionClearedEpoch,
    loadedProject: queries.project.data,
    availableProjects: queries.projects.data,
    workspaceDock,
    shortcutStateRef,
    navigate,
    createProject: queries.create,
  });

  const loadedDurationSeconds = queries.project.data?.document.duration_seconds;
  const loadedDocument = queries.project.data?.document;

  useEffect(() => {
    if (!followAgent || projectAgentCursor === null || loadedDocument === undefined) return;
    let targetTime = projectAgentCursor.timeSeconds;
    if (targetTime === null && projectAgentCursor.clipId !== null) {
      for (const track of loadedDocument.tracks) {
        const found = track.clips.find((clip) => clip.id === projectAgentCursor.clipId);
        if (found !== undefined) {
          targetTime = found.placement.start;
          break;
        }
      }
    }
    if (targetTime === null) return;
    const clamped = Math.min(loadedDocument.duration_seconds, Math.max(0, targetTime));
    session.setPlaying(false);
    session.setTimelineTimeSeconds(clamped);
    session.setSeekRevision((revision) => revision + 1);
  // oxlint-disable-next-line react-hooks/exhaustive-deps -- follows Agent Cursor position updates without mutating Human Selection
  }, [followAgent, loadedDocument, projectAgentCursor]);

  useEffect(() => subscribeAgentUiCommands((command) => {
    if (command.action === 'set_timeline_view') {
      if (command.projectId !== undefined && command.projectId !== canonicalId) return;
      if (command.playheadSeconds !== undefined) {
        const maxDur = loadedDurationSeconds ?? command.playheadSeconds;
        session.setPlaying(false);
        session.setTimelineTimeSeconds(Math.min(maxDur, Math.max(0, command.playheadSeconds)));
        session.setSeekRevision((revision) => revision + 1);
      }
      if (command.rangeInSeconds !== undefined) session.setRangeInSeconds(command.rangeInSeconds);
      if (command.rangeOutSeconds !== undefined) session.setRangeOutSeconds(command.rangeOutSeconds);
      if (command.selectedClipIds !== undefined) session.setSelectedClipIds(command.selectedClipIds);
      if (command.targetTrackIds !== undefined) {
        session.setTargetTrackIds(new Set(command.targetTrackIds));
        session.setTargetTrackId(command.targetTrackIds.at(-1) ?? null);
      }
      if (command.playing !== undefined) session.setPlaying(command.playing);
      return;
    }
    if (command.action === 'set_workspace_layout') {
      if (command.lens !== undefined) changeLens(command.lens);
      if (command.layoutPreset !== undefined) workspaceDock.current?.chooseLayout(command.layoutPreset);
      if (command.showPanels !== undefined) {
        for (const panel of command.showPanels) workspaceDock.current?.showPanel(panel);
      }
      if (command.hidePanels !== undefined) {
        for (const panel of command.hidePanels) workspaceDock.current?.hidePanel(panel);
      }
      return;
    }
    if (command.action === 'focus_agent_cursor') {
      setAgentCursor({
        projectId: command.projectId ?? canonicalId,
        trackId: command.cursorTrackId ?? null,
        clipId: command.cursorClipId ?? null,
        timeSeconds: command.cursorTimeSeconds ?? null,
        label: command.cursorLabel ?? t`Agent 正在定位时间线位置`,
      });
    }
  }), [canonicalId, changeLens, loadedDurationSeconds, session, setAgentCursor]);
  const agentWorkspaceContext = useMemo(() => ({
    projectId: queries.project.data?.id ?? projectId,
    lens,
    selectedClipId: session.selectedClipId,
    selectedClipIds: [...session.selectedClipIds],
    targetTrackId: session.targetTrackId,
    targetTrackIds: session.targetTrackIdList,
    playheadSeconds: loadedDurationSeconds === undefined
      ? null
      : Math.min(loadedDurationSeconds, Math.max(0, session.timelineTimeSeconds)),
    rangeInSeconds: session.rangeInSeconds,
    rangeOutSeconds: session.rangeOutSeconds,
  }), [
    queries.project.data?.id,
    loadedDurationSeconds,
    projectId,
    lens,
    session.selectedClipId,
    session.selectedClipIds,
    session.targetTrackId,
    session.targetTrackIdList,
    session.timelineTimeSeconds,
    session.rangeInSeconds,
    session.rangeOutSeconds,
  ]);

  const agentInitiatedJobIds = useRef(new Set<string>());
  const reportedExecutionIds = useRef(new Set<string>());

  useEffect(() => {
    const loadedId = queries.project.data?.id;
    if (loadedId === undefined || agentSessionId === null || queries.agentChat.streaming) return;
    const next = [queries.recordingTask.data, queries.exportTask.data].find(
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
    void queries.agentChat.send({
      sessionId: agentSessionId,
      projectId: loadedId,
      message: outcome,
      workspaceContext: agentWorkspaceContext,
    }).catch(() => reportedExecutionIds.current.delete(next.id));
  }, [queries.agentChat, agentSessionId, agentWorkspaceContext, queries.exportTask.data, queries.project.data?.id, queries.recordingTask.data]);

  const oneClickExport = useOneClickExport({
    queries,
    canonicalId,
    onOpenTasks: () => session.setTaskDetailsOpen(true),
  });

  if (projectId === 'new' && queries.create.isError) {
    return <ProjectWorkspaceCreateError error={queries.create.error} onRetry={session.createNewProject} />;
  }
  if (projectId === 'new' || queries.project.isPending) {
    return <ProjectWorkspaceSkeleton creating={projectId === 'new'} />;
  }
  if (queries.project.error !== null || queries.project.data === undefined) {
    return <ProjectWorkspaceLoadError fetching={queries.project.isFetching} onRetry={() => void queries.project.refetch()} />;
  }

  const current = queries.project.data;
  const previewProject = projectWithPreviewClips(current, session.timelinePreviewClips);
  const selected = findClip(current, session.selectedClipId);
  const transportTimeSeconds = Math.min(current.document.duration_seconds, Math.max(0, session.timelineTimeSeconds));
  const exportRangeStart = session.rangeInSeconds === null || session.rangeOutSeconds === null
    ? null
    : Math.min(session.rangeInSeconds, session.rangeOutSeconds);
  const exportRangeEnd = session.rangeInSeconds === null || session.rangeOutSeconds === null
    ? null
    : Math.max(session.rangeInSeconds, session.rangeOutSeconds);
  const hasExportRange = exportRangeStart !== null
    && exportRangeEnd !== null
    && exportRangeEnd - exportRangeStart >= 1 / current.document.fps;
  const pendingFitResolution = session.pendingFitEdit === null || exportRangeStart === null || exportRangeEnd === null
    ? null
    : resolveSourceMediaFit({
        sourceRange: session.pendingFitEdit.sourceRange,
        sequenceRange: { start: exportRangeStart, end: exportRangeEnd },
        mediaDuration: mediaAssetEditDuration(session.pendingFitEdit.asset) ?? 0,
        mode: session.sourceFitMode,
      });
  const loopPlaybackRange = !session.loopPlaybackEnabled
    ? null
    : hasExportRange
      ? { start: exportRangeStart, end: exportRangeEnd }
      : { start: 0, end: current.document.duration_seconds };
  const activePlaybackRange = session.trimPlaybackRange ?? loopPlaybackRange;
  const storyClips = previewProject.document.tracks
    .find((track) => track.id === previewProject.document.story_track_id)?.clips ?? [];
  const transportClipIndex = clipIndexAtTimelineTime(
    storyClips,
    transportTimeSeconds,
    previewProject.document.duration_seconds,
    previewProject.document.fps,
  );
  const transportClip = transportClipIndex < 0 ? null : storyClips[transportClipIndex] ?? null;
  const latestAgentChangeGroup = latestActiveAgentChangeGroup(queries.groups.data ?? []);
  const hasProCrossLensChange = lens === 'quick'
    && latestAgentChangeGroup !== null
    && current.document.tracks.some((track) =>
      track.keyframes.length > 0
      || (track.id !== current.document.story_track_id && (track.kind === 'video' || track.kind === 'overlay') && track.clips.length > 0)
      || track.clips.some((clip) =>
        clip.keyframes.length > 0
        || clip.speed_segments.length > 0
        || clip.material.kind === 'sequence'));
  const historyCommands = projectHistoryCommands(queries.groups.data ?? []);
  const currentDeliveryGate = queries.deliveryGate.data?.revision === current.revision ? queries.deliveryGate.data : null;
  const deliveryGatePending = queries.deliveryGate.isPending || (queries.deliveryGate.error === null && currentDeliveryGate === null);
  const deliveryBlockers = currentDeliveryGate?.blockers ?? [];
  const recordableClipIds = deliveryBlockers.flatMap((blocker) => {
    if (blocker.state !== 'unrecorded' && blocker.state !== 'stale') return [];
    const clip = queries.clipById.get(blocker.clip_id);
    return clip?.capture_intent === null || clip?.capture_intent === undefined ? [] : [blocker.clip_id];
  });
  const timelineEmpty = currentDeliveryGate !== null && !currentDeliveryGate.ready && deliveryBlockers.length === 0;
  const exportGate = deliveryForRange(current, currentDeliveryGate,
    session.externalConfirm?.kind === 'export' && session.externalConfirm.draft.sourceRange === 'in_out'
      && exportRangeStart !== null && exportRangeEnd !== null
      ? { start: exportRangeStart, end: exportRangeEnd } : null);
  const readiness = exportReadiness(exportGate, recordableClipIds);
  const recordingActive = queries.externalExecutions.some((item) => item.kind === 'recording' && activityIsActive(item));
  const exportDisabledReason = deliveryGatePending
    ? t`正在检查交付状态`
    : queries.exportProject.isPending
      ? t`正在开始导出`
      : currentDeliveryGate === null
        ? t`没能检查交付状态`
        : timelineEmpty
          ? t`时间线还没有片段`
          : oneClickExport.pending !== null
            ? t`录制完成后会自动导出`
            : readiness.kind === 'ready'
              ? undefined
              : readiness.kind === 'record_first'
                ? (recordingActive || queries.startRecording.isPending ? t`录制进行中，完成后再导出` : undefined)
                : t`${deliveryBlockers.length} 个素材未就绪，点「定位未就绪片段」在时间线上找到它们`;
  /* Export blockers name clips the user has to find; one action selects
     them on the timeline and moves the playhead to the earliest one, so a
     disabled export never leaves the user hunting for red marks. */
  const blockedClips = deliveryBlockers.flatMap((blocker) => {
    const clip = queries.clipById.get(blocker.clip_id);
    return clip === undefined ? [] : [clip];
  });

  const actions = createWorkspaceActions({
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
  });

  // oxlint-disable-next-line react/refs -- latest-value ref read only by the global keydown listener
  shortcutStateRef.current = {
    readOnly: queries.apply.isPending || queries.revertChange.isPending,
    canUndo: historyCommands.undo !== null,
    canRedo: historyCommands.redo !== null,
    canDelete: actions.canDeleteSelectedClips,
    togglePlayback: actions.togglePlayback,
    toggleSnap: () => session.setSnapEnabled((enabled) => !enabled),
    splitAtPlayhead: actions.splitAtPlayhead,
    deleteSelected: actions.deleteSelectedClips,
    undo: actions.undoEdit,
    redo: actions.redoEdit,
  };

  const suppressDialogMutationBanner = (session.externalConfirm?.kind === 'export' && (queries.exportProject.error !== null || queries.startRecording.error !== null))
    || (session.renameDialogOpen && queries.apply.error !== null)
    || (session.deleteDialogOpen && queries.deleteProject.error !== null);
  const visibleMutationError = suppressDialogMutationBanner ? null : queries.mutationError;
  const visibleQueryError = queries.queryError !== null && queries.queryErrorKey !== session.dismissedQueryErrorKey
    ? queries.queryError
    : null;
  const activeExecutions = queries.externalExecutions.filter(activityIsActive);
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

  return (
    <ProjectWorkspaceLayoutProvider
      key={current.id}
      projectId={current.id}
      defaultPreset={lens === 'quick' ? 'simple' : 'editing'}
    >
      <Page
        className="review-workbench"
        scroll={false}
      >
        <TitleBarPortal>
          <ProjectWorkspaceHeader
            current={current}
            lens={lens}
            onChangeLens={changeLens}
            agentStreaming={queries.agentChat.streaming}
            deliveryGatePending={deliveryGatePending}
            deliveryGateError={queries.deliveryGate.error}
            currentDeliveryGate={currentDeliveryGate}
            timelineEmpty={timelineEmpty}
            blockedClips={blockedClips}
            deliveryBlockers={deliveryBlockers}
            exportReadiness={readiness.kind}
            exportDisabledReason={exportDisabledReason}
            activeExecutions={activeExecutions}
            pendingExportChain={oneClickExport.pending}
            panelLabels={panelLabels}
            nativeShellAvailable={nativeShell.available}
            deletePending={queries.deleteProject.isPending}
            onBack={() => void navigate('/projects')}
            onOpenRename={actions.openRenameProject}
            onLocateBlockedClips={actions.locateBlockedClips}
            onShowAgentPanel={() => workspaceDock.current?.showPanel('agent')}
            onOpenTasks={() => session.setTaskDetailsOpen(true)}
            onOpenOutputs={() => void navigate(`/delivery?project=${encodeURIComponent(current.id)}`)}
            onImportInterchange={() => importTimelineInterchangeFile({
              nativeShell,
              current,
              assets: queries.mediaAssets.data?.items ?? [],
              mutate: actions.mutate,
            })}
            onExportInterchange={(format) => exportTimelineInterchangeFile({
              nativeShell,
              current,
              assets: queries.mediaAssets.data?.items ?? [],
              format,
            })}
            onOpenDeleteProject={() => {
              queries.deleteProject.reset();
              session.setDeleteDialogOpen(true);
            }}
            onOpenExportConfirm={() => {
              queries.exportProject.reset();
              session.setExternalConfirm({
                kind: 'export',
                draft: { encoder: 'auto', quality: 80, sourceRange: hasExportRange ? 'in_out' : 'sequence' },
              });
            }}
          />
        </TitleBarPortal>
        {session.sequenceTabIds.length > 1 ? (
          <ProjectSequenceTabs
            ids={session.sequenceTabIds}
            activeId={current.id}
            projects={queries.projects.data ?? []}
            onOpen={actions.openSequenceWorkspace}
            onClose={actions.closeSequenceWorkspace}
          />
        ) : null}
        <WorkspaceDockContent
          current={current}
          previewProject={previewProject}
          lens={lens}
          onChangeLens={changeLens}
          selected={selected}
          transportClip={transportClip}
          transportTimeSeconds={transportTimeSeconds}
          activePlaybackRange={activePlaybackRange}
          currentDeliveryGate={currentDeliveryGate}
          deliveryGatePending={deliveryGatePending}
          recordableClipIds={recordableClipIds}
          onStartOneClickExport={({ clipIds, encoder, quality, range }) => oneClickExport.start({
            projectId: current.id,
            revision: current.revision,
            clipIds,
            draft: {
              encoder: encoder === 'libopenh264' ? 'libopenh264' : 'auto',
              quality,
              sourceRange: range === null ? 'sequence' : 'in_out',
            },
            range,
          })}
          agentCursor={projectAgentCursor}
          followAgent={followAgent}
          onToggleFollowAgent={toggleFollowAgent}
          crossLensChangeNotice={hasProCrossLensChange}
          latestAgentChangeGroup={latestAgentChangeGroup}
          historyCommands={historyCommands}
          queries={queries}
          session={session}
          actions={actions}
          nativeShell={nativeShell}
          navigate={navigate}
          workspaceDock={workspaceDock}
          showSourcePanel={showSourcePanel}
          agentInitiatedJobIds={agentInitiatedJobIds}
          panelLabels={panelLabels}
        />
        <ProjectWorkspaceDialogs
          current={current}
          pendingFitEdit={session.pendingFitEdit}
          sourceFitMode={session.sourceFitMode}
          exportRangeStart={exportRangeStart}
          exportRangeEnd={exportRangeEnd}
          hasExportRange={hasExportRange}
          externalConfirm={session.externalConfirm}
          deliveryGatePending={deliveryGatePending}
          currentDeliveryGate={exportGate}
          exportDisabledReason={exportDisabledReason}
          exportRecordClips={readiness.kind === 'record_first' ? readiness.clipIds.flatMap((clipId) => queries.clipById.get(clipId) ?? []) : null}
          startRecordingPending={queries.startRecording.isPending}
          startRecordingError={queries.startRecording.error}
          exportProjectPending={queries.exportProject.isPending}
          exportProjectError={queries.exportProject.error}
          renameDialogOpen={session.renameDialogOpen}
          renameDraft={session.renameDraft}
          renameDisabledReason={actions.renameProjectDisabledReason}
          applyPending={queries.apply.isPending}
          applyError={queries.apply.error}
          deleteDialogOpen={session.deleteDialogOpen}
          deletePending={queries.deleteProject.isPending}
          deleteError={queries.deleteProject.error}
          taskDetailsOpen={session.taskDetailsOpen}
          externalExecutions={queries.externalExecutions}
          exportChainsByRecordingJobId={oneClickExport.chainsByRecordingJobId}
          pendingExportChain={oneClickExport.pending}
          cancelExportChainPending={queries.cancelExportChain.isPending}
          projectTasksPending={queries.projectTasks.isPending}
          projectTasksError={queries.projectTasks.isError}
          cancelTaskPending={queries.cancelTask.isPending}
          visibleMutationError={visibleMutationError}
          visibleQueryError={visibleQueryError}
          onChangeSourceFitMode={session.setSourceFitMode}
          onConfirmFitEdit={() => {
            if (session.pendingFitEdit === null || pendingFitResolution === null) return;
            const edit = session.pendingFitEdit;
            session.setPendingFitEdit(null);
            actions.addMediaAsset(edit.asset, edit.mode, undefined, edit.sourceRange, edit.sourcePatch, session.sourceFitMode);
          }}
          onCloseFitEdit={() => session.setPendingFitEdit(null)}
          onChangeExportDraft={(draft) => session.setExternalConfirm({ kind: 'export', draft })}
          onConfirmExport={() => {
            if (deliveryGatePending || queries.exportProject.isPending || queries.startRecording.isPending || session.externalConfirm?.kind !== 'export') return;
            const draft = session.externalConfirm.draft;
            if (draft.sourceRange === 'in_out' && !hasExportRange) return;
            if (readiness.kind === 'record_first') {
              if (exportDisabledReason !== undefined) return;
              void oneClickExport.start({
                projectId: current.id,
                revision: current.revision,
                clipIds: readiness.clipIds,
                draft,
                range: draft.sourceRange === 'in_out' && exportRangeStart !== null && exportRangeEnd !== null
                  ? { start: exportRangeStart, end: exportRangeEnd }
                  : null,
              }).then(() => session.setExternalConfirm(null), () => undefined);
              return;
            }
            if (readiness.kind !== 'ready') return;
            void queries.exportProject.mutateAsync({
              projectId: current.id,
              expectedRevision: current.revision,
              encoder: draft.encoder,
              quality: draft.quality,
              ...(draft.sourceRange === 'in_out' && exportRangeStart !== null && exportRangeEnd !== null
                ? { rangeStartSeconds: exportRangeStart, rangeEndSeconds: exportRangeEnd }
                : {}),
            }).then(() => {
              session.setExternalConfirm(null);
              toast.success(t`导出任务已启动`, {
                description: t`可在「作品任务」里查看进度，完成后可在成品文件中查看。`,
                action: { label: <Trans>查看任务</Trans>, onAction: () => session.setTaskDetailsOpen(true) },
              });
            }, () => undefined);
          }}
          onCloseExport={() => {
            if (queries.exportProject.isPending || queries.startRecording.isPending) return;
            queries.exportProject.reset();
            queries.startRecording.reset();
            session.setExternalConfirm(null);
          }}
          onDismissExportError={() => {
            queries.exportProject.reset();
            queries.startRecording.reset();
          }}
          onChangeRenameDraft={session.setRenameDraft}
          onConfirmRename={actions.confirmRenameProject}
          onCloseRename={() => {
            if (queries.apply.isPending) return;
            session.setRenameDialogOpen(false);
          }}
          onConfirmDelete={actions.confirmDeleteProject}
          onCloseDelete={() => {
            if (queries.deleteProject.isPending) return;
            queries.deleteProject.reset();
            session.setDeleteDialogOpen(false);
          }}
          onCloseTasks={() => session.setTaskDetailsOpen(false)}
          onCancelExecution={actions.cancelExecution}
          onCancelExportChain={oneClickExport.cancel}
          onOpenOutputs={() => void navigate(`/delivery?project=${encodeURIComponent(current.id)}`)}
          isRetryExecutionDisabled={actions.isRetryExecutionDisabled}
          onRetryExecution={actions.retryExecution}
          onRefetchProjectTasks={() => void queries.projectTasks.refetch()}
          onResetMutationErrors={queries.resetAllMutationErrors}
          onRetryFailedQueries={queries.retryFailedQueries}
          onDismissQueryError={() => session.setDismissedQueryErrorKey(queries.queryErrorKey)}
        />
      </Page>
    </ProjectWorkspaceLayoutProvider>
  );
}
