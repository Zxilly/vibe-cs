import { useEffect, useRef, useState } from 'react';
import type { KeyboardEvent as ReactKeyboardEvent, PointerEvent as ReactPointerEvent, RefObject } from 'react';

import { pxToTime, type TimeScale } from '../../../design/timeline/timeScale';
import type { TimelineClip } from '../../../shared/desktop/dto';
import {
  clipMediaDuration,
  moveTimelineClip,
  resolveTimelineSnap,
  trimTimelineClip,
} from '../timelineInteraction';
import type { TimelineEditTool } from '../TimelineToolStrip';
import { resolveClipDragFeedback } from './clipDragFeedback';
import { pressFraction } from './helpers';
import type { TimelineClipReplaceMode, TimelineSnapPoint } from './types';

export type ClipDragMode =
  | 'move'
  | 'start'
  | 'end'
  | 'ripple_start'
  | 'ripple_end'
  | 'slip'
  | 'slide'
  | 'rate_start'
  | 'rate_end';

export interface UseClipCellGestureArgs {
  readonly clip: TimelineClip;
  readonly selected: boolean;
  readonly canSlip: boolean;
  readonly canSlide: boolean;
  readonly canRateStretch: boolean;
  readonly scale: TimeScale;
  readonly fps: number;
  readonly readOnly: boolean;
  readonly editTool: TimelineEditTool;
  readonly razorEnabled: boolean;
  readonly localTime: number;
  readonly snapPoints: readonly TimelineSnapPoint[];
  readonly snapThresholdSeconds: number;
  readonly scrollLeftRef: RefObject<number>;
  readonly onSelect: (additive: boolean, range: boolean) => void;
  readonly onCrossTrackPreview: (candidateTrackId: string | null) => string | null;
  readonly onMoveCrossTrack: (targetTrackId: string, start: number) => boolean;
  readonly onSeek: (seconds: number) => void;
  readonly onSeekInto: (time: number) => void;
  readonly onRazor: (time: number, allTracks: boolean, followLinkedClips: boolean) => void;
  readonly onTrackSelect: (time: number, direction: 'forward' | 'backward', allTracks: boolean) => void;
  readonly onReplace: (clip: TimelineClip, mode: TimelineClipReplaceMode) => boolean;
  readonly onSnapChange: (time: number | null) => void;
  readonly onDragAutoScroll: (clientX: number | null, onScroll?: (scrollLeft: number) => void) => void;
  readonly onPreviewSlip: (requestedSourceDelta: number) => TimelineClip;
  readonly onPreviewRipple: (edge: 'start' | 'end', timelineTime: number) => TimelineClip;
  readonly onPreviewRateStretch: (edge: 'start' | 'end', timelineTime: number) => TimelineClip;
  readonly onPreviewSlide: (timelineTime: number) => TimelineClip;
  readonly onStopTransport: () => void;
  readonly onClearPreview: () => void;
}

