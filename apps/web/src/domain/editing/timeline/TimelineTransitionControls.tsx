import { t } from '@lingui/core/macro';
import { useEffect, useRef, useState } from 'react';
import type { RefObject } from 'react';

import { cn } from '../../../design/primitives';
import { pxToTime, timeToPx, type TimeScale } from '../../../design/timeline/timeScale';
import type { TimelineClip } from '../../../shared/desktop/dto';
import { setTimelineTransitionDuration, timelineTransition } from '../timelineTransitions';

export function TimelineTransitionControls({ clip, channel, scale, fps, readOnly, selected, selectedEdge, onSelect, onSelectTransition, onInspect, onPreview, onClearPreview, onStopTransport, scrollLeftRef, onDragAutoScroll, onReplace }: {
  readonly clip: TimelineClip;
  readonly channel: 'video' | 'audio';
  readonly scale: TimeScale;
  readonly fps: number;
  readonly readOnly: boolean;
  readonly selected: boolean;
  readonly selectedEdge: 'in' | 'out' | null;
  readonly onSelect: () => void;
  readonly onSelectTransition: (edge: 'in' | 'out') => void;
  readonly onInspect: () => void;
  readonly onPreview: (clip: TimelineClip) => void;
  readonly onClearPreview: () => void;
  readonly onStopTransport: () => void;
  readonly scrollLeftRef: RefObject<number>;
  readonly onDragAutoScroll: (clientX: number | null, onScroll?: (scrollLeft: number) => void) => void;
  readonly onReplace: (clip: TimelineClip) => void;
}) {
  return (
    <>
      {(['in', 'out'] as const).map((edge) => (
        <TimelineTransitionItem
          key={`${channel}:${edge}`}
          clip={clip}
          channel={channel}
          edge={edge}
          scale={scale}
          fps={fps}
          readOnly={readOnly}
          selected={selected}
          transitionSelected={selectedEdge === edge}
          onSelect={onSelect}
          onSelectTransition={() => onSelectTransition(edge)}
          onInspect={onInspect}
          onPreview={onPreview}
          onClearPreview={onClearPreview}
          onStopTransport={onStopTransport}
          scrollLeftRef={scrollLeftRef}
          onDragAutoScroll={onDragAutoScroll}
          onReplace={onReplace}
        />
      ))}
    </>
  );
}

