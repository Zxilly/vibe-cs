import { mediaAssetProxyStreamPath, mediaAssetStreamPath } from '../../../data/mediaAssets';
import type {
  MediaAsset,
  Project,
  TimelineClip,
  TimelineClipMaterializationState,
} from '../../../shared/desktop/dto';
import { evaluateClipKeyframeProperty } from '../keyframeEditing';
import { resolveTimelineMaterial } from '../timelineMaterial';
import type { PreviewSlot, ProgramSourceStatusKind, ProgramTextOverlay } from './types';

export function programTextOverlays(project: Project, timelineTime: number): ProgramTextOverlay[] {
  const overlays: ProgramTextOverlay[] = [];
  for (const track of project.document.tracks) {
    if (track.hidden) continue;
    for (const clip of track.clips) {
      if (!clip.placement.enabled
        || clip.text === null
        || (!matchesTextTrack(track.kind) && resolveTimelineMaterial(clip.material).streamAssetId !== null)
        || timelineTime < clip.placement.start
        || timelineTime >= clip.placement.start + clip.placement.duration) continue;
      const localTime = timelineTime - clip.placement.start;
      overlays.push({
        clip,
        text: clip.text,
        x: evaluateClipKeyframeProperty(clip, 'x', localTime, clip.transform.x),
        y: evaluateClipKeyframeProperty(clip, 'y', localTime, clip.transform.y),
        opacity: evaluateClipKeyframeProperty(clip, 'opacity', localTime, clip.transform.opacity),
        layer: 1 + track.order,
      });
    }
  }
  return overlays;
}

function matchesTextTrack(kind: Project['document']['tracks'][number]['kind']): boolean {
  return kind === 'text' || kind === 'caption';
}

export function timelineClipActiveAt(clip: TimelineClip, timelineTime: number): boolean {
  const epsilon = 1e-6;
  return timelineTime + epsilon >= clip.placement.start
    && timelineTime < clip.placement.start + clip.placement.duration - epsilon;
}

export function isStillImageTimelineClip(clip: TimelineClip): boolean {
  if (typeof clip.metadata !== 'object' || clip.metadata === null || Array.isArray(clip.metadata)) return false;
  const kind = clip.metadata.media_kind;
  return typeof kind === 'string' && (kind.toLowerCase() === 'image' || kind.toLowerCase().startsWith('image/'));
}

export function projectPercent(value: number, extent: number): string {
  return `${Math.round(value / Math.max(1, extent) * 1_000_000) / 10_000}%`;
}

export function advanceTimelineTransport(
  currentTime: number,
  elapsedSeconds: number,
  playbackRate: number,
  durationSeconds: number,
  startSeconds = 0,
): number {
  return Math.min(
    durationSeconds,
    Math.max(startSeconds, currentTime + Math.max(0, elapsedSeconds) * playbackRate),
  );
}

export function transportReachedBoundary(
  timeSeconds: number,
  playbackRate: number,
  durationSeconds: number,
  startSeconds = 0,
): boolean {
  return playbackRate < 0 ? timeSeconds <= startSeconds : playbackRate > 0 && timeSeconds >= durationSeconds;
}

export function programPreviewStreamPath(
  assetId: string,
  mediaAssetsById: ReadonlyMap<string, MediaAsset>,
  useMediaProxies: boolean,
): string {
  const status = mediaAssetsById.get(assetId)?.proxy_status;
  return useMediaProxies && status?.status === 'ready'
    ? `${mediaAssetProxyStreamPath(assetId)}?v=${encodeURIComponent(status.generated_at)}`
    : mediaAssetStreamPath(assetId);
}

/**
 * A Demo clip carries a Capture Intent, so the replay can always be projected
 * as the live 3D scene, whether or not a recorded take exists yet.
 */
export function isLiveCameraClip(clip: TimelineClip): boolean {
  return clip.placement.enabled && clip.capture_intent !== null && clip.material.kind !== 'sequence';
}

export function programSourceStatus(
  clip: TimelineClip | null,
  deliveryState: TimelineClipMaterializationState | undefined,
  cameraPreviewActive: boolean,
  renderPreviewActive: boolean,
): ProgramSourceStatusKind | null {
  if (renderPreviewActive) return 'rendered-preview';
  if (clip === null) return null;
  if (cameraPreviewActive) return 'planned-preview';
  if (deliveryState === 'stale') return 'stale';
  if (deliveryState === 'unbound' || deliveryState === 'unrecorded') {
    return 'planned';
  }
  const state = resolveTimelineMaterial(clip.material, clip.placement).state;
  if (state === 'stale') return 'stale';
  if (state === 'planned') return 'planned';
  return 'recorded';
}

export function previewSlotGeometry(slot: PreviewSlot | null): { readonly left: string | number; readonly width: string } {
  switch (slot) {
    case 'left': return { left: 0, width: '50%' };
    case 'right': return { left: '50%', width: '50%' };
    case 'slide-previous': return { left: 0, width: '25%' };
    case 'slide-in': return { left: '25%', width: '25%' };
    case 'slide-out': return { left: '50%', width: '25%' };
    case 'slide-next': return { left: '75%', width: '25%' };
    default: return { left: 0, width: '100%' };
  }
}

export function clipIndexAtTimelineTime(
  clips: readonly TimelineClip[],
  time: number,
  duration: number,
  fps: number,
): number {
  if (time >= duration - 0.5 / Math.max(1, fps)) return clips.length - 1;
  const epsilon = 1e-6;
  let index = -1;
  for (let candidate = 0; candidate < clips.length; candidate += 1) {
    const clip = clips[candidate]!;
    if (time + epsilon >= clip.placement.start
      && time < clip.placement.start + clip.placement.duration + epsilon) index = candidate;
  }
  return index;
}
