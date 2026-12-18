import type { EditorSpeedSegment, TimelineClip } from '../../../shared/desktop/dto';
import {
  MAX_TIMELINE_CLIP_SPEED,
  MIN_TIMELINE_CLIP_SPEED,
  snapTimeToFrame,
} from './interactionGeometry';

/**
 * Maps a clip-local Timeline offset to its source-media time.
 *
 * This mirrors the export renderer's `source_offset_at`: segmented speed is a
 * piecewise integral, while ordinary clips use the canonical constant speed.
 * Program video, Timeline audio and auxiliary monitors must all consume this
 * function so their presented frame cannot disagree with the rendered frame.
 */
export function clipSourceTimeAtLocalTime(clip: TimelineClip, requestedLocalTime: number): number {
  if (clip.placement.frame_hold_source_time !== null) return clip.placement.frame_hold_source_time;
  const localTime = Math.min(clip.placement.duration, Math.max(0, requestedLocalTime));
  const sourceOffset = clip.speed_segments.length === 0
    ? localTime * clip.placement.speed
    : clip.speed_segments.reduce((offset, segment) => (
      localTime <= segment.start
        ? offset
        : offset + Math.max(0, Math.min(localTime, segment.end) - segment.start) * segment.speed
    ), 0);
  const sourceTime = clip.placement.reverse
    ? clip.placement.source_out - sourceOffset
    : clip.placement.source_in + sourceOffset;
  return Math.min(clip.placement.source_out, Math.max(clip.placement.source_in, sourceTime));
}

/** The inverse needed when a presented media frame advances the Timeline. */
export function clipLocalTimeAtSourceTime(clip: TimelineClip, requestedSourceTime: number): number {
  if (clip.placement.frame_hold_source_time !== null) return 0;
  const sourceTime = Math.min(
    clip.placement.source_out,
    Math.max(clip.placement.source_in, requestedSourceTime),
  );
  const sourceOffset = clip.placement.reverse
    ? clip.placement.source_out - sourceTime
    : sourceTime - clip.placement.source_in;
  if (clip.speed_segments.length === 0) {
    return Math.min(clip.placement.duration, Math.max(0, sourceOffset / clip.placement.speed));
  }
  let consumedSource = 0;
  for (const segment of clip.speed_segments) {
    const segmentSourceDuration = (segment.end - segment.start) * segment.speed;
    if (sourceOffset <= consumedSource + segmentSourceDuration) {
      return Math.min(
        clip.placement.duration,
        Math.max(0, segment.start + (sourceOffset - consumedSource) / segment.speed),
      );
    }
    consumedSource += segmentSourceDuration;
  }
  return clip.placement.duration;
}

/** Instantaneous source playback rate at one clip-local Timeline offset. */
export function clipPlaybackSpeedAtLocalTime(clip: TimelineClip, requestedLocalTime: number): number {
  if (clip.placement.frame_hold_source_time !== null) return 0;
  if (clip.speed_segments.length === 0) {
    return clip.placement.reverse ? -clip.placement.speed : clip.placement.speed;
  }
  const localTime = Math.min(clip.placement.duration, Math.max(0, requestedLocalTime));
  return clip.speed_segments.find((segment) => (
    localTime >= segment.start && (localTime < segment.end || localTime === clip.placement.duration)
  ))?.speed ?? clip.placement.speed;
}

export function captureStartTick(intent: NonNullable<TimelineClip['capture_intent']>, tickRate: number): number {
  return intent.start_tick - intent.pre_roll_seconds * tickRate;
}

/** Maps the shared Timeline Transport to the Demo tick captured by one Take. */
export function clipDemoTickAtTimelineTime(
  clip: TimelineClip,
  timelineTime: number,
  tickRate: number,
): number | null {
  const intent = clip.capture_intent;
  if (intent === null) return null;
  const localTime = timelineTime - clip.placement.start;
  const sourceTime = clipSourceTimeAtLocalTime(clip, localTime);
  return Math.round(
    captureStartTick(intent, tickRate) + sourceTime * tickRate,
  );
}

export function enableClipTimeRemapping(clip: TimelineClip, segmentId: string): TimelineClip {
  if (clip.speed_segments.length > 0
    || clip.placement.reverse
    || clip.placement.frame_hold_source_time !== null) return clip;
  return {
    ...clip,
    speed_segments: [{
      id: segmentId,
      start: 0,
      end: clip.placement.duration,
      speed: clip.placement.speed,
    }],
  };
}

export function disableClipTimeRemapping(clip: TimelineClip): TimelineClip {
  if (clip.speed_segments.length === 0) return clip;
  const sourceDuration = clip.placement.source_out - clip.placement.source_in;
  return {
    ...clip,
    placement: {
      ...clip.placement,
      speed: sourceDuration / clip.placement.duration,
    },
    speed_segments: [],
  };
}

