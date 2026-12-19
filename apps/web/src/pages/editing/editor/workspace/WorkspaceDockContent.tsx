import { CameraEditorProvider } from '../../../../domain/editing/CameraEditor';
import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { FolderOpen, MousePointerClick, Sparkles } from 'lucide-react';
import { lazy, Suspense, useState, type RefObject } from 'react';
import type { NavigateFunction } from 'react-router-dom';

import type { NativeShell } from '../../../../data/nativeShell';
import { Skeleton } from '../../../../design/data';
import { toast } from '../../../../design/feedback';
import { Button } from '../../../../design/primitives';
import { useExternalConfirmationExecutor } from '../../../../domain/agent/useExternalConfirmationExecutor';
import { planAutomateToSequence } from '../../../../domain/editing/automateSequence';
import { ClipInspector } from '../../../../domain/editing/ClipInspector';
import { DemoHighlightPickerDrawer } from '../../../../domain/editing/DemoHighlightPickerDrawer';
import type { AgentCursorSummary } from '../../../../domain/editing/ProjectAgentPanel';
import { ProjectMediaWorkspace, type ProjectMediaWorkspaceProps } from '../../../../domain/editing/ProjectMediaWorkspace';
import { ProjectWorkspaceDock, type ProjectWorkspaceDockHandle } from '../../../../domain/editing/ProjectWorkspaceDock';
import type { ProjectEditingLens, ProjectWorkspacePanel } from '../../../../domain/editing/projectWorkspaceLayout';
import { sameTimelineClip, trimRippleClip } from '../../../../domain/editing/timelineEditing';
import { clipLocalTimeAtSourceTime, clipSourceTimeAtLocalTime } from '../../../../domain/editing/timelineInteraction';
import { TimelineProgramMonitor } from '../../../../domain/editing/TimelineProgramMonitor';
import type { Project, ProjectChangeGroup, ProjectDeliveryGate, TimelineClip, TimelineTrack } from '../../../../shared/desktop/dto';
import type { WorkspaceQueries } from './useWorkspaceQueries';
import type { WorkspaceSession } from './useWorkspaceSession';
import type { WorkspaceActions } from './workspaceActions';
import { WorkspaceTimelinePanel } from './WorkspaceTimelinePanel';

const AgentPanel = lazy(() => import('../../../../domain/editing/ProjectAgentPanel').then((module) => ({ default: module.AgentPanel })));
const AudioTrackMixer = lazy(() => import('../../../../domain/editing/AudioTrackMixer').then((module) => ({ default: module.AudioTrackMixer })));
const ClipCameraInspection = lazy(() => import('../../../../domain/editing/ClipCameraInspection').then((module) => ({ default: module.ClipCameraInspection })));
const TacticalPreview = lazy(() => import('./TacticalPreview').then((module) => ({ default: module.TacticalPreview })));

const EMPTY_CLIP_IDS: readonly string[] = [];

