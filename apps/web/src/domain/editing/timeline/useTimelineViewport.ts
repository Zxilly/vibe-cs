import { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import type { PointerEvent as ReactPointerEvent } from 'react';

import {
  MAX_ZOOM,
  createFittedTimeScale,
  pxToTime,
  rulerTicks,
  timelineFollowScroll,
  timeToPx,
  zoomAtAnchor,
} from '../../../design/timeline/timeScale';
import type { EditingDocument, TimelineClip } from '../../../shared/desktop/dto';
import {
  resolveTimelineSnap,
  snapTimeToFrame,
  timelineEdgeScrollStep,
} from '../timelineInteraction';

export function useTimelineViewport({
  document,
  selectedClips,
  playheadSeconds,
  rollingPreviewTime,
  slidePreviewTime,
  ratePreviewDuration,
  transportPlaying,
  smoothScrollEnabled,
  playheadSnapTimes,
  onSeek,
}: {
  readonly document: EditingDocument;
  readonly selectedClips: readonly TimelineClip[];
  readonly playheadSeconds: number;
  readonly rollingPreviewTime: number | null;
  readonly slidePreviewTime: number | null;
  readonly ratePreviewDuration: number | null;
  readonly transportPlaying: boolean;
  readonly smoothScrollEnabled: boolean;
  readonly playheadSnapTimes: readonly number[];
  readonly onSeek: (seconds: number) => void;
}) {
  const viewportRef = useRef<HTMLDivElement>(null);
  const timelinePanelRef = useRef<HTMLDivElement>(null);
  const timelineWheelHandlerRef = useRef<(event: WheelEvent) => void>(() => undefined);
  const [compactRows, setCompactRows] = useState(false);
  const [viewportWidth, setViewportWidth] = useState(1_000);
  const [zoomMultiplier, setZoomMultiplier] = useState(1);
  const [scrollLeft, setScrollLeft] = useState(0);

  const seekFrameRef = useRef<number | null>(null);
  const queuedSeekRef = useRef<number | null>(null);
  const pendingZoomScrollRef = useRef<number | null>(null);
  const timelineScrollLeftRef = useRef(scrollLeft);
  // oxlint-disable-next-line react/refs -- latest-value ref for handlers and effects; render does not read it
  timelineScrollLeftRef.current = scrollLeft;
  const dragPointerXRef = useRef<number | null>(null);
  const dragScrollFrameRef = useRef<number | null>(null);
  const dragScrollUpdateRef = useRef<((scrollLeft: number) => void) | null>(null);

  useLayoutEffect(() => {
    const element = viewportRef.current;
    if (element === null || typeof ResizeObserver === 'undefined') return undefined;
    const update = () => {
      const trackHead = Number.parseFloat(getComputedStyle(element).getPropertyValue('--w-track-head')) || 0;
      setCompactRows(element.clientHeight > 0 && element.clientHeight < 160);
      setViewportWidth(Math.max(1, element.clientWidth - trackHead));
    };
    update();
    const observer = new ResizeObserver(update);
    observer.observe(element);
    return () => observer.disconnect();
  }, []);

  const fitScale = createFittedTimeScale(viewportWidth, document.duration_seconds);
  const fitZoom = fitScale.zoom;
  const maximumZoomMultiplier = Math.max(1, MAX_ZOOM / fitZoom);
  const effectiveZoomMultiplier = Math.min(maximumZoomMultiplier, Math.max(1, zoomMultiplier));
  const scale = useMemo(
    () => createFittedTimeScale(viewportWidth, document.duration_seconds, effectiveZoomMultiplier),
    [viewportWidth, document.duration_seconds, effectiveZoomMultiplier],
  );
  const displayedDuration = ratePreviewDuration ?? document.duration_seconds;
  const contentWidth = Math.max(viewportWidth, timeToPx(scale, displayedDuration));
  const thumbnailWindowStartPx = Math.max(0, Math.floor(scrollLeft / 160) * 160 - 160);
  const thumbnailWindowEndPx = thumbnailWindowStartPx + viewportWidth + 320;
  const ticks = rulerTicks(scale, {
    fromSeconds: pxToTime(scale, Math.max(0, scrollLeft - 100)),
    toSeconds: Math.min(displayedDuration, pxToTime(scale, scrollLeft + viewportWidth + 100)),
    minMajorGapPx: 88,
    fps: document.fps,
  });

  useLayoutEffect(() => {
    const nextScrollLeft = pendingZoomScrollRef.current;
    const viewport = viewportRef.current;
    if (nextScrollLeft === null || viewport === null) return;
    pendingZoomScrollRef.current = null;
    viewport.scrollLeft = nextScrollLeft;
    timelineScrollLeftRef.current = nextScrollLeft;
    setScrollLeft(nextScrollLeft);
  }, [contentWidth, effectiveZoomMultiplier]);

  const setTimelineScroll = (requestedLeft: number, requestedTop?: number) => {
    const viewport = viewportRef.current;
    if (viewport === null) return;
    const trackHead = Number.parseFloat(getComputedStyle(viewport).getPropertyValue('--w-track-head')) || 0;
    const maximumLeft = Math.max(0, trackHead + contentWidth - viewport.clientWidth);
    const nextLeft = Math.min(maximumLeft, Math.max(0, requestedLeft));
    viewport.scrollLeft = nextLeft;
    timelineScrollLeftRef.current = nextLeft;
    setScrollLeft(nextLeft);
    if (requestedTop !== undefined) {
      viewport.scrollTop = Math.min(
        Math.max(0, viewport.scrollHeight - viewport.clientHeight),
        Math.max(0, requestedTop),
      );
    }
  };

  const changeZoomMultiplier = (requested: number, requestedAnchorPx?: number, focusTimeSeconds?: number) => {
    const nextMultiplier = Math.min(maximumZoomMultiplier, Math.max(1, requested));
    const unchanged = Math.abs(nextMultiplier - effectiveZoomMultiplier) <= 1e-6;
    if (unchanged && focusTimeSeconds === undefined) return;
    const viewport = viewportRef.current;
    if (viewport !== null) {
      const trackHead = Number.parseFloat(getComputedStyle(viewport).getPropertyValue('--w-track-head')) || 0;
      const contentViewportWidth = Math.max(1, viewport.clientWidth - trackHead);
      const visiblePlayheadTime = rollingPreviewTime ?? slidePreviewTime ?? playheadSeconds;
      const playheadViewportPx = timeToPx(scale, visiblePlayheadTime) - viewport.scrollLeft;
      const anchorPx = requestedAnchorPx === undefined
        ? playheadViewportPx >= 0 && playheadViewportPx <= contentViewportWidth
          ? playheadViewportPx
          : contentViewportWidth / 2
        : Math.min(contentViewportWidth, Math.max(0, requestedAnchorPx));
      const nextScale = createFittedTimeScale(viewportWidth, document.duration_seconds, nextMultiplier);
      const nextContentWidth = Math.max(viewportWidth, timeToPx(nextScale, displayedDuration));
      const maximumScroll = Math.max(0, trackHead + nextContentWidth - viewport.clientWidth);
      const nextScroll = Math.min(maximumScroll, focusTimeSeconds === undefined
        ? zoomAtAnchor({ from: scale, to: nextScale, scrollPx: viewport.scrollLeft, anchorPx })
        : Math.max(0, timeToPx(nextScale, focusTimeSeconds) - anchorPx));
      if (unchanged) setTimelineScroll(nextScroll);
      else pendingZoomScrollRef.current = nextScroll;
    }
    setZoomMultiplier(nextMultiplier);
  };

  const zoomToSelection = () => {
    if (selectedClips.length === 0) return;
    const start = Math.min(...selectedClips.map((clip) => clip.placement.start));
    const end = Math.max(...selectedClips.map((clip) => clip.placement.start + clip.placement.duration));
    const selectionScale = createFittedTimeScale(viewportWidth, (end - start) * 1.25);
    changeZoomMultiplier(selectionScale.zoom / fitZoom, viewportWidth / 2, (start + end) / 2);
  };

  const scrollTimelinePage = (direction: -1 | 1) => {
    const viewport = viewportRef.current;
    if (viewport === null) return;
    const trackHead = Number.parseFloat(getComputedStyle(viewport).getPropertyValue('--w-track-head')) || 0;
    setTimelineScroll(viewport.scrollLeft + direction * Math.max(1, viewport.clientWidth - trackHead));
  };

  const handleTimelineWheel = (event: WheelEvent) => {
    const viewport = viewportRef.current;
    if (viewport === null) return;
    const unit = event.deltaMode === WheelEvent.DOM_DELTA_LINE
      ? 16
      : event.deltaMode === WheelEvent.DOM_DELTA_PAGE
        ? Math.max(1, viewport.clientHeight)
        : 1;
    const deltaX = event.deltaX * unit;
    const deltaY = event.deltaY * unit;
    const primaryDelta = Math.abs(deltaY) >= Math.abs(deltaX) ? deltaY : deltaX;
    if (event.target instanceof Element && event.target.closest('[data-timeline-zoom-navigator]')) {
      event.preventDefault();
      changeZoomMultiplier(effectiveZoomMultiplier * (2 ** (-primaryDelta / 480)));
      return;
    }
    if (event.altKey || event.ctrlKey || event.metaKey) {
      event.preventDefault();
      const bounds = viewport.getBoundingClientRect();
      const trackHead = Number.parseFloat(getComputedStyle(viewport).getPropertyValue('--w-track-head')) || 0;
      const anchorPx = event.clientX - bounds.left - trackHead;
      changeZoomMultiplier(effectiveZoomMultiplier * (2 ** (-primaryDelta / 480)), anchorPx);
      return;
    }
    event.preventDefault();
    if (!event.shiftKey && Math.abs(deltaY) > Math.abs(deltaX) && viewport.scrollHeight > viewport.clientHeight) {
      setTimelineScroll(viewport.scrollLeft, viewport.scrollTop + primaryDelta);
      return;
    }
    const horizontalDelta = Math.abs(deltaX) > Math.abs(deltaY) ? deltaX : deltaY;
    setTimelineScroll(viewport.scrollLeft + horizontalDelta);
  };

  // oxlint-disable-next-line react/refs -- latest-value ref for handlers and effects; render does not read it
  timelineWheelHandlerRef.current = handleTimelineWheel;
  useEffect(() => {
    const panel = timelinePanelRef.current;
    if (panel === null) return;
    const handleWheel = (event: WheelEvent) => timelineWheelHandlerRef.current(event);
    panel.addEventListener('wheel', handleWheel, { passive: false });
    return () => panel.removeEventListener('wheel', handleWheel);
  }, []);

  const previousPlayheadSecondsRef = useRef(playheadSeconds);
  useLayoutEffect(() => {
    const playheadMoved = Math.abs(previousPlayheadSecondsRef.current - playheadSeconds) > 1e-6;
    previousPlayheadSecondsRef.current = playheadSeconds;
    if (!transportPlaying && !playheadMoved) return;
    const viewport = viewportRef.current;
    if (viewport === null) return;
    const trackHead = Number.parseFloat(getComputedStyle(viewport).getPropertyValue('--w-track-head')) || 0;
    const contentViewportWidth = Math.max(1, viewport.clientWidth - trackHead);
    const playheadPx = timeToPx(scale, playheadSeconds);
    const next = transportPlaying && smoothScrollEnabled
      ? playheadPx - contentViewportWidth / 2
      : timelineFollowScroll({
          scrollPx: viewport.scrollLeft,
          playheadPx,
          viewportPx: contentViewportWidth,
          mode: transportPlaying ? 'page' : 'reveal',
        });
    if (Math.abs(next - viewport.scrollLeft) <= 0.01) return;
    setTimelineScroll(next);
  // oxlint-disable-next-line react-hooks/exhaustive-deps -- follows the playhead on its own inputs; `setTimelineScroll` is recreated every render
  }, [contentWidth, playheadSeconds, scale, smoothScrollEnabled, transportPlaying]);

  useEffect(() => () => {
    if (seekFrameRef.current !== null) cancelAnimationFrame(seekFrameRef.current);
    if (dragScrollFrameRef.current !== null) cancelAnimationFrame(dragScrollFrameRef.current);
  }, []);

  const timeAtClientX = (clientX: number) => {
    if (!Number.isFinite(clientX)) return null;
    const viewport = viewportRef.current;
    if (viewport === null) return null;
    const bounds = viewport.getBoundingClientRect();
    const trackHead = Number.parseFloat(getComputedStyle(viewport).getPropertyValue('--w-track-head')) || 0;
    const contentX = clientX - bounds.left - trackHead + viewport.scrollLeft;
    if (contentX < 0) return null;
    return Math.min(
      document.duration_seconds,
      snapTimeToFrame(pxToTime(scale, contentX), document.fps),
    );
  };

  const pointerTime = (event: ReactPointerEvent<HTMLElement>) => {
    const time = timeAtClientX(event.clientX);
    if (time === null || !event.shiftKey) return time;
    return resolveTimelineSnap(
      time,
      [0],
      playheadSnapTimes,
      10 / scale.pixelsPerSecond,
    ).anchorTime;
  };

  const seekFromPointer = (event: ReactPointerEvent<HTMLElement>) => {
    const time = pointerTime(event);
    if (time !== null) onSeek(time);
  };

  const queueSeekFromPointer = (event: ReactPointerEvent<HTMLElement>) => {
    const time = pointerTime(event);
    if (time === null) return;
    queuedSeekRef.current = time;
    if (seekFrameRef.current !== null) return;
    seekFrameRef.current = requestAnimationFrame(() => {
      seekFrameRef.current = null;
      const queued = queuedSeekRef.current;
      queuedSeekRef.current = null;
      if (queued !== null) onSeek(queued);
    });
  };

  const cancelQueuedSeek = () => {
    queuedSeekRef.current = null;
    if (seekFrameRef.current !== null) {
      cancelAnimationFrame(seekFrameRef.current);
      seekFrameRef.current = null;
    }
  };

  const updateDragAutoScroll = (clientX: number | null, onScroll?: (scrollLeft: number) => void) => {
    dragPointerXRef.current = clientX;
    if (clientX === null) dragScrollUpdateRef.current = null;
    else if (onScroll !== undefined) dragScrollUpdateRef.current = onScroll;
    if (clientX === null) {
      if (dragScrollFrameRef.current !== null) cancelAnimationFrame(dragScrollFrameRef.current);
      dragScrollFrameRef.current = null;
      return;
    }
    if (dragScrollFrameRef.current !== null) return;
    const tick = () => {
      const pointerX = dragPointerXRef.current;
      const viewport = viewportRef.current;
      if (pointerX === null || viewport === null) {
        dragScrollFrameRef.current = null;
        return;
      }
      const bounds = viewport.getBoundingClientRect();
      const trackHead = Number.parseFloat(getComputedStyle(viewport).getPropertyValue('--w-track-head')) || 0;
      const step = timelineEdgeScrollStep(pointerX, bounds.left + trackHead, bounds.right);
      if (step !== 0) {
        const maximum = Math.max(0, trackHead + contentWidth - viewport.clientWidth);
        const next = Math.min(maximum, Math.max(0, viewport.scrollLeft + step));
        if (Math.abs(next - viewport.scrollLeft) > 0.01) {
          viewport.scrollLeft = next;
          timelineScrollLeftRef.current = next;
          setScrollLeft(next);
          dragScrollUpdateRef.current?.(next);
        }
      }
      dragScrollFrameRef.current = requestAnimationFrame(tick);
    };
    dragScrollFrameRef.current = requestAnimationFrame(tick);
  };

  return {
    viewportRef,
    timelinePanelRef,
    viewportWidth, compactRows,
    scrollLeft,
    setScrollLeft,
    timelineScrollLeftRef,
    maximumZoomMultiplier,
    effectiveZoomMultiplier,
    scale,
    displayedDuration,
    contentWidth,
    thumbnailWindowStartPx,
    thumbnailWindowEndPx,
    ticks,
    setTimelineScroll,
    changeZoomMultiplier,
    zoomToSelection,
    scrollTimelinePage,
    timeAtClientX,
    seekFromPointer,
    scrubHandlers: {
      onPointerDown(event: ReactPointerEvent<HTMLElement>) {
        if (event.button !== 0) return;
        event.preventDefault();
        event.currentTarget.setPointerCapture?.(event.pointerId);
        seekFromPointer(event);
      },
      onPointerMove(event: ReactPointerEvent<HTMLElement>) {
        if (event.currentTarget.hasPointerCapture?.(event.pointerId)) queueSeekFromPointer(event);
      },
      onPointerUp(event: ReactPointerEvent<HTMLElement>) {
        if (!event.currentTarget.hasPointerCapture?.(event.pointerId)) return;
        cancelQueuedSeek();
        seekFromPointer(event);
        event.currentTarget.releasePointerCapture(event.pointerId);
      },
      onPointerCancel: cancelQueuedSeek,
    },
    updateDragAutoScroll,
  };
}
