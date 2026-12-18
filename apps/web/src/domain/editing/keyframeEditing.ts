import type { EditorKeyframe, EditorKeyframeProperty, TimelineClip } from '../../shared/desktop/dto';
import { snapTimeToFrame } from './timelineInteraction';

export function clipLocalTimeAtTimeline(clip: TimelineClip, timelineTime: number, fps: number): number {
  return snapTimeToFrame(
    Math.min(clip.placement.duration, Math.max(0, timelineTime - clip.placement.start)),
    fps,
  );
}

export function clipKeyframeAtTime(
  clip: TimelineClip,
  property: EditorKeyframeProperty,
  localTime: number,
  fps: number,
) {
  const frameTolerance = 0.5 / Math.max(1, fps);
  return clip.keyframes.find((keyframe) => keyframe.property === property
    && Math.abs(keyframe.time - localTime) <= frameTolerance) ?? null;
}

export function upsertClipKeyframe(
  clip: TimelineClip,
  property: EditorKeyframeProperty,
  localTime: number,
  value: number,
  keyframeId: string,
  fps: number,
): TimelineClip {
  const time = snapTimeToFrame(Math.min(clip.placement.duration, Math.max(0, localTime)), fps);
  const existing = clipKeyframeAtTime(clip, property, time, fps);
  const keyframe = existing === null
    ? { id: keyframeId, time, property, value, interpolation: 'linear' as const, in_tangent: 0, out_tangent: 0 }
    : { ...existing, time, value };
  const keyframes = existing === null
    ? [...clip.keyframes, keyframe]
    : clip.keyframes.map((candidate) => candidate.id === existing.id ? keyframe : candidate);
  return {
    ...clip,
    keyframes: keyframes.toSorted((left, right) => left.time - right.time || left.property.localeCompare(right.property)),
  };
}

export function removeClipKeyframe(
  clip: TimelineClip,
  property: EditorKeyframeProperty,
  localTime: number,
  fps: number,
): TimelineClip {
  const existing = clipKeyframeAtTime(clip, property, localTime, fps);
  if (existing === null) return clip;
  return { ...clip, keyframes: clip.keyframes.filter((keyframe) => keyframe.id !== existing.id) };
}

type ClipTransformProperty = Exclude<EditorKeyframeProperty, 'volume' | 'pan'>;

export function setClipTransformAtTime(
  clip: TimelineClip,
  localTime: number,
  values: Partial<Record<ClipTransformProperty, number>>,
  fps: number,
  createId: () => string,
): TimelineClip {
  let next = clip;
  for (const [property, value] of Object.entries(values) as Array<[
    ClipTransformProperty,
    number,
  ]>) {
    if (value === undefined) continue;
    if (next.keyframes.some((keyframe) => keyframe.property === property)) {
      next = upsertClipKeyframe(next, property, localTime, value, createId(), fps);
    } else {
      next = { ...next, transform: { ...next.transform, [property]: value } };
    }
  }
  return next;
}

export function setClipVolumeAtTime(
  clip: TimelineClip,
  localTime: number,
  volume: number,
  fps: number,
  keyframeId: string,
): TimelineClip {
  const constrained = Math.min(4, Math.max(0, volume));
  return clip.keyframes.some((keyframe) => keyframe.property === 'volume')
    ? upsertClipKeyframe(clip, 'volume', localTime, constrained, keyframeId, fps)
    : { ...clip, placement: { ...clip.placement, volume: constrained } };
}

export function setClipPanAtTime(
  clip: TimelineClip,
  localTime: number,
  pan: number,
  fps: number,
  keyframeId: string,
): TimelineClip {
  const constrained = Math.min(1, Math.max(-1, pan));
  return clip.keyframes.some((keyframe) => keyframe.property === 'pan')
    ? upsertClipKeyframe(clip, 'pan', localTime, constrained, keyframeId, fps)
    : { ...clip, placement: { ...clip.placement, pan: constrained } };
}

export function canAnimateTransformProperty(
  clip: TimelineClip,
  property: ClipTransformProperty,
): boolean {
  const hasScaleKeyframes = clip.keyframes.some((keyframe) => keyframe.property === 'scale_x' || keyframe.property === 'scale_y');
  const hasRotationKeyframes = clip.keyframes.some((keyframe) => keyframe.property === 'rotation');
  if (property === 'scale_x' || property === 'scale_y') {
    return Math.abs(clip.transform.rotation) <= 1e-6 && !hasRotationKeyframes;
  }
  if (property === 'rotation') return !hasScaleKeyframes;
  return true;
}

export function evaluateClipKeyframeProperty(
  clip: TimelineClip,
  property: EditorKeyframeProperty,
  localTime: number,
  fallback: number,
): number {
  return evaluateEditorKeyframes(clip.keyframes, property, localTime, fallback);
}

