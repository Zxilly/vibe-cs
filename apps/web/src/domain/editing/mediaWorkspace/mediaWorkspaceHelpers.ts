import { t } from '@lingui/core/macro';

import { formatTimecode } from '../../../design/timeline';
import type {
  MediaAsset,
  TimelineClipMaterializationState,
  TimelineTrack,
} from '../../../shared/desktop/dto';
import {
  isStillImageMediaAsset,
  mediaAssetEditDuration,
  projectMediaAssetKind,
} from '../mediaDrag';
import { resolveTimelineMaterial } from '../timelineMaterial';
import type { ProjectMediaItem } from './types';

export function mediaStateDotClass(state: ProjectMediaItem['state']): string {
  if (state === 'stale') return 'bg-fail';
  if (state === 'planned') return 'bg-warn';
  if (state === 'recorded') return 'bg-ok';
  return 'bg-accent-500';
}

export function compactMediaDisambiguator(item: ProjectMediaItem): string | null {
  const clip = item.timelineClip;
  if (clip !== null) {
    if (clip.capture_intent !== null) {
      return `${formatTimecode(clip.placement.start)}–${formatTimecode(clip.placement.start + clip.placement.duration)}`;
    }
    return `${formatTimecode(clip.placement.source_in)}–${formatTimecode(clip.placement.source_out)}`;
  }
  const rawPath = item.sourceAsset?.path;
  if (!rawPath) return null;
  const segments = rawPath.split(/[\\/]/u).filter(Boolean);
  return segments.length >= 2 ? segments[segments.length - 2]! : null;
}

export function mediaSourceDetail(item: ProjectMediaItem): string | null {
  const clip = item.timelineClip;
  if (clip === null) return item.sourceAsset?.path ?? null;
  if (clip.capture_intent !== null) {
    const from = formatSourceTime(clip.placement.start);
    const to = formatSourceTime(clip.placement.start + clip.placement.duration);
    return t`时间线 ${from}–${to}`;
  }
  const sourceIn = formatSourceTime(clip.placement.source_in);
  const sourceOut = formatSourceTime(clip.placement.source_out);
  return t`源 ${sourceIn}–${sourceOut}`;
}

export function projectMediaItems(
  tracks: readonly TimelineTrack[],
  assets: readonly MediaAsset[],
  deliveryStateByClipId: ReadonlyMap<string, TimelineClipMaterializationState>,
): ProjectMediaItem[] {
  const referencedAssetIds = new Set<string>();
  const assetsById = new Map(assets.map((asset) => [asset.id, asset]));
  const timelineItems = tracks
    .filter((track) => track.kind !== 'text' && track.kind !== 'caption')
    .flatMap((track) => track.clips.map((clip): ProjectMediaItem => {
      const material = resolveTimelineMaterial(clip.material, clip.placement);
      const deliveryState = deliveryStateByClipId.get(clip.id);
      if (material.streamAssetId !== null) referencedAssetIds.add(material.streamAssetId);
      const sourceAsset = material.streamAssetId === null ? null : assetsById.get(material.streamAssetId) ?? null;
      return {
        key: `clip:${clip.id}`,
        name: clip.name,
        durationSeconds: clip.capture_intent !== null ? clip.placement.duration : sourceAsset === null
          ? clip.material.kind === 'planned' ? clip.placement.duration : clip.material.media_duration_seconds
          : mediaAssetEditDuration(sourceAsset),
        kind: track.kind === 'audio' ? 'audio' : 'video',
        state: deliveryState === 'stale'
          ? 'stale'
          : deliveryState === 'unbound' || deliveryState === 'unrecorded'
            ? 'planned'
            : material.state,
        previewAssetId: sourceAsset?.metadata_status.status === 'unavailable' ? null : material.streamAssetId,
        isStillImage: sourceAsset === null
          ? typeof clip.metadata === 'object' && clip.metadata !== null && !Array.isArray(clip.metadata)
            && typeof clip.metadata.media_kind === 'string' && clip.metadata.media_kind.toLowerCase().startsWith('image')
          : isStillImageMediaAsset(sourceAsset),
        timelineClip: clip,
        sourceAsset,
      };
    }));
  const importedItems = assets
    .filter((asset) => !referencedAssetIds.has(asset.id) && !isManagedRecordingTakeAsset(asset))
    .map((asset): ProjectMediaItem => ({
      key: `asset:${asset.id}`,
      name: asset.name,
      durationSeconds: mediaAssetEditDuration(asset),
      kind: projectMediaAssetKind(asset),
      state: 'imported',
      previewAssetId: asset.metadata_status.status === 'ready' ? asset.id : null,
      isStillImage: isStillImageMediaAsset(asset),
      timelineClip: null,
      sourceAsset: asset,
    }));
  return [...timelineItems, ...importedItems];
}

/**
 * Managed recording takes live in Vibe CS's `recordings/` cache directory and belong to a project's
 * capture cache rather than user-imported source media.
 */
export function isManagedRecordingTakeAsset(asset: MediaAsset): boolean {
  if (asset.project_id === null || !asset.kind.toLowerCase().startsWith('video')) return false;
  const segments = asset.path.split(/[\\/]/u).filter(Boolean);
  return segments.length >= 2 && segments[segments.length - 2]?.toLowerCase() === 'recordings';
}

/** A Demo clip is a timeline clip planned from a Demo capture intent, whether still unrecorded or already cached as a take. */
export function isDemoClipItem(item: ProjectMediaItem): boolean {
  return item.timelineClip?.capture_intent != null;
}

/** Unrecorded timeline clips have no source media; their 3D rehearsal plays in the Program Monitor instead of the source monitor. */
export function previewsInProgram(item: ProjectMediaItem): boolean {
  return item.state === 'planned' && item.timelineClip !== null;
}

export function formatDuration(seconds: number | null): string {
  if (seconds === null) return t`时长未知`;
  const minutes = Math.floor(seconds / 60);
  const remainder = Math.max(0, seconds - minutes * 60);
  return `${String(minutes).padStart(2, '0')}:${remainder.toFixed(3).padStart(6, '0')}`;
}

export function formatSourceTime(seconds: number): string {
  const minutes = Math.floor(Math.max(0, seconds) / 60);
  const remainder = Math.max(0, seconds - minutes * 60);
  return `${String(minutes).padStart(2, '0')}:${remainder.toFixed(3).padStart(6, '0')}`;
}

export function stateLabel(state: ProjectMediaItem['state']): string {
  if (state === 'planned') return t`未录制`;
  if (state === 'stale') return t`需要重录`;
  if (state === 'recorded') return t`已录制`;
  return t`导入`;
}

export function isTextEditingTarget(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  return target.isContentEditable || target.matches('input, textarea, select, [role="textbox"]');
}
