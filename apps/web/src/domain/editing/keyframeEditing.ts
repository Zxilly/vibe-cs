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
  const preceding = clip.keyframes
    .filter((keyframe) => keyframe.property === property && keyframe.time < existing.time)
    .toSorted((left, right) => right.time - left.time)[0];
  let metadata = writeStoredBezierHandles(clip.metadata, existing.id, null);
  if (preceding !== undefined) {
    metadata = writeStoredBezierHandles(metadata, preceding.id, null);
  }
  return {
    ...clip,
    metadata,
    keyframes: clip.keyframes.filter((keyframe) => keyframe.id !== existing.id),
  };
}

export function moveClipKeyframeGroup(
  clip: TimelineClip,
  fromLocalTime: number,
  toLocalTime: number,
  fps: number,
): TimelineClip {
  const frameTolerance = 0.5 / Math.max(1, fps);
  const moving = clip.keyframes.filter((keyframe) => Math.abs(keyframe.time - fromLocalTime) <= frameTolerance);
  if (moving.length === 0) return clip;
  const targetTime = snapTimeToFrame(
    Math.min(clip.placement.duration, Math.max(0, toLocalTime)),
    fps,
  );
  if (moving.every((keyframe) => Math.abs(keyframe.time - targetTime) <= 1e-9)) return clip;
  const movingIds = new Set(moving.map((keyframe) => keyframe.id));
  const movingProperties = new Set(moving.map((keyframe) => keyframe.property));
  let metadata = clip.metadata;
  const overwrittenIds = new Set<string>();
  for (const keyframe of clip.keyframes) {
    if (!movingIds.has(keyframe.id)
      && movingProperties.has(keyframe.property)
      && Math.abs(keyframe.time - targetTime) <= frameTolerance) {
      overwrittenIds.add(keyframe.id);
      metadata = writeStoredBezierHandles(metadata, keyframe.id, null);
    }
  }
  const nextKeyframes = clip.keyframes
    .filter((keyframe) => !overwrittenIds.has(keyframe.id))
    .map((keyframe) => (movingIds.has(keyframe.id) ? { ...keyframe, time: targetTime } : keyframe))
    .toSorted((left, right) => left.time - right.time || left.property.localeCompare(right.property));
  for (const property of movingProperties) {
    const before = clip.keyframes
      .filter((keyframe) => keyframe.property === property)
      .toSorted((left, right) => left.time - right.time)
      .map((keyframe) => keyframe.id);
    const after = nextKeyframes
      .filter((keyframe) => keyframe.property === property)
      .map((keyframe) => keyframe.id);
    const orderChanged = before.length !== after.length || before.some((id, index) => id !== after[index]);
    if (orderChanged) {
      for (const id of after) metadata = writeStoredBezierHandles(metadata, id, null);
    }
  }
  return {
    ...clip,
    metadata,
    keyframes: nextKeyframes,
  };
}

export function removeClipKeyframeGroup(
  clip: TimelineClip,
  localTime: number,
  fps: number,
): TimelineClip {
  const frameTolerance = 0.5 / Math.max(1, fps);
  const properties = [...new Set(
    clip.keyframes
      .filter((keyframe) => Math.abs(keyframe.time - localTime) <= frameTolerance)
      .map((keyframe) => keyframe.property),
  )];
  if (properties.length === 0) return clip;
  let next = clip;
  for (const property of properties) {
    next = removeClipKeyframe(next, property, localTime, fps);
  }
  return next;
}

/**
 * Updates one keyframe tangent and clears any stored 2D Bezier metadata for the
 * affected segment so manual tangent edits immediately take effect in preview.
 */