function TimelineTransitionItem({ clip, channel, edge, scale, fps, readOnly, selected, transitionSelected, onSelect, onSelectTransition, onInspect, onPreview, onClearPreview, onStopTransport, scrollLeftRef, onDragAutoScroll, onReplace }: {
  readonly clip: TimelineClip;
  readonly channel: 'video' | 'audio';
  readonly edge: 'in' | 'out';
  readonly scale: TimeScale;
  readonly fps: number;
  readonly readOnly: boolean;
  readonly selected: boolean;
  readonly transitionSelected: boolean;
  readonly onSelect: () => void;
  readonly onSelectTransition: () => void;
  readonly onInspect: () => void;
  readonly onPreview: (clip: TimelineClip) => void;
  readonly onClearPreview: () => void;
  readonly onStopTransport: () => void;
  readonly scrollLeftRef: RefObject<number>;
  readonly onDragAutoScroll: (clientX: number | null, onScroll?: (scrollLeft: number) => void) => void;
  readonly onReplace: (clip: TimelineClip) => void;
}) {
  const persistedTransition = timelineTransition(clip, channel, edge);
  const persistedDuration = persistedTransition?.duration_seconds ?? 0;
  const [visualDuration, setVisualDuration] = useState(persistedDuration);
  const [active, setActive] = useState(false);
  const visualDurationRef = useRef(visualDuration);
  // oxlint-disable-next-line react/refs -- latest-value ref for handlers and effects; render does not read it
  visualDurationRef.current = visualDuration;
  const draftClipRef = useRef(clip);
  const gesture = useRef<{
    readonly pointerId: number;
    readonly clientX: number;
    readonly scrollLeft: number;
    readonly duration: number;
    lastClientX: number;
  } | null>(null);
  useEffect(() => {
    // oxlint-disable-next-line react/set-state-in-effect -- follows the persisted duration after a commit or undo; a drag writes the same state
    setVisualDuration(persistedDuration);
    visualDurationRef.current = persistedDuration;
  }, [persistedDuration]);
  const update = (clientX: number, currentScrollLeft: number) => {
    const current = gesture.current;
    if (current === null) return;
    current.lastClientX = clientX;
    const delta = pxToTime(
      scale,
      clientX - current.clientX + currentScrollLeft - current.scrollLeft,
    ) * (edge === 'in' ? 1 : -1);
    const replacement = setTimelineTransitionDuration(clip, channel, edge, current.duration + delta, fps);
    const duration = timelineTransition(replacement, channel, edge)?.duration_seconds ?? 0;
    draftClipRef.current = replacement;
    visualDurationRef.current = duration;
    setVisualDuration(duration);
    onPreview(replacement);
  };
  const finish = () => {
    const current = gesture.current;
    if (current === null) return;
    gesture.current = null;
    setActive(false);
    onDragAutoScroll(null);
    onClearPreview();
    if (JSON.stringify(draftClipRef.current.transitions) !== JSON.stringify(clip.transitions)) {
      onReplace(draftClipRef.current);
    }
  };
  const visible = persistedTransition !== null || active || (selected && !readOnly);
  if (!visible) return null;
  const width = persistedTransition === null && !active
    ? 10
    : Math.max(7, timeToPx(scale, visualDuration));
  const label = channel === 'video'
    ? edge === 'in' ? t`视频入场转场` : t`视频出场转场`
    : edge === 'in' ? t`音频入场转场` : t`音频出场转场`;
  // oxlint-disable-next-line react/refs -- the draft of the gesture in flight; update() re-renders each step
  const kind = timelineTransition(active ? draftClipRef.current : clip, channel, edge)?.kind ?? null;
  return (
    <span
      role="slider"
      tabIndex={readOnly ? -1 : 0}
      aria-label={`${label} ${clip.name}`}
      aria-disabled={readOnly}
      aria-valuemin={0}
      aria-valuemax={5}
      aria-valuenow={visualDuration}
      aria-valuetext={kind === null ? t`未应用` : `${kind} ${visualDuration.toFixed(3)}s`}
      data-timeline-transition={`${channel}:${edge}`}
      data-transition-duration={visualDuration}
      className={cn(
        'absolute top-0 z-40 touch-none overflow-hidden border border-accent-500 bg-accent-100/85 text-xs text-accent-700 outline-none focus-visible:ring-2 focus-visible:ring-accent-600',
        kind === null && !active ? 'h-2.5 opacity-0 group-hover/timeline-clip:opacity-100 focus-visible:opacity-100' : channel === 'video' ? 'h-6' : 'h-4',
        edge === 'in' ? 'left-0 rounded-r-sm' : 'right-0 rounded-l-sm',
        kind === null && 'rounded-sm bg-accent-200',
        !selected && !active && 'opacity-75',
        transitionSelected && 'ring-2 ring-inset ring-accent-700',
        readOnly ? 'pointer-events-none' : 'cursor-ew-resize',
      )}
      style={{
        width,
        ...(kind === null ? {} : {
          backgroundImage: 'repeating-linear-gradient(135deg, transparent 0 5px, color-mix(in srgb, var(--color-accent-500) 20%, transparent) 5px 7px)',
        }),
      }}
      onFocus={() => {
        onSelect();
        onSelectTransition();
      }}
      onClick={(event) => {
        event.preventDefault();
        event.stopPropagation();
        onSelect();
        onSelectTransition();
      }}
      onDoubleClick={(event) => {
        event.preventDefault();
        event.stopPropagation();
        onInspect();
      }}
      onPointerDown={(event) => {
        if (readOnly || event.button !== 0) return;
        event.preventDefault();
        event.stopPropagation();
        onSelect();
        onSelectTransition();
        onStopTransport();
        event.currentTarget.setPointerCapture?.(event.pointerId);
        gesture.current = {
          pointerId: event.pointerId,
          clientX: event.clientX,
          scrollLeft: scrollLeftRef.current ?? 0,
          duration: persistedDuration,
          lastClientX: event.clientX,
        };
        draftClipRef.current = clip;
        setActive(true);
        onDragAutoScroll(event.clientX, (nextScrollLeft) => {
          const current = gesture.current;
          if (current !== null) update(current.lastClientX, nextScrollLeft);
        });
      }}
      onPointerMove={(event) => {
        if (gesture.current?.pointerId !== event.pointerId) return;
        event.preventDefault();
        event.stopPropagation();
        onDragAutoScroll(event.clientX);
        update(event.clientX, scrollLeftRef.current ?? 0);
      }}
      onPointerUp={(event) => {
        if (gesture.current?.pointerId !== event.pointerId) return;
        event.preventDefault();
        event.stopPropagation();
        finish();
        event.currentTarget.releasePointerCapture?.(event.pointerId);
      }}
      onPointerCancel={() => {
        gesture.current = null;
        setActive(false);
        draftClipRef.current = clip;
        visualDurationRef.current = persistedDuration;
        setVisualDuration(persistedDuration);
        onDragAutoScroll(null);
        onClearPreview();
      }}
      onKeyDown={(event) => {
        if (readOnly) return;
        if (event.key === 'Enter') {
          event.preventDefault();
          event.stopPropagation();
          onInspect();
          return;
        }
        if (event.key === 'Delete' || event.key === 'Backspace') {
          if (persistedTransition === null) return;
          event.preventDefault();
          event.stopPropagation();
          onReplace(setTimelineTransitionDuration(clip, channel, edge, 0, fps));
          return;
        }
        if (event.key !== 'ArrowLeft' && event.key !== 'ArrowRight') return;
        event.preventDefault();
        event.stopPropagation();
        const direction = event.key === 'ArrowRight' ? 1 : -1;
        const step = event.shiftKey ? 0.25 : 1 / fps;
        const requested = visualDuration + direction * step;
        const replacement = setTimelineTransitionDuration(
          clip,
          channel,
          edge,
          direction > 0 && visualDuration < 0.05 ? 0.05 : requested,
          fps,
        );
        onReplace(replacement);
      }}
    >
      {kind === null || width < 72 ? null : (
        <span className="pointer-events-none block overflow-hidden text-ellipsis whitespace-nowrap px-1 leading-[22px]">
          {kind} · {visualDuration.toFixed(2)}s
        </span>
      )}
      {active ? <span className="pointer-events-none absolute inset-x-0 grid h-full place-items-center bg-media/80 font-mono text-xs text-on-media">{visualDuration.toFixed(2)}s</span> : null}
    </span>
  );
}
