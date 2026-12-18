import { describe, expect, it } from 'vitest';

import type { TimelineClip } from '../../shared/desktop/dto';
import {
  canAnimateTransformProperty,
  clipKeyframeAtTime,
  clipLocalTimeAtTimeline,
  evaluateClipKeyframeProperty,
  evaluateCubicBezier2D,
  moveClipKeyframeGroup,
  removeClipKeyframe,
  removeClipKeyframeGroup,
  setClipPanAtTime,
  setClipTransformAtTime,
  setClipVolumeAtTime,
  transformAnimationBlockReason,
  upsertClipKeyframe,
  applySegmentBezier,
  applySegmentHandles,
  applySegmentInterpolation,
  evaluateEditorKeyframes,
  keyframeSegmentStartingAt,
  segmentCubicBezier,
  segmentHandles,
  segmentTangentsFromBezier,
  segmentTangentsFromHandles,
  updateClipKeyframeTangent,
} from './keyframeEditing';

const CLIP: TimelineClip = {
  id: 'clip',
  name: 'Clip',
  capture_intent: null,
  material: { kind: 'asset', asset_id: 'asset', media_duration_seconds: 12 },
  placement: { start: 10, duration: 8, source_in: 2, source_out: 10, speed: 1, reverse: false, frame_hold_source_time: null, volume: 1, pan: 0, enabled: true },
  transform: { x: 0, y: 0, scale_x: 1, scale_y: 1, rotation: 0, opacity: 1 },
  effects: [],
  transitions: { video_in: null, video_out: null, audio_in: null, audio_out: null },
  text: null,
  metadata: {},
  group_id: null,
  link_group_id: null,
  keyframes: [],
  speed_segments: [],
};

