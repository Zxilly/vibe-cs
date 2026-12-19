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
 * Managed recording takes live as direct-child MP4s in Vibe CS's managed
 * `<app-data>/recordings/` directory (and `recording_materialization` inserts
 * them with `width: null, height: null, metadata_status: ready`). User-imported
 * videos from an arbitrary `recordings/` folder (e.g. `D:\CS2\recordings\clip.mp4`)
 * do not live under a Vibe CS app-data root and carry probed dimensions, so
 * they remain visible in `导入素材`.
 */
export function isManagedRecordingTakeAsset(asset: MediaAsset): boolean {
  if (asset.project_id === null || asset.kind.toLowerCase() !== 'video') return false;
  const segments = asset.path.split(/[\\/]/u).filter(Boolean);
  if (segments.length < 2) return false;
  const fileName = segments[segments.length - 1]?.toLowerCase() ?? '';
  const parentDir = segments[segments.length - 2]?.toLowerCase() ?? '';
  if (parentDir !== 'recordings' || !fileName.endsWith('.mp4')) return false;
  const grandparentDir = segments[segments.length - 3]?.toLowerCase() ?? '';
  const underManagedAppData = /^(?:app\.vibecs(?:\.|$)|vibe-?cs$)/iu.test(grandparentDir);
  const materializedTakeShape = asset.width === null
    && asset.height === null
    && asset.metadata_status.status === 'ready';
  return underManagedAppData || materializedTakeShape;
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

const NON_TEXT_INPUT_TYPES = new Set([
  'range',
  'checkbox',
  'radio',
  'button',
  'submit',
  'reset',
  'color',
  'file',
  'image',
]);

export function isTextEditingTarget(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  if (target instanceof HTMLInputElement) return !NON_TEXT_INPUT_TYPES.has(target.type);
  return target.isContentEditable || target.matches('textarea, select, [role="textbox"]');
}
