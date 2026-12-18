import type { TimelineClip } from '../../../shared/desktop/dto';
import type { ClipDragMode } from './useClipCellGesture';

const EPSILON = 1e-6;

export type ClipDragFeedbackKind = 'move' | 'trim_start' | 'trim_end' | 'ripple_start' | 'ripple_end';

/** What the floating drag readout shows for a move or trim gesture in flight. */
export interface ClipDragFeedback {
  readonly kind: ClipDragFeedbackKind;
  /** The edge the gesture drives; a move reports its start edge. */
  readonly edge: 'start' | 'end';
  /** Timeline time of the driven edge after snapping. */
  readonly anchorTime: number;
  /** Signed travel of the driven edge since the gesture began. */
  readonly delta: number;
  readonly duration: number;
  readonly durationDelta: number;
  readonly ripple: boolean;
  /** The clip edge that currently sits on a snap target, if any. */
  readonly snapEdge: 'start' | 'end' | null;
  /** Track the clip will land on when the pointer has left its own track. */
  readonly targetTrackId: string | null;
}

function feedbackKind(mode: ClipDragMode): ClipDragFeedbackKind | null {
  switch (mode) {
    case 'move': return 'move';
    case 'start': return 'trim_start';
    case 'end': return 'trim_end';
    case 'ripple_start': return 'ripple_start';
    case 'ripple_end': return 'ripple_end';
    default: return null;
  }
}

/**
 * Derives the contextual drag readout from the gesture's base clip and its live
 * preview. Slip, slide and rate-stretch keep their dedicated overlays.
 */
export function resolveClipDragFeedback({
  mode,
  base,
  visual,
  snapTime,
  targetTrackId,
}: {
  readonly mode: ClipDragMode;
  readonly base: TimelineClip;
  readonly visual: TimelineClip;
  readonly snapTime: number | null;
  readonly targetTrackId: string | null;
}): ClipDragFeedback | null {
  const kind = feedbackKind(mode);
  if (kind === null) return null;
  const baseStart = base.placement.start;
  const baseEnd = baseStart + base.placement.duration;
  const visualStart = visual.placement.start;
  const visualEnd = visualStart + visual.placement.duration;
  const edge = kind === 'trim_end' || kind === 'ripple_end' ? 'end' : 'start';
  const anchorTime = edge === 'end' ? visualEnd : visualStart;
  const delta = anchorTime - (edge === 'end' ? baseEnd : baseStart);
  const snapEdge = snapTime === null
    ? null
    : Math.abs(snapTime - visualStart) <= EPSILON
      ? 'start'
      : Math.abs(snapTime - visualEnd) <= EPSILON
        ? 'end'
        : null;
  if (Math.abs(delta) <= EPSILON && snapEdge === null && targetTrackId === null) return null;
  return {
    kind,
    edge,
    anchorTime,
    delta: Math.abs(delta) <= EPSILON ? 0 : delta,
    duration: visual.placement.duration,
    durationDelta: visual.placement.duration - base.placement.duration,
    ripple: kind === 'ripple_start' || kind === 'ripple_end',
    snapEdge,
    targetTrackId,
  };
}