export function splitClipSpeedSegment(
  clip: TimelineClip,
  requestedLocalTime: number,
  segmentId: string,
  fps: number,
): TimelineClip {
  if (clip.speed_segments.length === 0) return clip;
  const localTime = snapTimeToFrame(
    Math.min(clip.placement.duration, Math.max(0, requestedLocalTime)),
    fps,
  );
  const frame = 1 / Math.max(1, fps);
  const index = clip.speed_segments.findIndex((segment) => (
    localTime > segment.start + 0.5 * frame && localTime < segment.end - 0.5 * frame
  ));
  const current = clip.speed_segments[index];
  if (current === undefined) return clip;
  const speedSegments = [...clip.speed_segments];
  speedSegments.splice(index, 1,
    { ...current, end: localTime },
    { ...current, id: segmentId, start: localTime });
  return { ...clip, speed_segments: speedSegments };
}

export function removeClipSpeedBoundary(clip: TimelineClip, rightSegmentId: string): TimelineClip {
  const rightIndex = clip.speed_segments.findIndex((segment) => segment.id === rightSegmentId);
  const left = clip.speed_segments[rightIndex - 1];
  const right = clip.speed_segments[rightIndex];
  if (left === undefined || right === undefined) return clip;
  const duration = right.end - left.start;
  const sourceDuration = (left.end - left.start) * left.speed + (right.end - right.start) * right.speed;
  const speedSegments = [...clip.speed_segments];
  speedSegments.splice(rightIndex - 1, 2, {
    ...left,
    end: right.end,
    speed: sourceDuration / duration,
  });
  return { ...clip, speed_segments: speedSegments };
}

export function setClipSpeedSegmentSpeed(
  clip: TimelineClip,
  segmentId: string,
  requestedSpeed: number,
  fps: number,
): TimelineClip {
  const segmentIndex = clip.speed_segments.findIndex((segment) => segment.id === segmentId);
  const segment = clip.speed_segments[segmentIndex];
  if (segment === undefined || !Number.isFinite(requestedSpeed)) return clip;
  const frameRate = Math.max(1, fps);
  const sourceDuration = (segment.end - segment.start) * segment.speed;
  const minimumFrames = Math.max(1, Math.ceil(sourceDuration / MAX_TIMELINE_CLIP_SPEED * frameRate - 1e-6));
  const maximumFrames = Math.max(minimumFrames, Math.floor(sourceDuration / MIN_TIMELINE_CLIP_SPEED * frameRate + 1e-6));
  const desiredSpeed = Math.min(MAX_TIMELINE_CLIP_SPEED, Math.max(MIN_TIMELINE_CLIP_SPEED, requestedSpeed));
  const frames = Math.min(maximumFrames, Math.max(minimumFrames, Math.round(sourceDuration / desiredSpeed * frameRate)));
  const duration = frames / frameRate;
  const speed = sourceDuration / duration;
  const oldEnd = segment.end;
  const nextEnd = segment.start + duration;
  const delta = nextEnd - oldEnd;
  if (Math.abs(delta) <= 1e-9 && Math.abs(speed - segment.speed) <= 1e-9) return clip;
  const speedSegments = clip.speed_segments.map((candidate, index): EditorSpeedSegment => {
    if (index < segmentIndex) return candidate;
    if (index === segmentIndex) return { ...candidate, end: nextEnd, speed };
    return { ...candidate, start: candidate.start + delta, end: candidate.end + delta };
  });
  const nextDuration = clip.placement.duration + delta;
  const totalSourceDuration = clip.placement.source_out - clip.placement.source_in;
  const ratio = duration / (segment.end - segment.start);
  return {
    ...clip,
    placement: {
      ...clip.placement,
      duration: nextDuration,
      speed: totalSourceDuration / nextDuration,
    },
    keyframes: clip.keyframes.map((keyframe) => ({
      ...keyframe,
      time: keyframe.time <= segment.start
        ? keyframe.time
        : keyframe.time < oldEnd
          ? segment.start + (keyframe.time - segment.start) * ratio
          : keyframe.time + delta,
    })),
    speed_segments: speedSegments,
  };
}

export function sliceClipSpeedSegments(
  clip: TimelineClip,
  localStart: number,
  localEnd: number,
): EditorSpeedSegment[] {
  if (clip.speed_segments.length === 0) return [];
  return clip.speed_segments.flatMap((segment) => {
    const start = Math.max(localStart, segment.start);
    const end = Math.min(localEnd, segment.end);
    return end <= start ? [] : [{
      ...segment,
      start: start - localStart,
      end: end - localStart,
    }];
  });
}
