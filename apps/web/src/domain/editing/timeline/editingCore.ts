import type { TimelineClip } from '../../../shared/desktop/dto';
import {
  clipMediaDuration,
  clipSourceTimeAtLocalTime,
  constrainClipGroupTrimDelta,
  sliceClipSpeedSegments,
  trimTimelineClip,
} from '../timelineInteraction';

export const TIME_EPSILON = 1e-6;

/** Compares the complete generated clip document before committing a draft. */
export function sameTimelineClip(left: TimelineClip, right: TimelineClip): boolean {
  return JSON.stringify(left) === JSON.stringify(right);
}

export function reflow(clips: readonly TimelineClip[], origin = clips[0]?.placement.start ?? 0): TimelineClip[] {
  let cursor = origin;
  return clips.map((clip) => {
    const next = {
      ...clip,
      placement: {
        ...clip.placement,
        start: cursor,
      },
    };
    cursor += clip.placement.duration;
    return next;
  });
}

export function sliceTimelineClip(
  clip: TimelineClip,
  localStart: number,
  localEnd: number,
  id = clip.id,
  name = clip.name,
): TimelineClip {
  const sourceIn = clipSourceTimeAtLocalTime(clip, localStart);
  const sourceOut = clipSourceTimeAtLocalTime(clip, localEnd);
  const duration = localEnd - localStart;
  return {
    ...clip,
    id,
    name,
    transitions: {
      video_in: localStart <= TIME_EPSILON ? clip.transitions.video_in : null,
      video_out: localEnd >= clip.placement.duration - TIME_EPSILON ? clip.transitions.video_out : null,
      audio_in: localStart <= TIME_EPSILON ? clip.transitions.audio_in : null,
      audio_out: localEnd >= clip.placement.duration - TIME_EPSILON ? clip.transitions.audio_out : null,
    },
    placement: {
      ...clip.placement,
      start: clip.placement.start + localStart,
      duration,
      source_in: sourceIn,
      source_out: sourceOut,
      speed: (sourceOut - sourceIn) / duration,
    },
    keyframes: clip.keyframes
      .filter((keyframe) => keyframe.time >= localStart - TIME_EPSILON && keyframe.time <= localEnd + TIME_EPSILON)
      .map((keyframe) => ({ ...keyframe, time: keyframe.time - localStart })),
    speed_segments: sliceClipSpeedSegments(clip, localStart, localEnd),
  };
}

export function moveRippleClip(
  clips: readonly TimelineClip[],
  clipId: string,
  proposedStart: number,
): TimelineClip[] {
  const moving = clips.find((clip) => clip.id === clipId);
  if (moving === undefined) return [...clips];
  const remaining = clips.filter((clip) => clip.id !== clipId);
  const insertionProbe = proposedStart < moving.placement.start
    ? proposedStart
    : proposedStart + moving.placement.duration;
  const before = remaining.findIndex(
    (clip) => insertionProbe < clip.placement.start + clip.placement.duration / 2,
  );
  const index = before < 0 ? remaining.length : before;
  const ordered = [...remaining];
  ordered.splice(index, 0, moving);
  const origin = Math.min(...clips.map((clip) => clip.placement.start));
  return reflow(ordered, origin);
}

export function moveRippleClipGroup(
  clips: readonly TimelineClip[],
  clipIds: ReadonlySet<string>,
  anchorClipId: string,
  proposedAnchorStart: number,
): TimelineClip[] {
  const moving = clips.filter((clip) => clipIds.has(clip.id));
  const anchorIndex = moving.findIndex((clip) => clip.id === anchorClipId);
  if (moving.length === 0 || anchorIndex < 0) return [...clips];
  const anchorOffset = moving
    .slice(0, anchorIndex)
    .reduce((total, clip) => total + clip.placement.duration, 0);
  const groupDuration = moving.reduce((total, clip) => total + clip.placement.duration, 0);
  const currentGroupStart = moving[0]?.placement.start ?? 0;
  const proposedGroupStart = proposedAnchorStart - anchorOffset;
  const insertionProbe = proposedGroupStart < currentGroupStart
    ? proposedGroupStart
    : proposedGroupStart + groupDuration;
  const remaining = clips.filter((clip) => !clipIds.has(clip.id));
  const before = remaining.findIndex(
    (clip) => insertionProbe < clip.placement.start + clip.placement.duration / 2,
  );
  const index = before < 0 ? remaining.length : before;
  const ordered = [...remaining];
  ordered.splice(index, 0, ...moving);
  return reflow(ordered, clips[0]?.placement.start ?? 0);
}

