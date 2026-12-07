import type { TimelineClip } from '../../../shared/desktop/dto';

export const MIN_TIMELINE_CLIP_SPEED = 0.0625;
export const MAX_TIMELINE_CLIP_SPEED = 16;
export const MIN_CLIP_GAIN_DB = -60;
export const MAX_CLIP_GAIN_DB = 20 * Math.log10(4);

export interface TimelineSnapResult {
  readonly anchorTime: number;
  readonly snapTime: number | null;
}

export function timelineEdgeScrollStep(
  pointerX: number,
  contentLeft: number,
  contentRight: number,
  edgeZone = 48,
  maximumStep = 24,
): number {
  if (pointerX < contentLeft + edgeZone) {
    const penetration = Math.min(1, Math.max(0, (contentLeft + edgeZone - pointerX) / Math.max(1, edgeZone)));
    return -maximumStep * penetration;
  }
  if (pointerX > contentRight - edgeZone) {
    const penetration = Math.min(1, Math.max(0, (pointerX - (contentRight - edgeZone)) / Math.max(1, edgeZone)));
    return maximumStep * penetration;
  }
  return 0;
}

export function snapTimeToFrame(seconds: number, fps: number): number {
  const safeFps = Math.max(1, fps);
  return Math.round(Math.max(0, seconds) * safeFps) / safeFps;
}

export function resolveTimelineSnap(
  anchorTime: number,
  anchorOffsets: readonly number[],
  candidates: readonly number[],
  thresholdSeconds: number,
): TimelineSnapResult {
  let closestDistance = Number.POSITIVE_INFINITY;
  let adjustment = 0;
  let snapTime: number | null = null;
  for (const offset of anchorOffsets) {
    const target = anchorTime + offset;
    for (const candidate of candidates) {
      const distance = Math.abs(candidate - target);
      if (distance <= thresholdSeconds && distance < closestDistance) {
        closestDistance = distance;
        adjustment = candidate - target;
        snapTime = candidate;
      }
    }
  }
  return { anchorTime: Math.max(0, anchorTime + adjustment), snapTime };
}

export function linearGainToDb(volume: number): number {
  if (volume <= 0) return MIN_CLIP_GAIN_DB;
  return Math.min(MAX_CLIP_GAIN_DB, Math.max(MIN_CLIP_GAIN_DB, 20 * Math.log10(volume)));
}

export function dbToLinearGain(db: number): number {
  if (db <= MIN_CLIP_GAIN_DB) return 0;
  return Math.min(4, Math.max(0, 10 ** (Math.min(MAX_CLIP_GAIN_DB, db) / 20)));
}

export function gainToTrackPercent(volume: number): number {
  const db = linearGainToDb(volume);
  return (MAX_CLIP_GAIN_DB - db) / (MAX_CLIP_GAIN_DB - MIN_CLIP_GAIN_DB) * 100;
}

export function adjustLinearGainByTrackDelta(volume: number, deltaY: number, trackHeight: number): number {
  const dbRange = MAX_CLIP_GAIN_DB - MIN_CLIP_GAIN_DB;
  const nextDb = linearGainToDb(volume) - deltaY / Math.max(1, trackHeight) * dbRange;
  return dbToLinearGain(nextDb);
}

export function clipTransition(
  clip: TimelineClip,
  channel: 'video' | 'audio',
  edge: 'in' | 'out',
) {
  return clip.transitions[`${channel}_${edge}`];
}

export function clipTransitionDuration(
  clip: TimelineClip,
  channel: 'video' | 'audio',
  edge: 'in' | 'out',
): number {
  return clipTransition(clip, channel, edge)?.duration_seconds ?? 0;
}

export function clipFadeDuration(clip: TimelineClip, edge: 'in' | 'out'): number {
  return clipTransitionDuration(clip, 'audio', edge);
}

export function clipAudioFadeFactor(clip: TimelineClip, localTime: number): number {
  const factor = (edge: 'in' | 'out') => {
    const transition = clipTransition(clip, 'audio', edge);
    if (transition === null) return 1;
    const elapsed = edge === 'in' ? localTime : clip.placement.duration - localTime;
    const progress = Math.min(1, Math.max(0, elapsed / transition.duration_seconds));
    return transition.kind === 'constant_power' ? Math.sin(progress * Math.PI / 2) : progress;
  };
  return Math.min(factor('in'), factor('out'));
}

export function clipMediaDuration(clip: TimelineClip): number | null {
  return clip.material.kind === 'planned' ? null : clip.material.media_duration_seconds;
}

export function minimumClipTimelineDuration(clip: TimelineClip, fps: number): number {
  const frame = 1 / Math.max(1, fps);
  const fadeIn = clipFadeDuration(clip, 'in');
  const fadeOut = clipFadeDuration(clip, 'out');
  if (fadeIn > 0 && fadeOut > 0) return 2 * Math.max(fadeIn, fadeOut) + frame;
  const fade = Math.max(fadeIn, fadeOut);
  return fade > 0 ? fade + frame : frame;
}

export function moveTimelineClip(clip: TimelineClip, start: number, fps: number): TimelineClip {
  return {
    ...clip,
    placement: {
      ...clip.placement,
      start: snapTimeToFrame(start, fps),
    },
  };
}

export function canSlipTimelineClip(clip: TimelineClip, fps: number): boolean {
  if (clip.placement.frame_hold_source_time !== null) return false;
  const mediaDuration = clipMediaDuration(clip);
  if (mediaDuration === null) return false;
  const frame = 1 / Math.max(1, fps);
  return clip.placement.source_in >= frame - 1e-9
    || mediaDuration - clip.placement.source_out >= frame - 1e-9;
}

/**
 * Constrain one source-time delta so every selected clip can slip without
 * crossing its media In/Out boundaries. Timeline position and duration are
 * deliberately absent from this calculation.
 */
export function constrainClipGroupSlipDelta(
  clips: readonly TimelineClip[],
  requestedSourceDelta: number,
  fps: number,
): number {
  if (clips.length === 0) return 0;
  let minimum = Number.NEGATIVE_INFINITY;
  let maximum = Number.POSITIVE_INFINITY;
  for (const clip of clips) {
    if (clip.placement.frame_hold_source_time !== null) return 0;
    const mediaDuration = clipMediaDuration(clip);
    if (mediaDuration === null) return 0;
    minimum = Math.max(minimum, -clip.placement.source_in);
    maximum = Math.min(maximum, mediaDuration - clip.placement.source_out);
  }
  const frameRate = Math.max(1, fps);
  const minimumFrames = Math.ceil(minimum * frameRate - 1e-6);
  const maximumFrames = Math.floor(maximum * frameRate + 1e-6);
  if (minimumFrames > maximumFrames) return 0;
  const requestedFrames = Math.round(requestedSourceDelta * frameRate);
  return Math.min(maximumFrames, Math.max(minimumFrames, requestedFrames)) / frameRate;
}

export function slipTimelineClip(clip: TimelineClip, sourceDelta: number, fps: number): TimelineClip {
  const delta = constrainClipGroupSlipDelta([clip], sourceDelta, fps);
  if (Math.abs(delta) <= 1e-9) return clip;
  return {
    ...clip,
    placement: {
      ...clip.placement,
      source_in: clip.placement.source_in + delta,
      source_out: clip.placement.source_out + delta,
    },
  };
}
