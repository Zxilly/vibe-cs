import { describe, expect, it } from 'vitest';

import type { TimelineClip } from '../../../shared/desktop/dto';
import { resolveClipDragFeedback } from './clipDragFeedback';

function clip(start: number, duration: number): TimelineClip {
  return { id: 'clip-a', placement: { start, duration } } as unknown as TimelineClip;
}

describe('resolveClipDragFeedback', () => {
  it('reports the start edge, signed delta and snap edge for a move', () => {
    const feedback = resolveClipDragFeedback({
      mode: 'move',
      base: clip(2, 3),
      visual: clip(4, 3),
      snapTime: 7,
      targetTrackId: null,
    });
    expect(feedback).toMatchObject({
      kind: 'move',
      edge: 'start',
      anchorTime: 4,
      delta: 2,
      durationDelta: 0,
      ripple: false,
      snapEdge: 'end',
      targetTrackId: null,
    });
  });

  it('tracks the end edge and duration change for trim and ripple trims', () => {
    expect(resolveClipDragFeedback({
      mode: 'end',
      base: clip(2, 3),
      visual: clip(2, 2.5),
      snapTime: null,
      targetTrackId: null,
    })).toMatchObject({ kind: 'trim_end', edge: 'end', anchorTime: 4.5, delta: -0.5, duration: 2.5, durationDelta: -0.5, snapEdge: null });
    expect(resolveClipDragFeedback({
      mode: 'ripple_start',
      base: clip(2, 3),
      visual: clip(2.5, 2.5),
      snapTime: 2.5,
      targetTrackId: null,
    })).toMatchObject({ kind: 'ripple_start', edge: 'start', anchorTime: 2.5, delta: 0.5, ripple: true, snapEdge: 'start' });
  });

  it('surfaces a cross-track insertion target even before the clip shifts in time', () => {
    expect(resolveClipDragFeedback({
      mode: 'move',
      base: clip(2, 3),
      visual: clip(2, 3),
      snapTime: null,
      targetTrackId: 'track-v2',
    })).toMatchObject({ kind: 'move', delta: 0, targetTrackId: 'track-v2' });
  });

  it('stays hidden for an idle press and leaves slip, slide and rate stretch to their own overlays', () => {
    expect(resolveClipDragFeedback({ mode: 'move', base: clip(2, 3), visual: clip(2, 3), snapTime: null, targetTrackId: null })).toBeNull();
    expect(resolveClipDragFeedback({ mode: 'move', base: clip(2, 3), visual: clip(4, 3), snapTime: 9, targetTrackId: null })?.snapEdge).toBeNull();
    for (const mode of ['slip', 'slide', 'rate_start', 'rate_end'] as const) {
      expect(resolveClipDragFeedback({ mode, base: clip(2, 3), visual: clip(3, 3), snapTime: 3, targetTrackId: null })).toBeNull();
    }
  });
});