export function evaluateEditorKeyframes(
  keyframes: readonly EditorKeyframe[],
  property: EditorKeyframeProperty,
  time: number,
  fallback: number,
): number {
  const points = keyframes
    .filter((keyframe) => keyframe.property === property)
    .toSorted((left, right) => left.time - right.time);
  const first = points[0];
  if (first === undefined) return fallback;
  if (time <= first.time) return first.value;
  const last = points[points.length - 1]!;
  if (time >= last.time) return last.value;
  for (let index = 1; index < points.length; index += 1) {
    const right = points[index]!;
    // The export expression uses a half-open interval, including for a held value.
    if (time >= right.time) continue;
    const left = points[index - 1]!;
    const duration = right.time - left.time;
    const progress = (time - left.time) / duration;
    if (left.interpolation === 'hold') return left.value;
    if (left.interpolation === 'linear') return left.value + (right.value - left.value) * progress;
    const { out: outTangent, in: inTangent } = effectiveSegmentTangents({ left, right });
    const p2 = progress * progress;
    const p3 = p2 * progress;
    return (2 * p3 - 3 * p2 + 1) * left.value
      + (p3 - 2 * p2 + progress) * duration * outTangent
      + (-2 * p3 + 3 * p2) * right.value
      + (p3 - p2) * duration * inTangent;
  }
  return last.value;
}

/** Normalized cubic Bezier view of one Hermite keyframe segment. Control x is fixed at 1/3 and 2/3. */
export interface KeyframeSegmentHandles {
  readonly p1y: number;
  readonly p2y: number;
}

export interface KeyframeSegment {
  readonly left: EditorKeyframe;
  readonly right: EditorKeyframe;
}

export function keyframeSegmentStartingAt(
  keyframes: readonly EditorKeyframe[],
  keyframeId: string,
): KeyframeSegment | null {
  const left = keyframes.find((keyframe) => keyframe.id === keyframeId);
  if (left === undefined) return null;
  const right = keyframes
    .filter((keyframe) => keyframe.property === left.property && keyframe.time > left.time)
    .toSorted((a, b) => a.time - b.time)[0];
  return right === undefined ? null : { left, right };
}

function segmentValueScale(segment: KeyframeSegment): number {
  const delta = segment.right.value - segment.left.value;
  return Math.abs(delta) > 1e-9 ? delta : 1;
}

/** Tangents (value per second) the runtime uses for this segment, per `evaluateEditorKeyframes`. */
function effectiveSegmentTangents(segment: KeyframeSegment): { readonly out: number; readonly in: number } {
  const { left, right } = segment;
  const duration = right.time - left.time;
  const slope = duration > 0 ? (right.value - left.value) / duration : 0;
  switch (left.interpolation) {
    case 'bezier': return { out: left.out_tangent, in: right.in_tangent };
    case 'ease_in': return { out: 0, in: slope };
    case 'ease_out': return { out: slope, in: 0 };
    case 'linear': return { out: slope, in: slope };
    default: return { out: 0, in: 0 };
  }
}

/** Hermite tangents -> normalized Bezier handles (P1 = v0 + d*m0/3, P2 = v1 - d*m1/3). */
export function segmentHandles(segment: KeyframeSegment): KeyframeSegmentHandles {
  const duration = segment.right.time - segment.left.time;
  const scale = segmentValueScale(segment);
  const delta = segment.right.value - segment.left.value;
  const tangents = effectiveSegmentTangents(segment);
  return {
    p1y: (duration * tangents.out) / 3 / scale,
    p2y: (delta - (duration * tangents.in) / 3) / scale,
  };
}

/** Normalized Bezier handles -> Hermite tangents in value per second. */
export function segmentTangentsFromHandles(
  segment: KeyframeSegment,
  handles: KeyframeSegmentHandles,
): { readonly out_tangent: number; readonly in_tangent: number } {
  const duration = Math.max(1e-9, segment.right.time - segment.left.time);
  const scale = segmentValueScale(segment);
  const delta = segment.right.value - segment.left.value;
  return {
    out_tangent: (3 * handles.p1y * scale) / duration,
    in_tangent: (3 * (delta - handles.p2y * scale)) / duration,
  };
}

/** One canonical edit: the left keyframe becomes `bezier` and owns the segment's tangents. */
export function applySegmentHandles(
  clip: TimelineClip,
  segment: KeyframeSegment,
  handles: KeyframeSegmentHandles,
): TimelineClip {
  const tangents = segmentTangentsFromHandles(segment, handles);
  return {
    ...clip,
    keyframes: clip.keyframes.map((keyframe) => {
      if (keyframe.id === segment.left.id) {
        return { ...keyframe, interpolation: 'bezier' as const, out_tangent: tangents.out_tangent };
      }
      if (keyframe.id === segment.right.id) return { ...keyframe, in_tangent: tangents.in_tangent };
      return keyframe;
    }),
  };
}

export function applySegmentInterpolation(
  clip: TimelineClip,
  keyframeId: string,
  interpolation: EditorKeyframe['interpolation'],
): TimelineClip {
  return {
    ...clip,
    keyframes: clip.keyframes.map((keyframe) => keyframe.id === keyframeId ? { ...keyframe, interpolation } : keyframe),
  };
}
