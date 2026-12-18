import { useEffect, useRef, useState } from 'react';
import type { DragEvent as ReactDragEvent, MutableRefObject, PointerEvent as ReactPointerEvent, RefObject } from 'react';

import type { TimeScale } from '../../../design/timeline/timeScale';
import {
  clearProjectMediaDrag,
  hasProjectMediaDrag,
  readProjectMediaDrag,
  type ProjectMediaDragPayload,
} from '../mediaDrag';
import { resolveTimelineSnap, timelineEdgeScrollStep } from '../timelineInteraction';
import type { TimelineEditTool } from '../TimelineToolStrip';
import type {
  RenderedTrack,
  TimelineMediaDrop,
  TimelineMediaDropPreview,
  TimelineSnapPoint,
} from './types';

export function useTimelineMarqueeAndDrop({
  viewportRef,
  timelineScrollLeftRef,
  setScrollLeft,
  contentWidth,
  scale,
  readOnly,
  editTool,
  selectedClipIds,
  snapEnabled,
  snapPoints,
  effectiveZoomMultiplier,
  setSnapGuideTime,
  timeAtClientX,
  seekFromPointer,
  setTimelineScroll,
  changeZoomMultiplier,
  onSelectClips,
  onDropMediaAsset,
}: {
  readonly viewportRef: RefObject<HTMLDivElement | null>;
  readonly timelineScrollLeftRef: MutableRefObject<number>;
  readonly setScrollLeft: (scrollLeft: number) => void;
  readonly contentWidth: number;
  readonly scale: TimeScale;
  readonly readOnly: boolean;
  readonly editTool: TimelineEditTool;
  readonly selectedClipIds: readonly string[];
  readonly snapEnabled: boolean;
  readonly snapPoints: readonly TimelineSnapPoint[];
  readonly effectiveZoomMultiplier: number;
  readonly setSnapGuideTime: (time: number | null) => void;
  readonly timeAtClientX: (clientX: number) => number | null;
  readonly seekFromPointer: (event: ReactPointerEvent<HTMLElement>) => void;
  readonly setTimelineScroll: (requestedLeft: number, requestedTop?: number) => void;
  readonly changeZoomMultiplier: (requested: number, requestedAnchorPx?: number) => void;
  readonly onSelectClips: (clipIds: readonly string[]) => void;
  readonly onDropMediaAsset: (drop: TimelineMediaDrop) => void;
}) {
  const [mediaDropPreview, setMediaDropPreview] = useState<TimelineMediaDropPreview | null>(null);
  const [marqueeBounds, setMarqueeBounds] = useState<{
    readonly left: number;
    readonly top: number;
    readonly width: number;
    readonly height: number;
  } | null>(null);
  const marqueeGesture = useRef<{
    readonly pointerId: number;
    readonly startClientX: number;
    readonly startClientY: number;
    readonly startContentX: number;
    readonly startContentY: number;
    readonly additive: boolean;
    readonly initialSelection: readonly string[];
    active: boolean;
    lastClientX: number;
    lastClientY: number;
  } | null>(null);
  const handGesture = useRef<{
    readonly pointerId: number;
    readonly clientX: number;
    readonly clientY: number;
    readonly scrollLeft: number;
    readonly scrollTop: number;
  } | null>(null);
  const marqueeScrollFrameRef = useRef<number | null>(null);
  const marqueeWindowMouseUpRef = useRef<(() => void) | null>(null);

  useEffect(() => () => {
    if (marqueeScrollFrameRef.current !== null) cancelAnimationFrame(marqueeScrollFrameRef.current);
    if (marqueeWindowMouseUpRef.current !== null) window.removeEventListener('mouseup', marqueeWindowMouseUpRef.current);
  }, []);

  const snapEditTime = (timeSeconds: number, bypass: boolean): number => {
    if (!snapEnabled || bypass) {
      setSnapGuideTime(null);
      return timeSeconds;
    }
    const snap = resolveTimelineSnap(
      timeSeconds,
      [0],
      snapPoints.map((point) => point.time),
      10 / scale.pixelsPerSecond,
    );
    setSnapGuideTime(snap.snapTime);
    return snap.anchorTime;
  };

  const canDropMediaOnTrack = (track: RenderedTrack, payload: ProjectMediaDragPayload) => (
    !readOnly
    && !track.track.locked
    && !track.derivedAudio
    && track.kind === payload.kind
  );

  const previewMediaDrop = (event: ReactDragEvent<HTMLElement>, track: RenderedTrack) => {
    if (!hasProjectMediaDrag(event.dataTransfer)) return;
    const payload = readProjectMediaDrag(event.dataTransfer);
    if (payload === null || !canDropMediaOnTrack(track, payload)) {
      event.dataTransfer.dropEffect = 'none';
      if (mediaDropPreview?.trackId === track.track.id) setMediaDropPreview(null);
      setSnapGuideTime(null);
      return;
    }
    const rawTimeSeconds = timeAtClientX(event.clientX);
    if (rawTimeSeconds === null) return;
    const timeSeconds = snapEditTime(rawTimeSeconds, event.shiftKey);
    event.preventDefault();
    event.stopPropagation();
    event.dataTransfer.dropEffect = 'copy';
    setMediaDropPreview({
      ...payload,
      trackId: track.track.id,
      timeSeconds,
      mode: event.ctrlKey || event.metaKey ? 'insert' : 'overwrite',
    });
  };

  const commitMediaDrop = (event: ReactDragEvent<HTMLElement>, track: RenderedTrack) => {
    const payload = readProjectMediaDrag(event.dataTransfer);
    const rawTimeSeconds = timeAtClientX(event.clientX);
    const timeSeconds = rawTimeSeconds === null ? null : snapEditTime(rawTimeSeconds, event.shiftKey);
    setMediaDropPreview(null);
    setSnapGuideTime(null);
    clearProjectMediaDrag();
    if (payload === null || timeSeconds === null || !canDropMediaOnTrack(track, payload)) return;
    event.preventDefault();
    event.stopPropagation();
    onDropMediaAsset({
      assetId: payload.assetId,
      trackId: track.track.id,
      timeSeconds,
      mode: event.ctrlKey || event.metaKey ? 'insert' : 'overwrite',
    });
  };

  const previewEmptyAreaMediaDrop = (event: ReactDragEvent<HTMLElement>) => {
    if (!hasProjectMediaDrag(event.dataTransfer)) return;
    const payload = readProjectMediaDrag(event.dataTransfer);
    if (readOnly || payload === null) {
      event.dataTransfer.dropEffect = 'none';
      if (mediaDropPreview?.trackId === null) setMediaDropPreview(null);
      setSnapGuideTime(null);
      return;
    }
    const rawTimeSeconds = timeAtClientX(event.clientX);
    if (rawTimeSeconds === null) return;
    const timeSeconds = snapEditTime(rawTimeSeconds, event.shiftKey);
    event.preventDefault();
    event.stopPropagation();
    event.dataTransfer.dropEffect = 'copy';
    setMediaDropPreview({
      ...payload,
      trackId: null,
      timeSeconds,
      mode: event.ctrlKey || event.metaKey ? 'insert' : 'overwrite',
    });
  };

  const commitEmptyAreaMediaDrop = (event: ReactDragEvent<HTMLElement>) => {
    const payload = readProjectMediaDrag(event.dataTransfer);
    const rawTimeSeconds = timeAtClientX(event.clientX);
    const timeSeconds = rawTimeSeconds === null ? null : snapEditTime(rawTimeSeconds, event.shiftKey);
    setMediaDropPreview(null);
    setSnapGuideTime(null);
    clearProjectMediaDrag();
    if (readOnly || payload === null || timeSeconds === null) return;
    event.preventDefault();
    event.stopPropagation();
    onDropMediaAsset({
      assetId: payload.assetId,
      trackId: null,
      timeSeconds,
      mode: event.ctrlKey || event.metaKey ? 'insert' : 'overwrite',
    });
  };

  const marqueeContentPosition = (clientX: number, clientY: number) => {
    const viewport = viewportRef.current;
    if (viewport === null) return null;
    const bounds = viewport.getBoundingClientRect();
    return {
      x: clientX - bounds.left + viewport.scrollLeft,
      y: clientY - bounds.top + viewport.scrollTop,
    };
  };

  const refreshMarqueeSelection = (clientX: number, clientY: number) => {
    const gesture = marqueeGesture.current;
    const viewport = viewportRef.current;
    if (gesture === null || viewport === null) return;
    const position = marqueeContentPosition(clientX, clientY);
    if (position === null) return;
    const bounds = {
      left: Math.min(gesture.startContentX, position.x),
      top: Math.min(gesture.startContentY, position.y),
      width: Math.abs(position.x - gesture.startContentX),
      height: Math.abs(position.y - gesture.startContentY),
    };
    setMarqueeBounds(bounds);
    const viewportBounds = viewport.getBoundingClientRect();
    const intersected = [...viewport.querySelectorAll<HTMLElement>('[data-timeline-clip-id]')]
      .filter((element) => {
        const rect = element.getBoundingClientRect();
        const contentRect = {
          left: rect.left - viewportBounds.left + viewport.scrollLeft,
          right: rect.right - viewportBounds.left + viewport.scrollLeft,
          top: rect.top - viewportBounds.top + viewport.scrollTop,
          bottom: rect.bottom - viewportBounds.top + viewport.scrollTop,
        };
        return contentRect.right >= bounds.left
          && contentRect.left <= bounds.left + bounds.width
          && contentRect.bottom >= bounds.top
          && contentRect.top <= bounds.top + bounds.height;
      })
      .map((element) => element.dataset.timelineClipId)
      .filter((clipId): clipId is string => clipId !== undefined);
    onSelectClips(gesture.additive
      ? [...new Set([...gesture.initialSelection, ...intersected])]
      : [...new Set(intersected)]);
  };

  const stopMarqueeAutoScroll = () => {
    if (marqueeScrollFrameRef.current !== null) cancelAnimationFrame(marqueeScrollFrameRef.current);
    marqueeScrollFrameRef.current = null;
  };

  const ensureMarqueeAutoScroll = () => {
    if (marqueeScrollFrameRef.current !== null) return;
    const tick = () => {
      const gesture = marqueeGesture.current;
      const viewport = viewportRef.current;
      if (gesture === null || !gesture.active || viewport === null) {
        marqueeScrollFrameRef.current = null;
        return;
      }
      const bounds = viewport.getBoundingClientRect();
      const trackHead = Number.parseFloat(getComputedStyle(viewport).getPropertyValue('--w-track-head')) || 0;
      const horizontalStep = timelineEdgeScrollStep(
        gesture.lastClientX,
        bounds.left + trackHead,
        bounds.right,
      );
      const verticalStep = timelineEdgeScrollStep(
        gesture.lastClientY,
        bounds.top,
        bounds.bottom,
        40,
        18,
      );
      const maximumLeft = Math.max(0, trackHead + contentWidth - viewport.clientWidth);
      const maximumTop = Math.max(0, viewport.scrollHeight - viewport.clientHeight);
      const nextLeft = Math.min(maximumLeft, Math.max(0, viewport.scrollLeft + horizontalStep));
      const nextTop = Math.min(maximumTop, Math.max(0, viewport.scrollTop + verticalStep));
      if (Math.abs(nextLeft - viewport.scrollLeft) > 0.01 || Math.abs(nextTop - viewport.scrollTop) > 0.01) {
        viewport.scrollLeft = nextLeft;
        viewport.scrollTop = nextTop;
        timelineScrollLeftRef.current = nextLeft;
        setScrollLeft(nextLeft);
        refreshMarqueeSelection(gesture.lastClientX, gesture.lastClientY);
      }
      marqueeScrollFrameRef.current = requestAnimationFrame(tick);
    };
    marqueeScrollFrameRef.current = requestAnimationFrame(tick);
  };

  const finishMarqueeSelection = () => {
    stopMarqueeAutoScroll();
    if (marqueeWindowMouseUpRef.current !== null) {
      window.removeEventListener('mouseup', marqueeWindowMouseUpRef.current);
      marqueeWindowMouseUpRef.current = null;
    }
    marqueeGesture.current = null;
    setMarqueeBounds(null);
  };

  const updateMarqueeSelection = (event: ReactPointerEvent<HTMLElement>) => {
    const gesture = marqueeGesture.current;
    if (gesture === null || gesture.pointerId !== event.pointerId) return;
    event.preventDefault();
    gesture.lastClientX = event.clientX;
    gesture.lastClientY = event.clientY;
    const deltaX = Math.abs(event.clientX - gesture.startClientX);
    const deltaY = Math.abs(event.clientY - gesture.startClientY);
    if (!gesture.active && deltaX <= 5 && deltaY <= 5) return;
    gesture.active = true;
    refreshMarqueeSelection(event.clientX, event.clientY);
    ensureMarqueeAutoScroll();
    if (marqueeWindowMouseUpRef.current === null) {
      const finishFromWindow = () => finishMarqueeSelection();
      marqueeWindowMouseUpRef.current = finishFromWindow;
      window.addEventListener('mouseup', finishFromWindow, { once: true });
    }
  };

  const gridPointerHandlers = {
    onPointerDownCapture: (event: ReactPointerEvent<HTMLDivElement>) => {
      if (event.button !== 0) return;
      const viewport = viewportRef.current;
      if (editTool === 'hand' && viewport !== null) {
        event.preventDefault();
        event.stopPropagation();
        handGesture.current = {
          pointerId: event.pointerId,
          clientX: event.clientX,
          clientY: event.clientY,
          scrollLeft: viewport.scrollLeft,
          scrollTop: viewport.scrollTop,
        };
        try { event.currentTarget.setPointerCapture?.(event.pointerId); } catch { /* Synthetic/non-primary pointer; window events still continue. */ }
      } else if (editTool === 'zoom' && viewport !== null) {
        event.preventDefault();
        event.stopPropagation();
        const bounds = viewport.getBoundingClientRect();
        const trackHead = Number.parseFloat(getComputedStyle(viewport).getPropertyValue('--w-track-head')) || 0;
        changeZoomMultiplier(effectiveZoomMultiplier * (event.altKey ? 0.5 : 2), event.clientX - bounds.left - trackHead);
      }
    },
    onPointerMoveCapture: (event: ReactPointerEvent<HTMLDivElement>) => {
      const hand = handGesture.current;
      if (hand === null || hand.pointerId !== event.pointerId) return;
      event.preventDefault();
      event.stopPropagation();
      setTimelineScroll(hand.scrollLeft - (event.clientX - hand.clientX), hand.scrollTop - (event.clientY - hand.clientY));
    },
    onPointerUpCapture: (event: ReactPointerEvent<HTMLDivElement>) => {
      if (handGesture.current?.pointerId !== event.pointerId) return;
      event.preventDefault();
      event.stopPropagation();
      handGesture.current = null;
      try { event.currentTarget.releasePointerCapture?.(event.pointerId); } catch { /* See capture note above. */ }
    },
    onPointerDown: (event: ReactPointerEvent<HTMLDivElement>) => {
      if (event.button !== 0 || !(event.target instanceof Element)) return;
      const viewport = viewportRef.current;
      if (event.target.closest('button,[role="separator"]')) return;
      const position = marqueeContentPosition(event.clientX, event.clientY);
      if (position === null || viewport === null) return;
      const trackHead = Number.parseFloat(getComputedStyle(viewport).getPropertyValue('--w-track-head')) || 0;
      if (position.x < trackHead) return;
      event.preventDefault();
      event.currentTarget.setPointerCapture?.(event.pointerId);
      marqueeGesture.current = {
        pointerId: event.pointerId,
        startClientX: event.clientX,
        startClientY: event.clientY,
        startContentX: position.x,
        startContentY: position.y,
        additive: event.ctrlKey || event.metaKey,
        initialSelection: selectedClipIds,
        active: false,
        lastClientX: event.clientX,
        lastClientY: event.clientY,
      };
    },
    onPointerMove: (event: ReactPointerEvent<HTMLDivElement>) => {
      const hand = handGesture.current;
      if (hand !== null && hand.pointerId === event.pointerId) {
        event.preventDefault();
        setTimelineScroll(
          hand.scrollLeft - (event.clientX - hand.clientX),
          hand.scrollTop - (event.clientY - hand.clientY),
        );
        return;
      }
      updateMarqueeSelection(event);
    },
    onPointerUp: (event: ReactPointerEvent<HTMLDivElement>) => {
      if (handGesture.current?.pointerId === event.pointerId) {
        handGesture.current = null;
        event.currentTarget.releasePointerCapture?.(event.pointerId);
        return;
      }
      const gesture = marqueeGesture.current;
      if (gesture === null || gesture.pointerId !== event.pointerId) return;
      event.preventDefault();
      if (!gesture.active) {
        if (!gesture.additive) onSelectClips([]);
        seekFromPointer(event);
      }
      finishMarqueeSelection();
      event.currentTarget.releasePointerCapture?.(event.pointerId);
    },
    onPointerCancel: () => {
      handGesture.current = null;
      const gesture = marqueeGesture.current;
      if (gesture !== null) onSelectClips(gesture.initialSelection);
      finishMarqueeSelection();
    },
  };

  return {
    mediaDropPreview,
    setMediaDropPreview,
    marqueeBounds,
    previewMediaDrop,
    commitMediaDrop,
    previewEmptyAreaMediaDrop,
    commitEmptyAreaMediaDrop,
    gridPointerHandlers,
  };
}