export function moveFreeClipGroup(
  clips: readonly TimelineClip[],
  clipIds: ReadonlySet<string>,
  anchorClipId: string,
  proposedAnchorStart: number,
  fps: number,
): TimelineClip[] {
  const anchor = clips.find((clip) => clip.id === anchorClipId);
  const moving = clips.filter((clip) => clipIds.has(clip.id));
  if (anchor === undefined || moving.length === 0) return [...clips];
  const snappedAnchorStart = Math.round(Math.max(0, proposedAnchorStart) * Math.max(1, fps)) / Math.max(1, fps);
  const requestedDelta = snappedAnchorStart - anchor.placement.start;
  const minimumStart = Math.min(...moving.map((clip) => clip.placement.start));
  const delta = Math.max(requestedDelta, -minimumStart);
  return clips.map((clip) => clipIds.has(clip.id)
    ? { ...clip, placement: { ...clip.placement, start: clip.placement.start + delta } }
    : clip).toSorted((left, right) => left.placement.start - right.placement.start);
}

export function trimRippleClip(
  clips: readonly TimelineClip[],
  replacement: TimelineClip,
): TimelineClip[] {
  const index = clips.findIndex((clip) => clip.id === replacement.id);
  if (index < 0) return [...clips];
  const next = [...clips];
  next[index] = replacement;
  return reflow(next, clips[0]?.placement.start ?? 0);
}

/** Ripple one edit point while preserving gaps that already exist before it. */
export function rippleTrimTrackClip(
  clips: readonly TimelineClip[],
  replacement: TimelineClip,
  edge: 'start' | 'end',
): TimelineClip[] {
  const current = clips.find((clip) => clip.id === replacement.id);
  if (current === undefined) return [...clips];
  const durationDelta = replacement.placement.duration - current.placement.duration;
  const currentEnd = current.placement.start + current.placement.duration;
  const anchored = edge === 'start'
    ? { ...replacement, placement: { ...replacement.placement, start: current.placement.start } }
    : replacement;
  return clips.map((clip) => {
    if (clip.id === current.id) return anchored;
    if (clip.placement.start < currentEnd - TIME_EPSILON) return clip;
    return { ...clip, placement: { ...clip.placement, start: clip.placement.start + durationDelta } };
  }).toSorted((left, right) => left.placement.start - right.placement.start);
}

function trimClipGroup(
  clips: readonly TimelineClip[],
  clipIds: ReadonlySet<string>,
  edge: 'start' | 'end',
  requestedDelta: number,
  fps: number,
  ripple: boolean,
): TimelineClip[] {
  const selected = clips.filter((clip) => clipIds.has(clip.id));
  if (selected.length === 0) return [...clips];
  const delta = constrainClipGroupTrimDelta(selected, edge, requestedDelta, fps);
  const next = clips.map((clip) => {
    if (!clipIds.has(clip.id)) return clip;
    const timelineTime = edge === 'start'
      ? clip.placement.start + delta
      : clip.placement.start + clip.placement.duration + delta;
    return trimTimelineClip(clip, edge, timelineTime, fps, clipMediaDuration(clip));
  });
  return ripple ? reflow(next, clips[0]?.placement.start ?? 0) : next;
}

export function trimRippleClipGroup(
  clips: readonly TimelineClip[],
  clipIds: ReadonlySet<string>,
  edge: 'start' | 'end',
  requestedDelta: number,
  fps: number,
): TimelineClip[] {
  return trimClipGroup(clips, clipIds, edge, requestedDelta, fps, true);
}

export function trimFreeClipGroup(
  clips: readonly TimelineClip[],
  clipIds: ReadonlySet<string>,
  edge: 'start' | 'end',
  requestedDelta: number,
  fps: number,
): TimelineClip[] {
  return trimClipGroup(clips, clipIds, edge, requestedDelta, fps, false);
}

export function splitRippleClip(
  clips: readonly TimelineClip[],
  clipId: string,
  timelineTime: number,
  rightClipId: string,
): TimelineClip[] {
  const index = clips.findIndex((clip) => clip.id === clipId);
  const clip = clips[index];
  if (clip === undefined) return [...clips];
  const localTime = timelineTime - clip.placement.start;
  if (localTime <= TIME_EPSILON || localTime >= clip.placement.duration - TIME_EPSILON) {
    return [...clips];
  }
  const left = sliceTimelineClip(clip, 0, localTime);
  const right = sliceTimelineClip(clip, localTime, clip.placement.duration, rightClipId, `${clip.name} · B`);
  const next = [...clips];
  next.splice(index, 1, left, right);
  return reflow(next);
}

export function deleteRippleClip(
  clips: readonly TimelineClip[],
  clipId: string,
): TimelineClip[] {
  return deleteRippleClips(clips, new Set([clipId]));
}

export function deleteRippleClips(
  clips: readonly TimelineClip[],
  clipIds: ReadonlySet<string>,
): TimelineClip[] {
  return reflow(
    clips.filter((clip) => !clipIds.has(clip.id)),
    clips[0]?.placement.start ?? 0,
  );
}