export function updateClipKeyframeTangent(
  clip: TimelineClip,
  keyframeId: string,
  field: 'in_tangent' | 'out_tangent',
  value: number,
): TimelineClip {
  const target = clip.keyframes.find((keyframe) => keyframe.id === keyframeId);
  if (target === undefined) return clip;
  let metadata = clip.metadata;
  if (field === 'out_tangent') {
    metadata = writeStoredBezierHandles(metadata, target.id, null);
  } else {
    const preceding = clip.keyframes
      .filter((keyframe) => keyframe.property === target.property && keyframe.time < target.time)
      .toSorted((left, right) => right.time - left.time)[0];
    if (preceding !== undefined) {
      metadata = writeStoredBezierHandles(metadata, preceding.id, null);
    }
  }
  return {
    ...clip,
    metadata,
    keyframes: clip.keyframes.map((candidate) => candidate.id === keyframeId ? { ...candidate, [field]: value } : candidate),
  };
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

export type TransformAnimationBlockReason =
  | 'scale_blocked_by_static_rotation'
  | 'scale_blocked_by_rotation_keyframes'
  | 'rotation_blocked_by_scale_keyframes';

/**
 * Mirrors `crates/media/src/plan/validation.rs`: FFmpeg export uses per-frame
 * `scale=eval=frame` for animated scale, which cannot combine with `rotate`.
 */
export function transformAnimationBlockReason(
  clip: TimelineClip,
  property: ClipTransformProperty,
): TransformAnimationBlockReason | null {
  const hasScaleKeyframes = clip.keyframes.some((keyframe) => keyframe.property === 'scale_x' || keyframe.property === 'scale_y');
  const hasRotationKeyframes = clip.keyframes.some((keyframe) => keyframe.property === 'rotation');
  if (property === 'scale_x' || property === 'scale_y') {
    if (hasRotationKeyframes) return 'scale_blocked_by_rotation_keyframes';
    if (Math.abs(clip.transform.rotation) > 1e-6) return 'scale_blocked_by_static_rotation';
    return null;
  }
  if (property === 'rotation') {
    return hasScaleKeyframes ? 'rotation_blocked_by_scale_keyframes' : null;
  }
  return null;
}

export function canAnimateTransformProperty(
  clip: TimelineClip,
  property: ClipTransformProperty,
): boolean {
  return transformAnimationBlockReason(clip, property) === null;
}

export function evaluateClipKeyframeProperty(
  clip: TimelineClip,
  property: EditorKeyframeProperty,
  localTime: number,
  fallback: number,
): number {
  return evaluateEditorKeyframes(clip.keyframes, property, localTime, fallback, clip);
}

export function evaluateEditorKeyframes(
  keyframes: readonly EditorKeyframe[],
  property: EditorKeyframeProperty,
  time: number,
  fallback: number,
  clip?: Pick<TimelineClip, 'metadata'>,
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
    if (left.interpolation === 'bezier' && clip !== undefined) {
      const stored = readStoredBezierHandles(clip, left.id);
      if (stored !== null) {
        const y = evaluateCubicBezier2D(progress, stored.x1, stored.y1, stored.x2, stored.y2);
        return left.value + (right.value - left.value) * y;
      }
    }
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

/** Full 2D normalized cubic-bezier control handles (x1, y1, x2, y2) with x in [0, 1]. */
export interface CubicBezierHandles {
  readonly x1: number;
  readonly y1: number;
  readonly x2: number;
  readonly y2: number;
}

export const DEFAULT_BEZIER_X1 = 1 / 3;
export const DEFAULT_BEZIER_X2 = 2 / 3;
const BEZIER_METADATA_KEY = 'keyframe_curves';

function cubicAxis(u: number, c1: number, c2: number): number {
  const inv = 1 - u;
  return 3 * inv * inv * u * c1 + 3 * inv * u * u * c2 + u * u * u;
}

function cubicAxisDerivative(u: number, c1: number, c2: number): number {
  const inv = 1 - u;
  return 3 * inv * inv * c1 + 6 * inv * u * (c2 - c1) + 3 * u * u * (1 - c2);
}

/** Evaluates y(t) for a monotonic 2D cubic Bezier from (0,0) to (1,1) with x1, x2 in [0, 1]. */
export function evaluateCubicBezier2D(t: number, x1: number, y1: number, x2: number, y2: number): number {
  if (t <= 0) return 0;
  if (t >= 1) return 1;
  const cx1 = Math.min(1, Math.max(0, x1));
  const cx2 = Math.min(1, Math.max(0, x2));
  if (Math.abs(cx1 - DEFAULT_BEZIER_X1) < 1e-6 && Math.abs(cx2 - DEFAULT_BEZIER_X2) < 1e-6) {
    return cubicAxis(t, y1, y2);
  }
  let lo = 0;
  let hi = 1;
  let u = t;
  for (let iteration = 0; iteration < 8; iteration += 1) {
    const x = cubicAxis(u, cx1, cx2) - t;
    if (Math.abs(x) < 1e-7) break;
    if (x < 0) lo = u;
    else hi = u;
    const dx = cubicAxisDerivative(u, cx1, cx2);
    if (Math.abs(dx) > 1e-6) {
      const next = u - x / dx;
      if (next > lo && next < hi) {
        u = next;
        continue;
      }
    }
    u = 0.5 * (lo + hi);
  }
  return cubicAxis(u, y1, y2);
}

function metadataObject(metadata: TimelineClip['metadata']): Record<string, unknown> {
  return typeof metadata === 'object' && metadata !== null && !Array.isArray(metadata)
    ? metadata
    : {};
}

function readStoredBezierHandles(
  clip: Pick<TimelineClip, 'metadata'>,
  keyframeId: string,
): CubicBezierHandles | null {
  const root = metadataObject(clip.metadata);
  const curves = root[BEZIER_METADATA_KEY];
  if (typeof curves !== 'object' || curves === null || Array.isArray(curves)) return null;
  const entry = (curves as Record<string, unknown>)[keyframeId];
  if (!Array.isArray(entry) || entry.length !== 4) return null;
  const [x1, y1, x2, y2] = entry;
  if (typeof x1 !== 'number' || typeof y1 !== 'number' || typeof x2 !== 'number' || typeof y2 !== 'number') return null;
  if (!Number.isFinite(x1) || !Number.isFinite(y1) || !Number.isFinite(x2) || !Number.isFinite(y2)) return null;
  return {
    x1: Math.min(1, Math.max(0, x1)),
    y1,
    x2: Math.min(1, Math.max(0, x2)),
    y2,
  };
}

function writeStoredBezierHandles(
  metadata: TimelineClip['metadata'],
  keyframeId: string,
  handles: CubicBezierHandles | null,
): TimelineClip['metadata'] {
  const root = { ...metadataObject(metadata) };
  const existing = root[BEZIER_METADATA_KEY];
  const nextCurves: Record<string, unknown> = typeof existing === 'object' && existing !== null && !Array.isArray(existing)
    ? { ...(existing as Record<string, unknown>) }
    : {};
  if (handles === null) {
    delete nextCurves[keyframeId];
  } else {
    nextCurves[keyframeId] = [handles.x1, handles.y1, handles.x2, handles.y2];
  }
  if (Object.keys(nextCurves).length === 0) {
    delete root[BEZIER_METADATA_KEY];
  } else {
    root[BEZIER_METADATA_KEY] = nextCurves;
  }
  return root as TimelineClip['metadata'];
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

/** Full 2D cubic Bezier handles for a segment, restoring stored custom X when present. */
export function segmentCubicBezier(
  segment: KeyframeSegment,
  clip?: Pick<TimelineClip, 'metadata'>,
): CubicBezierHandles {
  if (segment.left.interpolation === 'bezier' && clip !== undefined) {
    const stored = readStoredBezierHandles(clip, segment.left.id);
    if (stored !== null) return stored;
  }
  const hermite = segmentHandles(segment);
  return {
    x1: DEFAULT_BEZIER_X1,
    y1: hermite.p1y,
    x2: DEFAULT_BEZIER_X2,
    y2: hermite.p2y,
  };
}

/**
 * Projects full 2D cubic Bezier handles `(x1, y1, x2, y2)` into canonical
 * backend Hermite tangents (`out_tangent`, `in_tangent`).
 * When `x1 === 1/3` and `x2 === 2/3` this is exact; otherwise it solves the
 * optimal least-squares Hermite cubic over `[0, 1]`.
 */
export function segmentTangentsFromBezier(
  segment: KeyframeSegment,
  bezier: CubicBezierHandles,
): { readonly out_tangent: number; readonly in_tangent: number } {
  const cx1 = Math.min(1, Math.max(0, bezier.x1));
  const cx2 = Math.min(1, Math.max(0, bezier.x2));
  if (Math.abs(cx1 - DEFAULT_BEZIER_X1) < 1e-6 && Math.abs(cx2 - DEFAULT_BEZIER_X2) < 1e-6) {
    return segmentTangentsFromHandles(segment, { p1y: bezier.y1, p2y: bezier.y2 });
  }
  const duration = Math.max(1e-9, segment.right.time - segment.left.time);
  const delta = segment.right.value - segment.left.value;
  const scale = segmentValueScale(segment);
  const flat = Math.abs(delta) <= 1e-9;

  // Least-squares fit of H(t) = (flat ? 0 : 3t^2 - 2t^3) + a(t)*m0 + b(t)*m1 to y(t).
  let aa = 0;
  let ab = 0;
  let bb = 0;
  let ar = 0;
  let br = 0;
  const steps = 16;
  for (let index = 1; index < steps; index += 1) {
    const t = index / steps;
    const t2 = t * t;
    const t3 = t2 * t;
    const a = t3 - 2 * t2 + t;
    const b = t3 - t2;
    const y = evaluateCubicBezier2D(t, cx1, bezier.y1, cx2, bezier.y2);
    const r = y - (flat ? 0 : 3 * t2 - 2 * t3);
    aa += a * a;
    ab += a * b;
    bb += b * b;
    ar += a * r;
    br += b * r;
  }
  const det = aa * bb - ab * ab;
  const m0 = det > 1e-12 ? (bb * ar - ab * br) / det : 3 * bezier.y1;
  const m1 = det > 1e-12 ? (aa * br - ab * ar) / det : 3 * (1 - bezier.y2);
  return {
    out_tangent: (m0 * scale) / duration,
    in_tangent: (m1 * scale) / duration,
  };
}

/** One canonical edit: sets `bezier` tangents and persists 2D control points in clip metadata when X differs from 1/3, 2/3. */
export function applySegmentBezier(
  clip: TimelineClip,
  segment: KeyframeSegment,
  bezier: CubicBezierHandles,
): TimelineClip {
  const normalized: CubicBezierHandles = {
    x1: Math.min(1, Math.max(0, bezier.x1)),
    y1: bezier.y1,
    x2: Math.min(1, Math.max(0, bezier.x2)),
    y2: bezier.y2,
  };
  const tangents = segmentTangentsFromBezier(segment, normalized);
  const isCustomX = Math.abs(normalized.x1 - DEFAULT_BEZIER_X1) >= 1e-4
    || Math.abs(normalized.x2 - DEFAULT_BEZIER_X2) >= 1e-4;
  return {
    ...clip,
    metadata: writeStoredBezierHandles(clip.metadata, segment.left.id, isCustomX ? normalized : null),
    keyframes: clip.keyframes.map((keyframe) => {
      if (keyframe.id === segment.left.id) {
        return { ...keyframe, interpolation: 'bezier' as const, out_tangent: tangents.out_tangent };
      }
      if (keyframe.id === segment.right.id) return { ...keyframe, in_tangent: tangents.in_tangent };
      return keyframe;
    }),
  };
}

/** One canonical edit: the left keyframe becomes `bezier` and owns the segment's tangents. */
export function applySegmentHandles(
  clip: TimelineClip,
  segment: KeyframeSegment,
  handles: KeyframeSegmentHandles,
): TimelineClip {
  return applySegmentBezier(clip, segment, {
    x1: DEFAULT_BEZIER_X1,
    y1: handles.p1y,
    x2: DEFAULT_BEZIER_X2,
    y2: handles.p2y,
  });
}

export function applySegmentInterpolation(
  clip: TimelineClip,
  keyframeId: string,
  interpolation: EditorKeyframe['interpolation'],
): TimelineClip {
  return {
    ...clip,
    metadata: writeStoredBezierHandles(clip.metadata, keyframeId, null),
    keyframes: clip.keyframes.map((keyframe) => keyframe.id === keyframeId ? { ...keyframe, interpolation } : keyframe),
  };
}
