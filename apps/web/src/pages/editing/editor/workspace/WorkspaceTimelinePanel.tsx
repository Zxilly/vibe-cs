import { t } from '@lingui/core/macro';
import type { RefObject } from 'react';

import { toast } from '../../../../design/feedback';
import { projectMediaAssetKind } from '../../../../domain/editing/mediaDrag';
import type { AgentCursorSummary } from '../../../../domain/editing/ProjectAgentPanel';
import { ProjectTimeline } from '../../../../domain/editing/ProjectTimeline';
import type { ProjectWorkspaceDockHandle } from '../../../../domain/editing/ProjectWorkspaceDock';
import type { TimelineCrossTrackMovePlan } from '../../../../domain/editing/timelineEditing';
import type { Project, ProjectChangeGroup } from '../../../../shared/desktop/dto';
import type { WorkspaceQueries } from './useWorkspaceQueries';
import type { WorkspaceSession } from './useWorkspaceSession';
import type { WorkspaceActions } from './workspaceActions';

export function WorkspaceTimelinePanel({
  current,
  simpleMode = false,
  agentCursor = null,
  queries,
  session,
  actions,
  workspaceDock,
  transportTimeSeconds,
  latestAgentChangeGroup,
  historyCommands,
}: {
  readonly current: Project;
  readonly simpleMode?: boolean | undefined;
  readonly agentCursor?: AgentCursorSummary | null | undefined;
  readonly queries: WorkspaceQueries;
  readonly session: WorkspaceSession;
  readonly actions: WorkspaceActions;
  readonly workspaceDock: RefObject<ProjectWorkspaceDockHandle | null>;
  readonly transportTimeSeconds: number;
  readonly latestAgentChangeGroup: ProjectChangeGroup | null;
  readonly historyCommands: { readonly undo: ProjectChangeGroup | null; readonly redo: ProjectChangeGroup | null };
}) {
  return (
    <ProjectTimeline
      docked
      simpleMode={simpleMode}
      agentCursor={agentCursor}
      project={{
        id: current.id,
        revision: current.revision,
        document: current.document,
        readOnly: queries.apply.isPending || queries.revertChange.isPending,
      }}
      evidence={{
        deliveryStateByClipId: queries.deliveryStateByClipId,
        sourceMarkersByAssetId: queries.sourceMarkersByAssetId,
        renderPreviews: queries.renderPreviews.data ?? [],
        renderPreviewPending: queries.renderPreview.isPending || queries.clearRenderPreviews.isPending,
        nestedSequenceMediaByClipId: queries.nestedSequenceMediaByClipId,
        nestedSequencePending: queries.createNestedSequence.isPending || queries.refreshNestedSequence.isPending,
        reviewGroup: latestAgentChangeGroup,
      }}
      selection={{
        selectedClipId: session.selectedClipId,
        selectedClipIds: session.selectedClipIds,
        targetTrackId: session.targetTrackId,
        targetTrackIds: session.targetTrackIdList,
        syncLockedTrackIds: session.syncLockedTrackIdList,
        linkedSelectionEnabled: session.linkedSelectionEnabled,
        onSelectClip: actions.selectTimelineClip,
        onSelectClips: actions.selectTimelineClips,
        onPromoteClip: actions.promoteTimelineClip,
        onTargetTrack: (trackId, kind) => {
          const enable = !session.targetTrackIds.has(trackId);
          session.setTargetTrackIds((currentTargets) => {
            const next = new Set(currentTargets);
            if (enable) next.add(trackId);
            else next.delete(trackId);
            return next;
          });
          session.setTargetTrackId((currentTarget) => enable
            ? trackId
            : currentTarget === trackId ? [...session.targetTrackIds].findLast((id) => id !== trackId) ?? null : currentTarget);
          if (enable && (kind === 'video' || kind === 'audio')) {
            session.setMediaTargetTrackIds((targets) => ({
              ...targets,
              [kind]: trackId,
            }));
          }
        },
        onToggleSyncLock: (trackId, kind, allOfKind) => {
          session.setSyncLockedTrackIds((currentIds) => {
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
        onToggleLinkedSelection: () => session.setLinkedSelectionEnabled((value) => !value),
        onInspectClip: (clipId) => {
          session.setSelectedClipIds([clipId]);
          workspaceDock.current?.showPanel('inspector');
        },
        onMatchFrame: (clipId, sourceTime) => {
          session.setPlaying(false);
          session.setSelectedClipIds([clipId]);
          session.setMatchedSourceFrame({ clipId, sourceTime });
        },
      }}
      transport={{
        timelineTimeSeconds: transportTimeSeconds,
        timeDisplayMode: session.timeDisplayMode,
        onTimeDisplayModeChange: session.setTimeDisplayMode,
        rangeInSeconds: session.rangeInSeconds,
        rangeOutSeconds: session.rangeOutSeconds,
        playing: session.playing,
        loopPlaybackEnabled: session.loopPlaybackEnabled,
        snapEnabled: session.snapEnabled,
        onSeek: (seconds) => {
          session.setPlaying(false);
          actions.seekTimeline(seconds);
        },
        onRangeChange: (rangeIn, rangeOut) => {
          session.setRangeInSeconds(rangeIn);
          session.setRangeOutSeconds(rangeOut);
        },
        onTogglePlayback: actions.togglePlayback,
        onToggleLoopPlayback: () => session.setLoopPlaybackEnabled((enabled) => !enabled),
        onToggleSnap: () => session.setSnapEnabled((enabled) => !enabled),
        onShuttle: actions.shuttlePlayback,
      }}
      editing={{
        onReplaceClip: actions.replaceTimelineClip,
        onReplaceTrack: (track) => actions.mutate(
          `修改轨道 ${track.name}`,
          { kind: 'track', track_id: track.id },
          [{ op: 'replace_track', track_id: track.id, track }],
        ),
        onReplaceTrackClips: (trackId, clips) => actions.mutateTrackClipUpdates([{ trackId, clips }]),
        onReplaceTrackClipGroups: actions.mutateTrackClipUpdates,
        onApplyCrossTrackMove: (plan: TimelineCrossTrackMovePlan) => {
          actions.mutateTrackEdit(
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
        onReplaceClips: (clips, intent) => actions.mutate(
          intent === 'group'
            ? clips.every((clip) => clip.group_id === null) ? `取消组合片段` : `组合片段`
            : clips.every((clip) => clip.link_group_id === null) ? `取消链接片段` : `链接片段`,
          { kind: 'project' },
          clips.map((clip) => ({ op: 'replace_clip', clip_id: clip.id, clip })),
        ),
        onPreviewClips: session.setTimelinePreviewClips,
        onPreviewRollingEdit: session.setTimelineRollingPreview,
        onPreviewSlideEdit: session.setTimelineSlidePreview,
        onTrimPlaybackRangeChange: session.setTrimPlaybackRange,
        onInsertTrack: (track, index) => actions.mutate(
          `添加轨道 ${track.name}`,
          { kind: 'project' },
          [{ op: 'insert_track', index, track }],
        ),
        onRemoveTrack: (trackId) => actions.mutate(
          `删除轨道`,
          { kind: 'track', track_id: trackId },
          [{ op: 'remove_track', track_id: trackId }],
        ),
        onReorderTracks: (trackIds) => actions.mutate(
          `重排轨道`,
          { kind: 'project' },
          [{ op: 'reorder_tracks', track_ids: [...trackIds] }],
        ),
        onReplaceMarkers: (markers) => actions.mutate(
          `更新标记`,
          { kind: 'project' },
          [{ op: 'replace_markers', markers: [...markers] }],
        ),
        onReplaceSettings: (settings) => actions.mutate(
          `更新时间轴设置`,
          { kind: 'project' },
          [{ op: 'replace_settings', settings }],
        ),
        onDropMediaAsset: ({ assetId, trackId, timeSeconds, mode }) => {
          const asset = queries.mediaAssets.data?.items.find((candidate) => candidate.id === assetId);
          if (asset === undefined) return;
          if (trackId === null) {
            actions.addMediaAsset(asset, mode, { trackId: null, timeSeconds });
            return;
          }
          const track = current.document.tracks.find((candidate) => candidate.id === trackId);
          if (track === undefined || track.locked || track.kind !== projectMediaAssetKind(asset)) return;
          actions.addMediaAsset(asset, mode, { trackId, timeSeconds });
        },
      }}
      services={{
        onRenderPreview: (start, end) => queries.renderPreview.mutate({
          rangeStartSeconds: start,
          rangeEndSeconds: end,
        }, {
          onSuccess: () => toast.info(t`已开始渲染入点到出点预览`),
        }),
        onClearRenderPreviews: () => queries.clearRenderPreviews.mutate(undefined, {
          onSuccess: () => toast.success(t`时间轴预览文件已删除`),
        }),
        onCreateNestedSequence: (clipIds, name) => queries.createNestedSequence.mutate({
          baseRevision: current.revision,
          name,
          clipIds,
        }, {
          onSuccess: ({ nested_project: nested }) => {
            toast.success(t`已创建嵌套序列「${nested.name}」`);
            actions.openSequenceWorkspace(nested.id);
          },
        }),
        onOpenNestedSequence: actions.openSequenceWorkspace,
        onRefreshNestedSequence: (clipId) => queries.refreshNestedSequence.mutate({
          clipId,
          baseRevision: current.revision,
        }, {
          onSuccess: () => toast.info(t`已开始刷新嵌套序列`),
        }),
      }}
      history={{
        canRevertReview: latestAgentChangeGroup !== null && latestAgentChangeGroup.operations.length > 0,
        onRevertReview: actions.revertAgentReview,
        canUndo: historyCommands.undo !== null,
        onUndo: actions.undoEdit,
        canRedo: historyCommands.redo !== null,
        onRedo: actions.redoEdit,
      }}
    />
  );
}