describe('canonical clip keyframe editing', () => {
  it('maps the global playhead into clamped frame-aligned clip-local time', () => {
    expect(clipLocalTimeAtTimeline(CLIP, 11.019, 60)).toBeCloseTo(1.016_666_667);
    expect(clipLocalTimeAtTimeline(CLIP, 30, 60)).toBe(8);
  });

  it('inserts sorted property keyframes and updates the same frame in place', () => {
    const later = upsertClipKeyframe(CLIP, 'x', 4, 120, 'later', 60);
    const earlier = upsertClipKeyframe(later, 'x', 1, 30, 'earlier', 60);
    const updated = upsertClipKeyframe(earlier, 'x', 1.004, 40, 'replacement', 60);

    expect(updated.keyframes).toEqual([
      { id: 'earlier', time: 1, property: 'x', value: 40, interpolation: 'linear' as const, in_tangent: 0, out_tangent: 0  },
      { id: 'later', time: 4, property: 'x', value: 120, interpolation: 'linear' as const, in_tangent: 0, out_tangent: 0  },
    ]);
    expect(clipKeyframeAtTime(updated, 'x', 1, 60)?.value).toBe(40);
  });

  it('removes only the addressed property on the current frame', () => {
    const x = upsertClipKeyframe(CLIP, 'x', 1, 20, 'x', 60);
    const both = upsertClipKeyframe(x, 'opacity', 1, 0.5, 'opacity', 60);
    const removed = removeClipKeyframe(both, 'x', 1, 60);

    expect(removed.keyframes).toEqual([{ id: 'opacity', time: 1, property: 'opacity', value: 0.5, interpolation: 'linear' as const, in_tangent: 0, out_tangent: 0  }]);
    expect(removeClipKeyframe(removed, 'x', 1, 60)).toBe(removed);
  });

  it('evaluates the same held and linear values as the renderer expression', () => {
    const first = upsertClipKeyframe(CLIP, 'x', 2, 20, 'first', 60);
    const animated = upsertClipKeyframe(first, 'x', 6, 100, 'second', 60);

    expect(evaluateClipKeyframeProperty(animated, 'x', 0, 0)).toBe(20);
    expect(evaluateClipKeyframeProperty(animated, 'x', 4, 0)).toBe(60);
    expect(evaluateClipKeyframeProperty(animated, 'x', 8, 0)).toBe(100);
    expect(evaluateClipKeyframeProperty(CLIP, 'x', 4, 7)).toBe(7);
  });

  it('evaluates Hold, Bezier and Ease segments with canonical tangents', () => {
    const first = upsertClipKeyframe(CLIP, 'x', 0, 0, 'first', 60);
    const keyed = upsertClipKeyframe(first, 'x', 1, 1, 'second', 60);
    const withInterpolation = (interpolation: typeof keyed.keyframes[0]['interpolation'], outTangent = 0) => ({
      ...keyed,
      keyframes: keyed.keyframes.map((keyframe, index) => index === 0
        ? { ...keyframe, interpolation, out_tangent: outTangent }
        : keyframe),
    });
    expect(evaluateClipKeyframeProperty(withInterpolation('hold'), 'x', 0.5, 0)).toBe(0);
    expect(evaluateClipKeyframeProperty(withInterpolation('bezier', 2), 'x', 0.5, 0)).toBeCloseTo(0.75);
    expect(evaluateClipKeyframeProperty(withInterpolation('ease_in'), 'x', 0.5, 0)).toBeCloseTo(0.375);
    expect(evaluateClipKeyframeProperty(withInterpolation('ease_out'), 'x', 0.5, 0)).toBeCloseTo(0.625);
    expect(evaluateClipKeyframeProperty(withInterpolation('ease_in_out'), 'x', 0.5, 0)).toBeCloseTo(0.5);
  });

  it('updates animated properties at the playhead and static properties at the base', () => {
    const animated = upsertClipKeyframe(CLIP, 'x', 0, 10, 'x-0', 60);
    let nextId = 0;
    const moved = setClipTransformAtTime(
      animated,
      1,
      { x: 100, y: 50 },
      60,
      () => `new-${nextId += 1}`,
    );

    expect(moved.transform).toMatchObject({ x: 0, y: 50 });
    expect(moved.keyframes).toEqual([
      { id: 'x-0', time: 0, property: 'x', value: 10, interpolation: 'linear' as const, in_tangent: 0, out_tangent: 0  },
      { id: 'new-1', time: 1, property: 'x', value: 100, interpolation: 'linear' as const, in_tangent: 0, out_tangent: 0  },
    ]);
  });

  it('mirrors the renderer animated-scale and rotation exclusion with explicit block reasons', () => {
    expect(canAnimateTransformProperty(CLIP, 'scale_x')).toBe(true);
    expect(transformAnimationBlockReason(CLIP, 'scale_x')).toBeNull();
    const staticallyRotated = { ...CLIP, transform: { ...CLIP.transform, rotation: 5 } };
    expect(canAnimateTransformProperty(staticallyRotated, 'scale_x')).toBe(false);
    expect(transformAnimationBlockReason(staticallyRotated, 'scale_x')).toBe('scale_blocked_by_static_rotation');
    const rotated = upsertClipKeyframe(CLIP, 'rotation', 0, 10, 'rotation', 60);
    expect(canAnimateTransformProperty(rotated, 'scale_y')).toBe(false);
    expect(transformAnimationBlockReason(rotated, 'scale_y')).toBe('scale_blocked_by_rotation_keyframes');
    const scaled = upsertClipKeyframe(CLIP, 'scale_x', 0, 1.2, 'scale', 60);
    expect(canAnimateTransformProperty(scaled, 'rotation')).toBe(false);
    expect(transformAnimationBlockReason(scaled, 'rotation')).toBe('rotation_blocked_by_scale_keyframes');
    expect(canAnimateTransformProperty(scaled, 'opacity')).toBe(true);
  });

  it('moves and removes a grouped frame of clip keyframes cleanly in one edit', () => {
    const withX = upsertClipKeyframe(CLIP, 'x', 1, 20, 'x-1', 60);
    const withBoth = upsertClipKeyframe(withX, 'opacity', 1, 0.5, 'op-1', 60);
    const withLater = upsertClipKeyframe(withBoth, 'x', 3, 80, 'x-3', 60);

    const moved = moveClipKeyframeGroup(withLater, 1, 2.5, 60);
    expect(moved.keyframes).toEqual([
      expect.objectContaining({ id: 'op-1', property: 'opacity', time: 2.5, value: 0.5 }),
      expect.objectContaining({ id: 'x-1', property: 'x', time: 2.5, value: 20 }),
      expect.objectContaining({ id: 'x-3', property: 'x', time: 3, value: 80 }),
    ]);

    // Dragging onto an existing keyframe frame overwrites the colliding property cleanly.
    const overwritten = moveClipKeyframeGroup(moved, 2.5, 3, 60);
    expect(overwritten.keyframes).toEqual([
      expect.objectContaining({ id: 'op-1', property: 'opacity', time: 3, value: 0.5 }),
      expect.objectContaining({ id: 'x-1', property: 'x', time: 3, value: 20 }),
    ]);

    // Clamps to clip duration bounds and removes whole group cleanly.
    const clamped = moveClipKeyframeGroup(overwritten, 3, 99, 60);
    expect(clamped.keyframes.every((keyframe) => keyframe.time === CLIP.placement.duration)).toBe(true);
    const cleared = removeClipKeyframeGroup(clamped, CLIP.placement.duration, 60);
    expect(cleared.keyframes).toEqual([]);
  });

  it('updates static volume or the current animated volume frame', () => {
    const staticVolume = setClipVolumeAtTime(CLIP, 1, 2, 60, 'unused');
    expect(staticVolume.placement.volume).toBe(2);
    expect(staticVolume.keyframes).toEqual([]);

    const animated = upsertClipKeyframe(CLIP, 'volume', 0, 1, 'volume-0', 60);
    const keyed = setClipVolumeAtTime(animated, 1, 1.5, 60, 'volume-1');
    expect(keyed.placement.volume).toBe(1);
    expect(keyed.keyframes).toEqual([
      { id: 'volume-0', time: 0, property: 'volume', value: 1, interpolation: 'linear' as const, in_tangent: 0, out_tangent: 0  },
      { id: 'volume-1', time: 1, property: 'volume', value: 1.5, interpolation: 'linear' as const, in_tangent: 0, out_tangent: 0  },
    ]);
  });

  it('updates static pan or the current animated pan frame', () => {
    const staticPan = setClipPanAtTime(CLIP, 1, -2, 60, 'unused');
    expect(staticPan.placement.pan).toBe(-1);
    const animated = upsertClipKeyframe(CLIP, 'pan', 0, 0, 'pan-0', 60);
    const keyed = setClipPanAtTime(animated, 1, 0.75, 60, 'pan-1');
    expect(keyed.placement.pan).toBe(0);
    expect(keyed.keyframes).toEqual([
      { id: 'pan-0', time: 0, property: 'pan', value: 0, interpolation: 'linear' as const, in_tangent: 0, out_tangent: 0  },
      { id: 'pan-1', time: 1, property: 'pan', value: 0.75, interpolation: 'linear' as const, in_tangent: 0, out_tangent: 0  },
    ]);
  });
});

