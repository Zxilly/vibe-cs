import { t } from '@lingui/core/macro';
import { useEffect, useRef, useState } from 'react';
import type { RefObject } from 'react';

import { cn } from '../../../design/primitives';
import { formatMillisecondTimecode, pxToTime, timeToPx, type TimeScale } from '../../../design/timeline/timeScale';
import type { TimelineClip } from '../../../shared/desktop/dto';
import { resolveTimelineSnap, rollTimelineEdit } from '../timelineInteraction';
import { formatSignedTimelineDelta } from './helpers';
import type { TimelineSnapPoint } from './types';

export function TimelineRollingHandle({ left, right, scale, fps, readOnly, selected, selectionEnabled, snapPoints, snapThresholdSeconds, scrollLeftRef, onDragAutoScroll, onSnapChange, onBegin, onPreview, onCancel, onCommit, onToggleSelection }: {
  readonly left: TimelineClip;
  readonly right: TimelineClip;
  readonly scale: TimeScale;
  readonly fps: number;
  readonly readOnly: boolean;
  readonly selected: boolean;
  readonly selectionEnabled: boolean;
  readonly snapPoints: readonly TimelineSnapPoint[];
  readonly snapThresholdSeconds: number;
  readonly scrollLeftRef: RefObject<number>;
  readonly onDragAutoScroll: (clientX: number | null, onScroll?: (scrollLeft: number) => void) => void;
  readonly onSnapChange: (time: number | null) => void;
  readonly onBegin: (editTime: number) => void;
  readonly onPreview: (edit: NonNullable<ReturnType<typeof rollTimelineEdit>>) => void;
  readonly onCancel: () => void;
  readonly onCommit: (edit: NonNullable<ReturnType<typeof rollTimelineEdit>>) => void;
  readonly onToggleSelection: () => void;
}) {
  const boundary = left.placement.start + left.placement.duration;
  const [draft, setDraft] = useState<NonNullable<ReturnType<typeof rollTimelineEdit>> | null>(null);
  const draftRef = useRef(draft);
  // oxlint-disable-next-line react/refs -- latest-value ref for handlers and effects; render does not read it
  draftRef.current = draft;
  const gesture = useRef<{
    readonly pointerId: number;
    readonly clientX: number;
    readonly scrollLeft: number;
    lastClientX: number;
    shiftKey: boolean;
    moved: boolean;
  } | null>(null);
  const windowMouseUpRef = useRef<(() => void) | null>(null);
  useEffect(() => () => {
    if (windowMouseUpRef.current !== null) window.removeEventListener('mouseup', windowMouseUpRef.current);
  }, []);
  const update = (active: NonNullable<typeof gesture.current>, clientX: number, scrollLeft: number, shiftKey: boolean) => {
    const delta = pxToTime(scale, clientX - active.clientX + scrollLeft - active.scrollLeft);
    const rawEditTime = boundary + delta;
    const snap = shiftKey
      ? { anchorTime: rawEditTime, snapTime: null }
      : resolveTimelineSnap(
          rawEditTime,
          [0],
          snapPoints
            .filter((point) => point.clipId !== left.id && point.clipId !== right.id)
            .map((point) => point.time),
          snapThresholdSeconds,
        );
    const next = rollTimelineEdit(left, right, snap.anchorTime, fps);
    if (next === null) return;
    onSnapChange(snap.snapTime);
    draftRef.current = next;
    setDraft(next);
    onPreview(next);
    if (Math.abs(clientX - active.clientX + scrollLeft - active.scrollLeft) > 5) active.moved = true;
  };
  const finishCore = () => {
    const active = gesture.current;
    if (active === null) return;
    gesture.current = null;
    if (windowMouseUpRef.current !== null) {
      window.removeEventListener('mouseup', windowMouseUpRef.current);
      windowMouseUpRef.current = null;
    }
    onDragAutoScroll(null);
    onSnapChange(null);
    const result = draftRef.current;
    draftRef.current = null;
    setDraft(null);
    if (active.moved && result !== null) onCommit(result);
    else onCancel();
  };
  const visualEditTime = draft?.editTime ?? boundary;
  return (
    <span
      role="separator"
      tabIndex={readOnly ? -1 : 0}
      aria-label={t`滚动编辑 ${left.name} / ${right.name}`}
      aria-orientation="vertical"
      aria-valuenow={visualEditTime}
      aria-valuetext={formatMillisecondTimecode(visualEditTime)}
      className={cn(
        'absolute inset-y-0 z-[60] w-3 -translate-x-1/2 touch-none select-none outline-none',
        readOnly ? 'cursor-not-allowed' : 'cursor-col-resize focus-visible:ring-2 focus-visible:ring-accent-500',
        selected && 'bg-accent-200/70 ring-2 ring-inset ring-accent-600',
      )}
      style={{ left: timeToPx(scale, visualEditTime) }}
      data-rolling-left-clip-id={left.id}
      data-rolling-right-clip-id={right.id}
      data-rolling-edit-time={visualEditTime}
      aria-current={selected ? 'true' : undefined}
      onPointerDown={(event) => {
        if (readOnly || event.button !== 0) return;
        event.preventDefault();
        event.stopPropagation();
        if (selectionEnabled && (event.ctrlKey || event.metaKey || event.shiftKey)) {
          onToggleSelection();
          return;
        }
        event.currentTarget.setPointerCapture?.(event.pointerId);
        onBegin(boundary);
        const initial = rollTimelineEdit(left, right, boundary, fps);
        draftRef.current = initial;
        setDraft(initial);
        if (initial !== null) onPreview(initial);
        gesture.current = {
          pointerId: event.pointerId,
          clientX: event.clientX,
          scrollLeft: scrollLeftRef.current ?? 0,
          lastClientX: event.clientX,
          shiftKey: event.shiftKey,
          moved: false,
        };
        onDragAutoScroll(event.clientX, (nextScrollLeft) => {
          const active = gesture.current;
          if (active !== null) update(active, active.lastClientX, nextScrollLeft, active.shiftKey);
        });
        const finishFromWindow = () => finishCore();
        windowMouseUpRef.current = finishFromWindow;
        window.addEventListener('mouseup', finishFromWindow, { once: true });
      }}
      onPointerMove={(event) => {
        const active = gesture.current;
        if (active === null || active.pointerId !== event.pointerId) return;
        event.preventDefault();
        active.lastClientX = event.clientX;
        active.shiftKey = event.shiftKey;
        onDragAutoScroll(event.clientX);
        update(active, event.clientX, scrollLeftRef.current ?? 0, event.shiftKey);
      }}
      onPointerUp={(event) => {
        if (gesture.current?.pointerId !== event.pointerId) return;
        event.preventDefault();
        finishCore();
        event.currentTarget.releasePointerCapture?.(event.pointerId);
      }}
      onPointerCancel={() => {
        gesture.current = null;
        if (windowMouseUpRef.current !== null) window.removeEventListener('mouseup', windowMouseUpRef.current);
        windowMouseUpRef.current = null;
        draftRef.current = null;
        setDraft(null);
        onDragAutoScroll(null);
        onSnapChange(null);
        onCancel();
      }}
      onKeyDown={(event) => {
        if (readOnly || (event.key !== 'ArrowLeft' && event.key !== 'ArrowRight')) return;
        event.preventDefault();
        const direction = event.key === 'ArrowRight' ? 1 : -1;
        const next = rollTimelineEdit(left, right, boundary + direction * (event.shiftKey ? 1 : 1 / fps), fps);
        if (next === null || Math.abs(next.delta) <= 1e-9) return;
        onBegin(boundary);
        onPreview(next);
        onCommit(next);
      }}
    >
      <span className="pointer-events-none absolute inset-y-0 left-1/2 w-0.5 -translate-x-1/2 bg-accent-600" />
      <span className="pointer-events-none absolute left-0 top-1/2 h-7 w-1 -translate-y-1/2 rounded-l-sm border border-r-0 border-accent-600 bg-accent-100" />
      <span className="pointer-events-none absolute right-0 top-1/2 h-7 w-1 -translate-y-1/2 rounded-r-sm border border-l-0 border-accent-600 bg-accent-100" />
      {draft === null ? null : (
        <span className="pointer-events-none absolute bottom-full left-1/2 mb-1 -translate-x-1/2 whitespace-nowrap rounded-sm bg-media px-2 py-1 font-mono text-xs text-on-media" aria-label={t`滚动编辑预览 ${formatSignedTimelineDelta(draft.delta)}`}>
          {formatSignedTimelineDelta(draft.delta)} · {formatMillisecondTimecode(draft.left.placement.source_out)} | {formatMillisecondTimecode(draft.right.placement.source_in)}
        </span>
      )}
    </span>
  );
}