export function WorkspaceDockContent({
  current,
  previewProject,
  lens,
  onChangeLens,
  selected,
  transportClip,
  transportTimeSeconds,
  activePlaybackRange,
  currentDeliveryGate,
  deliveryGatePending,
  recordableClipIds = EMPTY_CLIP_IDS,
  onStartOneClickExport,
  agentCursor = null,
  followAgent = true,
  onToggleFollowAgent,
  crossLensChangeNotice = false,
  latestAgentChangeGroup,
  historyCommands,
  queries,
  session,
  actions,
  nativeShell,
  navigate,
  workspaceDock,
  showSourcePanel,
  agentInitiatedJobIds,
  panelLabels,
}: {
  readonly current: Project;
  readonly previewProject: Project;
  readonly lens: ProjectEditingLens;
  readonly onChangeLens: (lens: ProjectEditingLens) => void;
  readonly selected: { readonly track: TimelineTrack; readonly clip: TimelineClip } | null;
  readonly transportClip: TimelineClip | null;
  readonly transportTimeSeconds: number;
  readonly activePlaybackRange: { readonly start: number; readonly end: number } | null;
  readonly currentDeliveryGate: ProjectDeliveryGate | null;
  readonly deliveryGatePending: boolean;
  readonly recordableClipIds?: readonly string[];
  readonly onStartOneClickExport?: ((options: {
    readonly clipIds: readonly string[];
    readonly encoder: string;
    readonly quality: number;
    readonly range: { readonly start: number; readonly end: number } | null;
  }) => Promise<void>) | undefined;
  readonly agentCursor?: AgentCursorSummary | null | undefined;
  readonly followAgent?: boolean | undefined;
  readonly onToggleFollowAgent?: (() => void) | undefined;
  readonly crossLensChangeNotice?: boolean | undefined;
  readonly latestAgentChangeGroup: ProjectChangeGroup | null;
  readonly historyCommands: { readonly undo: ProjectChangeGroup | null; readonly redo: ProjectChangeGroup | null };
  readonly queries: WorkspaceQueries;
  readonly session: WorkspaceSession;
  readonly actions: WorkspaceActions;
  readonly nativeShell: NativeShell;
  readonly navigate: NavigateFunction;
  readonly workspaceDock: RefObject<ProjectWorkspaceDockHandle | null>;
  readonly showSourcePanel: () => void;
  readonly agentInitiatedJobIds: RefObject<Set<string>>;
  readonly panelLabels: Readonly<Record<ProjectWorkspacePanel, string>>;
}) {
  const [inspectingClip, setInspectingClip] = useState<string | null>(null);
  const [highlightPickerOpen, setHighlightPickerOpen] = useState(false);
  const simpleMode = lens === 'quick';
  const externalExecutor = useExternalConfirmationExecutor({
    currentProjectId: current.id,
    onDeletedCurrentProject: () => void navigate('/projects', { replace: true }),
  });

  const renderMediaWorkspace = (children: ProjectMediaWorkspaceProps['children']) => (
    <ProjectMediaWorkspace
      simpleMode={simpleMode}
      previewEpoch={session.mediaPanelEpoch}
      sourceActive={session.sourceActive}
      onShowSource={showSourcePanel}
      assets={queries.mediaAssets.data?.items ?? []}
      timelineTracks={current.document.tracks}
      deliveryStateByClipId={queries.deliveryStateByClipId}
      projectFps={current.document.fps}
      selectedTimelineClipId={session.selectedClipId}
      matchedSourceFrame={session.matchedSourceFrame}
      pending={queries.mediaAssets.isPending}
      busy={queries.apply.isPending || queries.relinkMedia.isPending || queries.deleteMedia.isPending || queries.replaceAssetMarkers.isPending || queries.generateMediaProxy.isPending || queries.createMulticam.isPending}
      proxiesEnabled={current.document.settings.use_media_proxies}
      generatingProxyAssetId={queries.generateMediaProxy.variables ?? null}
      proxyCleanupBusy={queries.cleanupMediaProxies.isPending}
      sequenceMarkerCount={current.document.markers.length}
      canEditAsset={actions.canApplySourcePatch}
      sourcePatchTargets={actions.sourcePatchTargets}
      importAvailable={nativeShell.available}
      relinkAvailable={nativeShell.available}
      importing={queries.importMedia.isPending}
      onCreateFromDemo={() => setHighlightPickerOpen(true)}
      onSelectTimelineClip={(clipId, startSeconds) => {
        session.setPlaying(false);
        session.setSelectedClipIds([clipId]);
        actions.seekTimeline(startSeconds);
      }}
      onImport={() => void actions.importProjectMedia()}
      onImportPaths={(paths) => void actions.importProjectMediaPaths(paths)}
      onInsert={(asset, sourceRange, sourcePatch) => actions.addMediaAsset(asset, 'insert', undefined, sourceRange, sourcePatch)}
      onOverwrite={(asset, sourceRange, sourcePatch) => actions.addMediaAsset(asset, 'overwrite', undefined, sourceRange, sourcePatch)}
      canReplace={(asset, sourceRange) => actions.replacementClipForAsset(asset, sourceRange) !== null}
      onReplace={actions.replaceSelectedClipSource}
      onRelink={(asset) => void actions.relinkProjectMedia(asset)}
      onDelete={(asset) => queries.deleteMedia.mutateAsync(asset.id).then(() => {
        toast.success(t`已从项目移除「${asset.name}」`);
      })}
      onReplaceAssetMarkers={(asset, markers) => queries.replaceAssetMarkers.mutate({ id: asset.id, markers })}
      onGenerateProxy={(asset) => queries.generateMediaProxy.mutate(asset.id, {
        onSuccess: () => toast.success(t`已开始或完成「${asset.name}」的代理生成`),
      })}
      onCleanupProxies={() => queries.cleanupMediaProxies.mutate(undefined, {
        onSuccess: () => toast.success(t`代理媒体已清理`),
      })}
      onToggleProxies={() => actions.mutate(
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
        actions.mutateTrackClipUpdates([{ trackId: operation.track_id, clips: operation.clips }]);
        session.setSelectedClipIds(plan.insertedClipIds);
      }}
      onCreateMulticam={(request) => queries.createMulticam.mutate({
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
      simpleMode={simpleMode}
      project={previewProject}
      deliveryStateByClipId={queries.deliveryStateByClipId}
      mediaAssetsById={queries.mediaAssetsById}
      useMediaProxies={current.document.settings.use_media_proxies}
      renderPreviews={queries.renderPreviews.data ?? []}
      nestedSequenceMediaByClipId={queries.nestedSequenceMediaByClipId}
      timelineTimeSeconds={transportTimeSeconds}
      seekRevision={session.seekRevision}
      timeDisplayMode={session.timeDisplayMode}
      selectedClipId={session.selectedClipId}
      readOnly={queries.apply.isPending || selected?.track.locked === true}
      playing={session.playing}
      playbackRate={session.playbackRate}
      loopEnabled={session.loopPlaybackEnabled}
      rollingPreview={session.timelineRollingPreview}
      slidePreview={session.timelineSlidePreview}
      playbackRange={activePlaybackRange}
      onTogglePlayback={actions.togglePlayback}
      onToggleLoop={() => session.setLoopPlaybackEnabled((enabled) => !enabled)}
      onPlaybackRateChange={session.setPlaybackRate}
      onShuttle={actions.shuttlePlayback}
      onStepFrame={actions.stepTimelineFrame}
      onTimelineTimeChange={actions.seekTimeline}
      onPlaybackEnd={() => session.setPlaying(false)}
      onReplaceClip={actions.replaceTimelineClip}
      multicamSwitchPending={queries.switchMulticamAngle.isPending}
      onSwitchMulticamAngle={(groupId, angle, time) => queries.switchMulticamAngle.mutate({
        baseRevision: current.revision,
        groupId,
        angle,
        timelineTime: time,
      })}
    />
  );

  const tacticalPanel = (
    <Suspense fallback={(
      <div className="p-3" role="status" aria-label={t`加载中`} aria-busy="true">
        <Skeleton className="h-20" />
      </div>
    )}>
      <TacticalPreview
        selected={transportClip}
        timelineTimeSeconds={transportTimeSeconds}
        showHeader={false}
      />
    </Suspense>
  );

  const timelinePanel = (
    <WorkspaceTimelinePanel
      current={current}
      simpleMode={simpleMode}
      agentCursor={agentCursor}
      queries={queries}
      session={session}
      actions={actions}
      workspaceDock={workspaceDock}
      transportTimeSeconds={transportTimeSeconds}
      latestAgentChangeGroup={latestAgentChangeGroup}
      historyCommands={historyCommands}
    />
  );

  const agentPanel = (
    <Suspense fallback={(
      <div className="p-3" role="status" aria-label={t`加载中`} aria-busy="true">
        <Skeleton className="h-20" />
      </div>
    )}>
      <AgentPanel
        draftMessage={session.agentDraft}
        onDraftChange={session.setAgentDraft}
        showHeader={false}
        session={queries.agentSession.data ?? null}
        sessions={queries.agentSessions.data?.items ?? []}
        onSelectSession={actions.selectAgentSession}
        chat={queries.agentChat}
        creatingSession={queries.createAgentSession.isPending}
        selectedClipId={session.selectedClipId}
        onSend={actions.sendToAgent}
        changeGroups={queries.groups.data ?? []}
        agentReady={queries.agentStatus.data?.configured === true}
        agentStatusPending={queries.agentStatus.isPending}
        deliveryReady={currentDeliveryGate?.ready === true}
        deliveryGatePending={deliveryGatePending}
        canRecordAndExport={recordableClipIds.length > 0 && recordableClipIds.length === (currentDeliveryGate?.blockers.length ?? 0)}
        externalExecutions={queries.agentExternalExecutions}
        executionActionPending={queries.cancelTask.isPending}
        onCancelExecution={actions.cancelExecution}
        onRetryExecution={actions.retryExecution}
        retryExecutionDisabled={actions.isRetryExecutionDisabled}
        onOpenOutputs={() => void navigate(`/delivery?project=${encodeURIComponent(current.id)}`)}
        onOpenAgentSettings={() => void navigate('/settings?section=ai&item=model')}
        onOpenExternalUrl={nativeShell.openExternalUrl}
        confirming={queries.appendAgentEntry.isPending || queries.startRecording.isPending || queries.exportProject.isPending || externalExecutor.pending}
        projectId={current.id}
        projectRevision={current.revision}
        canRevertReview={latestAgentChangeGroup !== null && latestAgentChangeGroup.operations.length > 0}
        onRevertReview={actions.revertAgentReview}
        onNewSession={actions.startNewAgentSession}
        agentCursor={agentCursor}
        followAgent={followAgent}
        onToggleFollowAgent={onToggleFollowAgent}
        crossLensChangeNotice={crossLensChangeNotice}
        onSwitchToProLens={() => onChangeLens('multitrack')}
        onConfirmRecording={async (toolCallId, confirmation) => {
          if (confirmation.projectId !== current.id || confirmation.baseRevision !== current.revision) return;
          const job = await queries.startRecording.mutateAsync({
            projectId: confirmation.projectId,
            expectedRevision: confirmation.baseRevision,
            clipIds: confirmation.clipIds,
          });
          agentInitiatedJobIds.current.add(job.job_id);
          await actions.appendToolDecision(toolCallId, 'approved', t`允许 Agent 请求的录制操作。`);
          toast.success(t`录制任务已启动`, {
            action: { label: <Trans>查看任务</Trans>, onAction: () => session.setTaskDetailsOpen(true) },
          });
        }}
        onConfirmExport={async (toolCallId, confirmation) => {
          if (confirmation.projectId !== current.id || confirmation.baseRevision !== current.revision || deliveryGatePending) return;
          const range = confirmation.rangeStartSeconds !== undefined && confirmation.rangeEndSeconds !== undefined
            ? { start: confirmation.rangeStartSeconds, end: confirmation.rangeEndSeconds }
            : null;
          if (currentDeliveryGate?.ready !== true) {
            const canAutoRecord = recordableClipIds.length > 0
              && recordableClipIds.length === (currentDeliveryGate?.blockers.length ?? 0);
            if (!canAutoRecord || onStartOneClickExport === undefined) return;
            await onStartOneClickExport({
              clipIds: confirmation.clipIds.length > 0 ? confirmation.clipIds : recordableClipIds,
              encoder: confirmation.encoder ?? 'auto',
              quality: confirmation.quality ?? 80,
              range,
            });
            await actions.appendToolDecision(toolCallId, 'approved', t`允许 Agent 请求的自动录制并导出操作。`);
            return;
          }
          const job = await queries.exportProject.mutateAsync({
            projectId: confirmation.projectId,
            expectedRevision: confirmation.baseRevision,
            ...(confirmation.encoder === undefined ? {} : { encoder: confirmation.encoder }),
            ...(confirmation.quality === undefined ? {} : { quality: confirmation.quality }),
            ...(range === null ? {} : { rangeStartSeconds: range.start, rangeEndSeconds: range.end }),
          });
          agentInitiatedJobIds.current.add(job.job_id);
          await actions.appendToolDecision(toolCallId, 'approved', t`允许 Agent 请求的导出操作。`);
          toast.success(t`导出任务已启动`, {
            action: { label: <Trans>查看任务</Trans>, onAction: () => session.setTaskDetailsOpen(true) },
          });
        }}
        onConfirmExternalExecution={async (toolCallId, confirmation) => {
          const outcome = await externalExecutor.execute(confirmation);
          await actions.appendToolDecision(toolCallId, 'approved', outcome);
        }}
        onRejectConfirmation={async (toolCallId) => {
          await actions.appendToolDecision(toolCallId, 'rejected', t`拒绝这次外部执行请求。`);
        }}
      />
    </Suspense>
  );

  const mixerPanel = (
    <Suspense fallback={(
      <div className="p-3" role="status" aria-label={t`加载中`} aria-busy="true">
        <Skeleton className="h-20" />
      </div>
    )}>
      <AudioTrackMixer
        tracks={current.document.tracks}
        storyTrackId={current.document.story_track_id}
        timelineTimeSeconds={transportTimeSeconds}
        durationSeconds={current.document.duration_seconds}
        fps={current.document.fps}
        playing={session.playing}
        showHeader={false}
        onReplaceTrack={(track) => actions.mutate(
          `混音轨 ${track.name}`,
          { kind: 'track', track_id: track.id },
          [{ op: 'replace_track', track_id: track.id, track }],
        )}
      />
    </Suspense>
  );

  const replaceClip = (clip: TimelineClip) => {
    const track = selected?.track ?? null;
    const currentClip = track?.clips.find((candidate) => candidate.id === clip.id);
    if (track === null || track.locked || currentClip === undefined || sameTimelineClip(currentClip, clip)) return;
    if (track.id === current.document.story_track_id) {
      actions.mutateTrackClipUpdates([{ trackId: track.id, clips: trimRippleClip(track.clips, clip) }]);
    } else {
      actions.mutate(
        `修改 ${clip.name}`,
        { kind: 'track', track_id: track?.id ?? current.document.story_track_id },
        [{ op: 'replace_clip', clip_id: clip.id, clip }],
      );
    }
  };
  const inspectorPanel = (
    <section className="h-full min-h-0 overflow-y-auto p-3" aria-label={t`片段属性`}>
      <ClipInspector
        simpleMode={simpleMode}
        cameraPreview={selected?.clip.capture_intent == null ? null : inspectingClip !== selected.clip.id ? (
          <Button variant="secondary" size="sm" onClick={() => setInspectingClip(selected.clip.id)}>
            <Trans>检查镜头</Trans>
          </Button>
        ) : (
          <Suspense fallback={(
            <div className="mt-3 border-t border-divider pt-3" role="status" aria-label={t`加载中`} aria-busy="true">
              <Skeleton className="h-12" />
            </div>
          )}>
            <ClipCameraInspection
              projectId={current.id}
              revision={current.revision}
              clipId={selected.clip.id}
              sourceTimeSeconds={clipSourceTimeAtLocalTime(selected.clip, transportTimeSeconds - selected.clip.placement.start)}
              onSourceTimeChange={(seconds) => actions.seekTimeline(selected.clip.placement.start + clipLocalTimeAtSourceTime(selected.clip, seconds))}
              onFocusProgramMonitor={() => workspaceDock.current?.showPanel('program')}
            />
          </Suspense>
        )}
        selected={selected}
        readOnly={selected?.track.locked === true}
        timelineTimeSeconds={transportTimeSeconds}
        fps={current.document.fps}
        onSeek={actions.seekTimeline}
        onDelete={actions.deleteClipById}
        emptyActions={(
          <>
            <Button variant="primary" size="sm" className="w-full justify-center gap-1.5" onClick={() => workspaceDock.current?.showPanel('agent')}>
              <Sparkles className="size-3.5" aria-hidden="true" /><Trans>询问 Agent</Trans>
            </Button>
            <Button
              variant="secondary"
              size="sm"
              className="w-full justify-center gap-1.5"
              disabled={queries.allClips.length === 0}
              disabledReason={queries.allClips.length === 0 ? t`时间线还没有片段` : undefined}
              onClick={() => {
                const first = queries.allClips[0];
                if (first !== undefined) session.setSelectedClipIds([first.id]);
              }}
            >
              <MousePointerClick className="size-3.5" aria-hidden="true" /><Trans>选择第一个片段</Trans>
            </Button>
            <Button variant="secondary" size="sm" className="w-full justify-center gap-1.5" onClick={() => workspaceDock.current?.showPanel('project')}>
              <FolderOpen className="size-3.5" aria-hidden="true" /><Trans>打开项目素材</Trans>
            </Button>
          </>
        )}
        onReplace={replaceClip}
      />
    </section>
  );

  const dockPanels = {
    inspector: inspectorPanel,
    program: programPanel,
    tactical: tacticalPanel,
    timeline: timelinePanel,
    agent: agentPanel,
    mixer: mixerPanel,
  } as const;

  return renderMediaWorkspace((mediaPanels) => (
    <CameraEditorProvider projectId={current.id} revision={current.revision}
      clip={selected?.clip ?? null} activeId={transportClip?.id}
      time={transportTimeSeconds}
      playing={session.playing}
      onPause={() => session.setPlaying(false)}
      disabled={session.playing || queries.apply.isPending || selected?.track.locked === true}
      replace={replaceClip} seek={actions.seekTimeline}>
    <ProjectWorkspaceDock
      ref={workspaceDock}
      projectId={current.id}
      panels={{ ...dockPanels, ...mediaPanels }}
      labels={panelLabels}
      onPanelVisibilityChange={session.handlePanelVisibilityChange}
    />
    <DemoHighlightPickerDrawer
      open={highlightPickerOpen}
      onClose={() => setHighlightPickerOpen(false)}
      project={current}
      onOpenFullLibrary={() => {
        setHighlightPickerOpen(false);
        void navigate(`/library?project=${encodeURIComponent(current.id)}`);
      }}
      onAddedClip={(startSeconds) => {
        session.setPlaying(false);
        actions.seekTimeline(startSeconds);
      }}
    />
    </CameraEditorProvider>
  ));
}
