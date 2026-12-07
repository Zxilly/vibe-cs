import type { MediaAsset, TimelineClip } from '../../../shared/desktop/dto';
import { mediaAssetEditDuration } from '../mediaDrag';
import { reflow, sliceTimelineClip, splitRippleClip, TIME_EPSILON } from './editingCore';

export function timelineClipFromMediaAsset(
  asset: MediaAsset,
  clipId: string,
  sourceRange?: { readonly sourceIn: number; readonly sourceOut: number },
): TimelineClip {
  const mediaDuration = mediaAssetEditDuration(asset) ?? 0;
  const sourceIn = Math.min(mediaDuration, Math.max(0, sourceRange?.sourceIn ?? 0));
  const sourceOut = Math.min(mediaDuration, Math.max(sourceIn, sourceRange?.sourceOut ?? mediaDuration));
  const duration = sourceOut - sourceIn;
  return {
    id: clipId,
    name: asset.name,
    capture_intent: null,
    material: { kind: 'asset', asset_id: asset.id, media_duration_seconds: mediaDuration },
    placement: {
      start: 0,
      duration,
      source_in: sourceIn,
      source_out: sourceOut,
      speed: 1,
      reverse: false,
      frame_hold_source_time: null,
      volume: 1,
      pan: 0,
      enabled: true,
    },
    transform: { x: 0, y: 0, scale_x: 1, scale_y: 1, rotation: 0, opacity: 1 },
    effects: [],
    transitions: { video_in: null, video_out: null, audio_in: null, audio_out: null },
    text: null,
    metadata: { media_asset_id: asset.id, media_kind: asset.kind },
    group_id: null,
    link_group_id: null,
    keyframes: [],
    speed_segments: [],
  };
}

export function insertRippleClipAtTime(
  clips: readonly TimelineClip[],
  inserted: TimelineClip,
  timelineTime: number,
  splitTailId: string,
): TimelineClip[] {
  const containingIndex = clips.findIndex((clip) => timelineTime > clip.placement.start + TIME_EPSILON
    && timelineTime < clip.placement.start + clip.placement.duration - TIME_EPSILON);
  let next = [...clips];
  let insertionIndex: number;
  if (containingIndex >= 0) {
    const containing = clips[containingIndex]!;
    next = splitRippleClip(clips, containing.id, timelineTime, splitTailId);
    insertionIndex = containingIndex + 1;
  } else {
    const boundaryIndex = clips.findIndex((clip) => clip.placement.start >= timelineTime - TIME_EPSILON);
    insertionIndex = boundaryIndex < 0 ? clips.length : boundaryIndex;
  }
  next.splice(insertionIndex, 0, {
    ...inserted,
    placement: { ...inserted.placement, start: timelineTime },
  });
  const origin = Math.min(clips[0]?.placement.start ?? timelineTime, timelineTime);
  return reflow(next, origin);
}

export function placeFreeClipAtTime(
  clips: readonly TimelineClip[],
  inserted: TimelineClip,
  timelineTime: number,
): TimelineClip[] {
  return [...clips, {
    ...inserted,
    placement: { ...inserted.placement, start: timelineTime },
  }].toSorted((left, right) => left.placement.start - right.placement.start);
}

export function overwriteClipsAtTime(
  clips: readonly TimelineClip[],
  inserted: TimelineClip,
  timelineTime: number,
  rightClipId: string,
): TimelineClip[] {
  const overwriteEnd = timelineTime + inserted.placement.duration;
  const next: TimelineClip[] = [];
  for (const clip of clips) {
    const clipStart = clip.placement.start;
    const clipEnd = clipStart + clip.placement.duration;
    if (clipEnd <= timelineTime + TIME_EPSILON || clipStart >= overwriteEnd - TIME_EPSILON) {
      next.push(clip);
      continue;
    }
    const leftDuration = Math.max(0, timelineTime - clipStart);
    const rightDuration = Math.max(0, clipEnd - overwriteEnd);
    if (leftDuration > TIME_EPSILON) {
      next.push(sliceTimelineClip(clip, 0, leftDuration));
    }
    if (rightDuration > TIME_EPSILON) {
      next.push(sliceTimelineClip(
        clip,
        clip.placement.duration - rightDuration,
        clip.placement.duration,
        leftDuration > TIME_EPSILON ? rightClipId : clip.id,
        leftDuration > TIME_EPSILON ? `${clip.name} · B` : clip.name,
      ));
    }
  }
  next.push({
    ...inserted,
    placement: { ...inserted.placement, start: timelineTime },
  });
  return next.toSorted((left, right) => left.placement.start - right.placement.start);
}

export function timelineClipsInRange(
  clips: readonly TimelineClip[],
  rangeStart: number,
  rangeEnd: number,
): TimelineClip[] {
  const from = Math.min(rangeStart, rangeEnd);
  const to = Math.max(rangeStart, rangeEnd);
  if (to - from <= TIME_EPSILON) return [];
  return clips.flatMap((clip) => {
    const clipStart = clip.placement.start;
    const localStart = Math.max(0, from - clipStart);
    const localEnd = Math.min(clip.placement.duration, to - clipStart);
    return localEnd - localStart <= TIME_EPSILON
      ? []
      : [sliceTimelineClip(clip, localStart, localEnd)];
  });
}

function cutTimelineRange(
  clips: readonly TimelineClip[],
  rangeStart: number,
  rangeEnd: number,
  rightClipId: string,
): TimelineClip[] {
  const from = Math.min(rangeStart, rangeEnd);
  const to = Math.max(rangeStart, rangeEnd);
  if (to - from <= TIME_EPSILON) return [...clips];
  const next: TimelineClip[] = [];
  for (const clip of clips) {
    const clipStart = clip.placement.start;
    const clipEnd = clipStart + clip.placement.duration;
    if (clipEnd <= from + TIME_EPSILON || clipStart >= to - TIME_EPSILON) {
      next.push(clip);
      continue;
    }
    const leftDuration = Math.max(0, from - clipStart);
    const rightDuration = Math.max(0, clipEnd - to);
    if (leftDuration > TIME_EPSILON) {
      next.push(sliceTimelineClip(clip, 0, leftDuration));
    }
    if (rightDuration > TIME_EPSILON) {
      next.push(sliceTimelineClip(
        clip,
        clip.placement.duration - rightDuration,
        clip.placement.duration,
        leftDuration > TIME_EPSILON ? rightClipId : clip.id,
        leftDuration > TIME_EPSILON ? `${clip.name} · B` : clip.name,
      ));
    }
  }
  return next.toSorted((left, right) => left.placement.start - right.placement.start);
}

export function liftTimelineRange(
  clips: readonly TimelineClip[],
  rangeStart: number,
  rangeEnd: number,
  rightClipId: string,
): TimelineClip[] {
  return cutTimelineRange(clips, rangeStart, rangeEnd, rightClipId);
}

export function extractTimelineRange(
  clips: readonly TimelineClip[],
  rangeStart: number,
  rangeEnd: number,
  rightClipId: string,
): TimelineClip[] {
  const from = Math.min(rangeStart, rangeEnd);
  const to = Math.max(rangeStart, rangeEnd);
  const duration = to - from;
  if (duration <= TIME_EPSILON) return [...clips];
  return cutTimelineRange(clips, from, to, rightClipId).map((clip) => (
    clip.placement.start < to - TIME_EPSILON
      ? clip
      : { ...clip, placement: { ...clip.placement, start: clip.placement.start - duration } }
  ));
}
