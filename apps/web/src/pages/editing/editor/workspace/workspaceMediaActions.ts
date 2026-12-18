import { t } from '@lingui/core/macro';

import { dataErrorMessage } from '../../../../data/errors';
import type { NativeShell } from '../../../../data/nativeShell';
import { toast } from '../../../../design/feedback';
import { mediaAssetEditDuration, projectMediaAssetKind } from '../../../../domain/editing/mediaDrag';
import type { ProjectSourcePatch, ProjectSourcePatchTargets, ProjectSourceRange } from '../../../../domain/editing/ProjectMediaWorkspace';
import {
  planSourceMediaEdit,
  replaceTimelineClipSource,
  resolveSourceMediaFit,
  type SourceMediaFitMode,
} from '../../../../domain/editing/sourceMediaEditing';
import { snapTimeToFrame } from '../../../../domain/editing/timelineInteraction';
import type {
  MediaAsset,
  Project,
  ProjectEditOperation,
  ProjectPatchResult,
  ProjectPatchScope,
  TimelineClip,
  TimelineTrack,
} from '../../../../shared/desktop/dto';
import type { WorkspaceQueries } from './useWorkspaceQueries';
import type { WorkspaceSession } from './useWorkspaceSession';

export function createWorkspaceMediaActions({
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
}: {
  readonly current: Project;
  readonly queries: WorkspaceQueries;
  readonly session: WorkspaceSession;
  readonly nativeShell: NativeShell;
  readonly selected: { readonly track: TimelineTrack; readonly clip: TimelineClip } | null;
  readonly transportTimeSeconds: number;
  readonly exportRangeStart: number | null;
  readonly exportRangeEnd: number | null;
  readonly hasExportRange: boolean;
  readonly mutate: (
    summary: string,
    scope: ProjectPatchScope,
    operations: ProjectEditOperation[],
    onSuccess?: (result: ProjectPatchResult) => void,
  ) => void;
  readonly mutateTrackEdit: (
    summary: string,
    operations: readonly ProjectEditOperation[],
    onSuccess?: (result: ProjectPatchResult) => void,
  ) => void;
}) {
  const mediaTargetTrack = (asset: MediaAsset, preferredTrackId = session.targetTrackId): TimelineTrack | null => {
    const desiredKind = projectMediaAssetKind(asset);
    if (preferredTrackId === null) return null;
    const explicit = current.document.tracks.find((track) => track.id === preferredTrackId) ?? null;
    return explicit?.kind === desiredKind ? explicit : null;
  };
  const sourcePatchTrackPlan = (asset: MediaAsset, sourcePatch: ProjectSourcePatch) => {
    const videoTrack = sourcePatch.video
      ? current.document.tracks.find((track) => track.id === session.mediaTargetTrackIds.video && track.kind === 'video' && !track.locked) ?? null
      : null;
    const embeddedAudio = sourcePatch.audio
      && sourcePatch.video
      && asset.has_audio
      && videoTrack?.id === current.document.story_track_id;
    const audioTrack = sourcePatch.audio && !embeddedAudio
      ? current.document.tracks.find((track) => track.id === session.mediaTargetTrackIds.audio && track.kind === 'audio' && !track.locked)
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
    placement?: { readonly trackId: string | null; readonly timeSeconds: number },
    sourceRange?: ProjectSourceRange,
    sourcePatch: ProjectSourcePatch = {
      video: projectMediaAssetKind(asset) === 'video',
      audio: projectMediaAssetKind(asset) === 'audio',
    },
    fitMode?: SourceMediaFitMode,
  ) => {
    const mediaDuration = mediaAssetEditDuration(asset);
    if (mediaDuration === null) return;
    const sequenceRange = hasExportRange && exportRangeStart !== null && exportRangeEnd !== null
      ? { start: exportRangeStart, end: exportRangeEnd }
      : null;
    const sourceDuration = sourceRange === undefined ? null : sourceRange.sourceOut - sourceRange.sourceIn;
    if (placement === undefined
      && sourceRange !== undefined
      && sequenceRange !== null
      && fitMode === undefined
      && sourceDuration !== null
      && Math.abs(sourceDuration - (sequenceRange.end - sequenceRange.start)) > 0.5 / current.document.fps) {
      session.setPendingFitEdit({ asset, mode, sourceRange, sourcePatch });
      session.setSourceFitMode('fit_to_fill');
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
    const autoCreateTrack = placement !== undefined && placement.trackId === null;
    const directTarget = placement === undefined || placement.trackId === null
      ? null
      : mediaTargetTrack(asset, placement.trackId);
    const assetKind = projectMediaAssetKind(asset);
    const effectivePatch = placement === undefined
      ? sourcePatch
      : autoCreateTrack
        ? {
            video: assetKind === 'video',
            audio: assetKind === 'audio' || (assetKind === 'video' && asset.has_audio),
          }
        : {
            video: directTarget?.kind === 'video',
            audio: directTarget?.kind === 'audio'
              || (directTarget?.kind === 'video' && asset.has_audio),
          };
    if (placement === undefined && !canApplySourcePatch(asset, effectivePatch)) return;
    const patchPlan = sourcePatchTrackPlan(asset, effectivePatch);
    const directAudioPlan = sourcePatchTrackPlan(asset, { video: false, audio: effectivePatch.audio });
    const plan = placement === undefined
      ? patchPlan
      : autoCreateTrack
        ? {
            videoTrack: null,
            audioTrack: assetKind === 'audio' ? null : directAudioPlan.audioTrack,
            embeddedAudio: false,
          }
        : {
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
      ...(autoCreateTrack
        ? { newVideoTrackName: t`视频轨道 ${current.document.tracks.filter((candidate) => candidate.kind === 'video').length + 1}` }
        : {}),
      newAudioTrackName: t`音频轨道 ${current.document.tracks.filter((candidate) => candidate.kind === 'audio').length + 1}`,
      createId: () => globalThis.crypto.randomUUID(),
    });
    if (editPlan === null) return;
    const needsInsertedTrackCallback = editPlan.insertedVideoTrackIndex !== null || editPlan.insertedAudioTrackIndex !== null;
    mutateTrackEdit(
      `${mode === 'insert' ? '插入' : '覆盖'}素材 ${asset.name}`,
      editPlan.operations,
      !needsInsertedTrackCallback ? undefined : ({ project: updated }) => {
        const insertedVideoTrack = editPlan.insertedVideoTrackIndex === null
          ? undefined
          : updated.document.tracks[editPlan.insertedVideoTrackIndex];
        const insertedAudioTrack = editPlan.insertedAudioTrackIndex === null
          ? undefined
          : updated.document.tracks[editPlan.insertedAudioTrackIndex];
        const primaryTrack = insertedVideoTrack ?? insertedAudioTrack;
        const insertedClip = primaryTrack?.clips.find((clip) => (
          clip.material.kind === 'asset'
          && clip.material.asset_id === asset.id
          && Math.abs(clip.placement.start - editTimeSeconds) <= 1 / current.document.fps
        ));
        if (insertedVideoTrack !== undefined) {
          session.setMediaTargetTrackIds((targets) => ({ ...targets, video: insertedVideoTrack.id }));
        }
        if (insertedAudioTrack !== undefined) {
          session.setMediaTargetTrackIds((targets) => ({ ...targets, audio: insertedAudioTrack.id }));
        }
        if (insertedClip !== undefined) {
          session.setSelectedClipIds([insertedClip.id]);
        }
      },
    );
    if (editPlan.selectedVideoTrackId !== null && editPlan.insertedVideoTrackIndex === null) {
      session.setMediaTargetTrackIds((targets) => ({ ...targets, video: editPlan.selectedVideoTrackId }));
    }
    if (editPlan.selectedAudioTrackId !== null && editPlan.insertedAudioTrackIndex === null) {
      session.setMediaTargetTrackIds((targets) => ({ ...targets, audio: editPlan.selectedAudioTrackId }));
    }
    session.setSelectedClipIds(editPlan.insertedClipIds);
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
    session.setSelectedClipIds([replacement.id]);
  };
  const importProjectMediaPaths = async (paths: readonly string[]) => {
    if (!nativeShell.available || paths.length === 0) return;
    const results = await Promise.allSettled(
      paths.map((path) => queries.importMedia.mutateAsync({ path, projectId: current.id })),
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
  };
  const importProjectMedia = async () => {
    if (!nativeShell.available) return;
    try {
      const paths = await nativeShell.chooseFiles({ title: t`导入项目素材` });
      if (paths.length === 0) return;
      await importProjectMediaPaths(paths);
    } catch (cause: unknown) {
      toast.error(t`未能打开素材选择器`, { description: dataErrorMessage(cause) ?? undefined });
    }
  };
  const relinkProjectMedia = async (asset: MediaAsset) => {
    if (!nativeShell.available) return;
    try {
      const [path] = await nativeShell.chooseFiles({ title: t`重新定位 ${asset.name}` });
      if (path === undefined) return;
      await queries.relinkMedia.mutateAsync({ id: asset.id, path });
      session.setMediaPanelEpoch((epoch) => epoch + 1);
      toast.success(t`已重新定位「${asset.name}」`);
    } catch (cause: unknown) {
      toast.error(t`重新定位素材失败`, { description: dataErrorMessage(cause) ?? undefined });
    }
  };

  return {
    sourcePatchTargets,
    canApplySourcePatch,
    addMediaAsset,
    replacementClipForAsset,
    replaceSelectedClipSource,
    importProjectMedia,
    importProjectMediaPaths,
    relinkProjectMedia,
  };
}