describe('keyframe segment bezier curve', () => {
  const kf = (id: string, time: number, value: number, interpolation: 'linear' | 'bezier' | 'ease_in' | 'ease_out' | 'ease_in_out' | 'hold' = 'linear', out_tangent = 0, in_tangent = 0) => ({
    id, time, property: 'x' as const, value, interpolation, out_tangent, in_tangent,
  });
  const clipWith = (keyframes: TimelineClip['keyframes']): TimelineClip => ({ ...CLIP, keyframes });

  it('steps a hold on the exact interior keyframe, as in export', () => {
    const keys = [kf('a', 0, 1, 'hold'), kf('b', 1, 2, 'hold'), kf('c', 2, 3)];
    expect(evaluateEditorKeyframes(keys, 'x', 0.999, 0)).toBe(1);
    expect(evaluateEditorKeyframes(keys, 'x', 1, 0)).toBe(2);
    expect(evaluateEditorKeyframes(keys, 'x', 2, 0)).toBe(3);
  });

  it('finds the next keyframe of the same property as the segment end', () => {
    const keyframes = [kf('a', 0, 0), { ...kf('o', 1, 5), property: 'y' as const }, kf('b', 2, 10)];
    expect(keyframeSegmentStartingAt(keyframes, 'a')?.right.id).toBe('b');
    expect(keyframeSegmentStartingAt(keyframes, 'b')).toBeNull();
  });

  it('maps runtime presets to the equivalent bezier handles without changing the curve', () => {
    for (const interpolation of ['linear', 'ease_in', 'ease_out', 'ease_in_out'] as const) {
      const segment = { left: kf('a', 0, 2, interpolation), right: kf('b', 2, 12) };
      const handles = segmentHandles(segment);
      const asBezier = applySegmentHandles(clipWith([segment.left, segment.right]), segment, handles);
      for (const time of [0.25, 0.5, 1, 1.5, 1.9]) {
        expect(evaluateEditorKeyframes(asBezier.keyframes, 'x', time, 0))
          .toBeCloseTo(evaluateEditorKeyframes([segment.left, segment.right], 'x', time, 0), 9);
      }
    }
    const linear = segmentHandles({ left: kf('a', 0, 0, 'linear'), right: kf('b', 1, 1) });
    expect(linear.p1y).toBeCloseTo(1 / 3, 9);
    expect(linear.p2y).toBeCloseTo(2 / 3, 9);
    expect(segmentHandles({ left: kf('a', 0, 0, 'ease_in_out'), right: kf('b', 1, 1) })).toEqual({ p1y: 0, p2y: 1 });
  });

  it('round-trips handles and tangents, including flat segments', () => {
    const segment = { left: kf('a', 1, 4, 'bezier', 3), right: kf('b', 3, -2, 'linear', 0, -1.5) };
    const handles = segmentHandles(segment);
    expect(segmentTangentsFromHandles(segment, handles).out_tangent).toBeCloseTo(3, 9);
    expect(segmentTangentsFromHandles(segment, handles).in_tangent).toBeCloseTo(-1.5, 9);
    const flat = { left: kf('a', 0, 5, 'bezier', 6), right: kf('b', 1, 5, 'linear', 0) };
    expect(segmentTangentsFromHandles(flat, segmentHandles(flat)).out_tangent).toBeCloseTo(6, 9);
  });

  it('commits handles as one canonical bezier edit on the segment keyframes only', () => {
    const left = kf('a', 0, 0, 'ease_in');
    const right = kf('b', 2, 10);
    const other = kf('c', 4, 0);
    const next = applySegmentHandles(clipWith([left, right, other]), { left, right }, { p1y: 0, p2y: 1.3 });
    expect(next.keyframes[0]).toMatchObject({ id: 'a', interpolation: 'bezier', out_tangent: 0 });
    expect(next.keyframes[1]!.in_tangent).toBeCloseTo((3 * (10 - 13)) / 2, 9);
    expect(next.keyframes[1]!.interpolation).toBe('linear');
    expect(next.keyframes[2]).toEqual(other);
    // overshoot: value exceeds the right key inside the segment
    expect(evaluateEditorKeyframes(next.keyframes, 'x', 1.8, 0)).toBeGreaterThan(10);
    expect(applySegmentInterpolation(next, 'a', 'hold').keyframes[0]!.interpolation).toBe('hold');
  });

  it('matches the cubic drawn at every quarter of a descending segment', () => {
    const segment = { left: kf('a', 1, 4, 'bezier', 3), right: kf('b', 3, -2, 'linear', 0, -1.5) };
    const { p1y, p2y } = segmentHandles(segment);
    for (const u of [0, 0.25, 0.5, 0.75, 1]) {
      const y = 3 * (1 - u) ** 2 * u * p1y + 3 * (1 - u) * u ** 2 * p2y + u ** 3;
      expect(evaluateEditorKeyframes([segment.left, segment.right], 'x', 1 + 2 * u, 0)).toBeCloseTo(4 - 6 * y, 9);
    }
  });

  it('evaluates and persists full 2D cubic-bezier (x1, y1, x2, y2) handles while projecting finite backend tangents', () => {
    const left = kf('a', 0, 0, 'linear');
    const right = kf('b', 2, 10);
    const segment = { left, right };
    const bezier = { x1: 0.16, y1: 1, x2: 0.3, y2: 1 };
    const next = applySegmentBezier(clipWith([left, right]), segment, bezier);

    expect(segmentCubicBezier({ left: next.keyframes[0]!, right: next.keyframes[1]! }, next)).toEqual(bezier);
    const tangents = segmentTangentsFromBezier(segment, bezier);
    expect(Number.isFinite(tangents.out_tangent)).toBe(true);
    expect(Number.isFinite(tangents.in_tangent)).toBe(true);
    // Fast ease-out should be well past 50% at midpoint t=0.5 (x=1.0s).
    const midpoint = evaluateClipKeyframeProperty(next, 'x', 1, 0);
    expect(midpoint).toBeCloseTo(evaluateCubicBezier2D(0.5, 0.16, 1, 0.3, 1) * 10, 6);
    expect(midpoint).toBeGreaterThan(8.5);
    // Resetting back to a named interpolation clears stored custom X metadata.
    const reset = applySegmentInterpolation(next, 'a', 'ease_in');
    expect((reset.metadata as Record<string, unknown>).keyframe_curves).toBeUndefined();

    // Manual tangent edits clear stale stored 2D bezier metadata so preview uses the edited tangent.
    const editedOut = updateClipKeyframeTangent(next, 'a', 'out_tangent', 0);
    expect((editedOut.metadata as Record<string, unknown>).keyframe_curves).toBeUndefined();
    expect(evaluateClipKeyframeProperty(editedOut, 'x', 1, 0)).not.toBeCloseTo(midpoint, 2);

    const editedIn = updateClipKeyframeTangent(next, 'b', 'in_tangent', 0);
    expect((editedIn.metadata as Record<string, unknown>).keyframe_curves).toBeUndefined();

    // Deleting a keyframe prunes its stored curve entry and any preceding segment's stale curve.
    const removedRight = removeClipKeyframe(next, 'x', 2, 60);
    expect((removedRight.metadata as Record<string, unknown>).keyframe_curves).toBeUndefined();
    const removedLeft = removeClipKeyframe(next, 'x', 0, 60);
    expect((removedLeft.metadata as Record<string, unknown>).keyframe_curves).toBeUndefined();
  });
});