export function useClipCellGesture({
  clip,
  selected,
  canSlip,
  canSlide,
  canRateStretch,
  scale,
  fps,
  readOnly,
  editTool,
  razorEnabled,
  localTime,
  snapPoints,
  snapThresholdSeconds,
  scrollLeftRef,
  onSelect,
  onCrossTrackPreview,
  onMoveCrossTrack,
  onSeek,
  onSeekInto,
  onRazor,
  onTrackSelect,
  onReplace,
  onSnapChange,
  onDragAutoScroll,
  onPreviewSlip,
  onPreviewRipple,
  onPreviewRateStretch,
  onPreviewSlide,
  onStopTransport,
  onClearPreview,
}: UseClipCellGestureArgs) {
  const [visualClip, setVisualClip] = useState(clip);
  const visualClipRef = useRef(visualClip);
  // oxlint-disable-next-line react/refs -- latest-value ref for handlers and effects; render does not read it
  visualClipRef.current = visualClip;
  const windowMouseUpRef = useRef<(() => void) | null>(null);
  const lastGestureWasDragRef = useRef(false);
  const gesture = useRef<{
    readonly pointerId: number;
    readonly clientX: number;
    readonly scrollLeft: number;
    readonly mode: ClipDragMode;
    readonly clip: TimelineClip;
    lastClientX: number;
    shiftKey: boolean;
    moved: boolean;
    targetTrackId: string | null;
    /** Where along the clip the press landed, 0–1, for a click that seeks. */
    readonly pressFraction: number;
  } | null>(null);
  /** Render-visible gesture telemetry that drives the floating drag readout. */
  const [dragTelemetry, setDragTelemetry] = useState<{
    readonly base: TimelineClip;
    readonly mode: ClipDragMode;
    readonly snapTime: number | null;
    readonly targetTrackId: string | null;
  } | null>(null);
  const cancelListenersRef = useRef<(() => void) | null>(null);
  const detachCancelListeners = () => {
    const detach = cancelListenersRef.current;
    cancelListenersRef.current = null;
    detach?.();
  };

  useEffect(() => {
    // oxlint-disable-next-line react/set-state-in-effect -- adopts the committed clip after a commit or undo; a gesture writes the same state
    setVisualClip(clip);
    visualClipRef.current = clip;
  }, [clip]);

  useEffect(() => () => {
    if (windowMouseUpRef.current !== null) window.removeEventListener('mouseup', windowMouseUpRef.current);
    cancelListenersRef.current?.();
    cancelListenersRef.current = null;
  }, []);

  const gestureBaseClip = dragTelemetry?.base ?? clip;
  const slipDelta = dragTelemetry?.mode === 'slip' ? visualClip.placement.source_in - gestureBaseClip.placement.source_in : 0;
  const slideDelta = dragTelemetry?.mode === 'slide' ? visualClip.placement.start - gestureBaseClip.placement.start : 0;
  const rateStretching = Math.abs(visualClip.placement.speed - gestureBaseClip.placement.speed) > 1e-9;

  const updateVisualGesture = (
    active: NonNullable<typeof gesture.current>,
    clientX: number,
    currentScrollLeft: number,
    shiftKey: boolean,
  ) => {
    const deltaSeconds = pxToTime(
      scale,
      clientX - active.clientX + currentScrollLeft - active.scrollLeft,
    );
    const otherSnapTimes = () => snapPoints
      .filter((point) => point.clipId !== active.clip.id)
      .map((point) => point.time);
    const markMoved = () => {
      if (Math.abs(clientX - active.clientX + currentScrollLeft - active.scrollLeft) > 5) active.moved = true;
    };
    const reportSnap = (snapTime: number | null) => {
      onSnapChange(snapTime);
      setDragTelemetry((current) => (current === null || current.snapTime === snapTime ? current : { ...current, snapTime }));
    };
    if (active.mode === 'slip') {
      reportSnap(null);
      const next = onPreviewSlip(-deltaSeconds);
      visualClipRef.current = next;
      setVisualClip(next);
      markMoved();
      return;
    }
    if (active.mode === 'slide') {
      const rawStart = active.clip.placement.start + deltaSeconds;
      const snap = shiftKey
        ? { anchorTime: rawStart, snapTime: null }
        : resolveTimelineSnap(rawStart, [0, active.clip.placement.duration], otherSnapTimes(), snapThresholdSeconds);
      const next = onPreviewSlide(snap.anchorTime);
      reportSnap(snap.snapTime);
      visualClipRef.current = next;
      setVisualClip(next);
      markMoved();
      return;
    }
    if (active.mode === 'rate_start' || active.mode === 'rate_end') {
      const rawAnchor = active.mode === 'rate_end'
        ? active.clip.placement.start + active.clip.placement.duration + deltaSeconds
        : active.clip.placement.start + deltaSeconds;
      const snap = shiftKey
        ? { anchorTime: rawAnchor, snapTime: null }
        : resolveTimelineSnap(rawAnchor, [0], otherSnapTimes(), snapThresholdSeconds);
      const next = onPreviewRateStretch(active.mode === 'rate_end' ? 'end' : 'start', snap.anchorTime);
      reportSnap(snap.snapTime);
      visualClipRef.current = next;
      setVisualClip(next);
      markMoved();
      return;
    }
    if (active.mode === 'ripple_start' || active.mode === 'ripple_end') {
      const edge = active.mode === 'ripple_start' ? 'start' : 'end';
      const rawAnchor = edge === 'end'
        ? active.clip.placement.start + active.clip.placement.duration + deltaSeconds
        : active.clip.placement.start + deltaSeconds;
      const snap = shiftKey
        ? { anchorTime: rawAnchor, snapTime: null }
        : resolveTimelineSnap(rawAnchor, [0], otherSnapTimes(), snapThresholdSeconds);
      const next = onPreviewRipple(edge, snap.anchorTime);
      reportSnap(snap.snapTime);
      visualClipRef.current = next;
      setVisualClip(next);
      markMoved();
      return;
    }
    const rawAnchor = active.mode === 'end'
      ? active.clip.placement.start + active.clip.placement.duration + deltaSeconds
      : active.clip.placement.start + deltaSeconds;
    const snap = shiftKey
      ? { anchorTime: rawAnchor, snapTime: null }
      : resolveTimelineSnap(
          rawAnchor,
          active.mode === 'move' ? [0, active.clip.placement.duration] : [0],
          otherSnapTimes(),
          snapThresholdSeconds,
        );
    reportSnap(snap.snapTime);
    const next = active.mode === 'move'
      ? moveTimelineClip(active.clip, snap.anchorTime, fps)
      : trimTimelineClip(
          active.clip,
          active.mode,
          snap.anchorTime,
          fps,
          clipMediaDuration(active.clip),
        );
    visualClipRef.current = next;
    setVisualClip(next);
    markMoved();
  };

  const finishGestureCore = () => {
    const active = gesture.current;
    if (active === null) return;
    gesture.current = null;
    detachCancelListeners();
    setDragTelemetry(null);
    if (windowMouseUpRef.current !== null) {
      window.removeEventListener('mouseup', windowMouseUpRef.current);
      windowMouseUpRef.current = null;
    }
    onDragAutoScroll(null);
    onCrossTrackPreview(null);
    onSnapChange(null);
    if (active.mode === 'slip' || active.mode === 'slide' || active.mode === 'rate_start' || active.mode === 'rate_end' || active.mode === 'ripple_start' || active.mode === 'ripple_end') onClearPreview();
    const replacement = visualClipRef.current;
    lastGestureWasDragRef.current = active.moved;
    if (active.mode === 'move'
      && active.targetTrackId !== null
      && onMoveCrossTrack(active.targetTrackId, replacement.placement.start)) return;
    if (JSON.stringify(replacement.placement) !== JSON.stringify(active.clip.placement)
      && onReplace(replacement, active.mode)) {
      return;
    }
    visualClipRef.current = active.clip;
    setVisualClip(active.clip);
    if (active.mode === 'move' && !active.moved) {
      const { start, duration } = active.clip.placement;
      onSeekInto(start + Math.min(duration - 1 / fps, Math.max(0, duration * active.pressFraction)));
    }
  };

  const beginGesture = (event: ReactPointerEvent<HTMLElement>, mode: ClipDragMode) => {
    if (readOnly
      || event.button !== 0
      || (mode === 'slip' && !canSlip)
      || (mode === 'slide' && !canSlide)
      || ((mode === 'rate_start' || mode === 'rate_end') && !canRateStretch)) return;
    event.preventDefault();
    event.stopPropagation();
    const additive = event.ctrlKey || event.metaKey;
    const range = event.shiftKey;
    if (!selected || additive || range) onSelect(additive, range);
    if (additive || range) return;
    if (mode === 'slip' || mode === 'slide' || mode === 'rate_start' || mode === 'rate_end') {
      onStopTransport();
      onSeek(clip.placement.start + Math.min(
        clip.placement.duration - 1 / fps,
        Math.max(0, localTime),
      ));
    }
    event.currentTarget.setPointerCapture?.(event.pointerId);
    gesture.current = {
      pointerId: event.pointerId,
      clientX: event.clientX,
      scrollLeft: scrollLeftRef.current ?? 0,
      mode,
      clip,
      lastClientX: event.clientX,
      shiftKey: event.shiftKey,
      moved: false,
      targetTrackId: null,
      pressFraction: pressFraction(event),
    };
    lastGestureWasDragRef.current = false;
    onDragAutoScroll(event.clientX, (nextScrollLeft) => {
      const active = gesture.current;
      if (active !== null) updateVisualGesture(active, active.lastClientX, nextScrollLeft, active.shiftKey);
    });
    const finishFromWindow = () => finishGestureCore();
    windowMouseUpRef.current = finishFromWindow;
    window.addEventListener('mouseup', finishFromWindow, { once: true });
    // Escape or losing window focus abandons the gesture: the preview reverts and nothing commits.
    detachCancelListeners();
    const cancelOnEscape = (keyEvent: KeyboardEvent) => {
      if (keyEvent.key !== 'Escape' || gesture.current === null) return;
      keyEvent.preventDefault();
      keyEvent.stopPropagation();
      cancelGesture();
    };
    const cancelOnBlur = () => {
      if (gesture.current !== null) cancelGesture();
    };
    window.addEventListener('keydown', cancelOnEscape, true);
    window.addEventListener('blur', cancelOnBlur);
    cancelListenersRef.current = () => {
      window.removeEventListener('keydown', cancelOnEscape, true);
      window.removeEventListener('blur', cancelOnBlur);
    };
    setDragTelemetry({ base: clip, mode, snapTime: null, targetTrackId: null });
  };

  const updateGesture = (event: ReactPointerEvent<HTMLElement>) => {
    const active = gesture.current;
    if (active === null || active.pointerId !== event.pointerId) return;
    event.preventDefault();
    active.lastClientX = event.clientX;
    active.shiftKey = event.shiftKey;
    if (active.mode === 'move') {
      const target = globalThis.document.elementFromPoint?.(event.clientX, event.clientY)
        ?.closest<HTMLElement>('[data-timeline-track-id]')
        ?.dataset.timelineTrackId ?? null;
      active.targetTrackId = onCrossTrackPreview(target);
      if (active.targetTrackId !== null) active.moved = true;
      const targetTrackId = active.targetTrackId;
      setDragTelemetry((current) => (
        current === null || current.targetTrackId === targetTrackId ? current : { ...current, targetTrackId }
      ));
    }
    onDragAutoScroll(event.clientX);
    updateVisualGesture(active, event.clientX, scrollLeftRef.current ?? 0, event.shiftKey);
  };

  const finishGesture = (event: ReactPointerEvent<HTMLElement>) => {
    const active = gesture.current;
    if (active === null || active.pointerId !== event.pointerId) return;
    event.preventDefault();
    finishGestureCore();
    event.currentTarget.releasePointerCapture?.(event.pointerId);
  };

  const cancelGesture = () => {
    const active = gesture.current;
    gesture.current = null;
    detachCancelListeners();
    setDragTelemetry(null);
    // A cancelled drag must not fall through to the click that seeks or selects.
    if (active !== null) lastGestureWasDragRef.current = active.moved;
    if (windowMouseUpRef.current !== null) window.removeEventListener('mouseup', windowMouseUpRef.current);
    windowMouseUpRef.current = null;
    visualClipRef.current = clip;
    setVisualClip(clip);
    onSnapChange(null);
    onCrossTrackPreview(null);
    onDragAutoScroll(null);
    onClearPreview();
  };

  const handleClipPointerDown = (event: ReactPointerEvent<HTMLButtonElement>) => {
    if (editTool === 'track_forward' || editTool === 'track_backward') {
      if (event.button !== 0) return;
      event.preventDefault();
      event.stopPropagation();
      const bounds = event.currentTarget.getBoundingClientRect();
      const fraction = Math.min(1, Math.max(0, (event.clientX - bounds.left) / Math.max(1, bounds.width)));
      lastGestureWasDragRef.current = true;
      onTrackSelect(
        clip.placement.start + clip.placement.duration * fraction,
        editTool === 'track_forward' ? 'forward' : 'backward',
        event.shiftKey,
      );
      return;
    }
    if (editTool === 'razor') {
      if (!razorEnabled || event.button !== 0) return;
      event.preventDefault();
      event.stopPropagation();
      const bounds = event.currentTarget.getBoundingClientRect();
      const fraction = Math.min(1, Math.max(0, (event.clientX - bounds.left) / Math.max(1, bounds.width)));
      lastGestureWasDragRef.current = true;
      onStopTransport();
      onRazor(
        clip.placement.start + clip.placement.duration * fraction,
        event.shiftKey,
        !event.altKey,
      );
      return;
    }
    if (editTool === 'ripple') {
      if (readOnly || event.button !== 0) return;
      const bounds = event.currentTarget.getBoundingClientRect();
      const leftDistance = Math.abs(event.clientX - bounds.left);
      const rightDistance = Math.abs(bounds.right - event.clientX);
      if (Math.min(leftDistance, rightDistance) > 12) {
        onSelect(event.ctrlKey || event.metaKey, event.shiftKey);
        return;
      }
      beginGesture(event, leftDistance <= rightDistance ? 'ripple_start' : 'ripple_end');
      return;
    }
    if (editTool === 'rolling' || editTool === 'rate') {
      if (event.button !== 0) return;
      event.preventDefault();
      event.stopPropagation();
      onSelect(event.ctrlKey || event.metaKey, event.shiftKey);
      return;
    }
    beginGesture(event, editTool === 'slip' ? 'slip' : editTool === 'slide' ? 'slide' : 'move');
  };

  const handleClipKeyDown = (event: ReactKeyboardEvent<HTMLButtonElement>) => {
    if (readOnly || editTool === 'razor' || editTool === 'track_forward' || editTool === 'track_backward') return;
    const direction = event.key === 'ArrowRight' ? 1 : event.key === 'ArrowLeft' ? -1 : 0;
    const frames = event.shiftKey ? 5 : 1;
    if (direction !== 0 && event.altKey && (event.ctrlKey || event.metaKey)) {
      event.preventDefault();
      event.stopPropagation();
      if (!canSlip) return;
      const replacement = onPreviewSlip(direction * frames / fps);
      onClearPreview();
      onReplace(replacement, 'slip');
      return;
    }
    if (direction !== 0 && event.altKey && !event.ctrlKey && !event.metaKey) {
      event.preventDefault();
      event.stopPropagation();
      onReplace(
        moveTimelineClip(clip, clip.placement.start + direction * frames / fps, fps),
        'move',
      );
      return;
    }
    if ((event.key === ',' || event.key === '.') && event.altKey && !event.ctrlKey && !event.metaKey) {
      event.preventDefault();
      event.stopPropagation();
      if (!canSlide) return;
      const slideDirection = event.key === '.' ? 1 : -1;
      const replacement = onPreviewSlide(clip.placement.start + slideDirection * frames / fps);
      onClearPreview();
      onReplace(replacement, 'slide');
    }
  };

  return {
    visualClip,
    lastGestureWasDragRef,
    slipDelta,
    slideDelta,
    rateStretching,
    beginGesture,
    updateGesture,
    finishGesture,
    cancelGesture,
    handleClipPointerDown,
    handleClipKeyDown,
    dragFeedback: dragTelemetry === null
      ? null
      : resolveClipDragFeedback({
          mode: dragTelemetry.mode,
          base: gestureBaseClip,
          visual: visualClip,
          snapTime: dragTelemetry.snapTime,
          targetTrackId: dragTelemetry.targetTrackId,
        }),
  };
}
