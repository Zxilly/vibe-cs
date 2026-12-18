import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { ZoomIn, ZoomOut } from 'lucide-react';
import { useRef } from 'react';
import type { PointerEvent as ReactPointerEvent } from 'react';

import { Button, cn } from '../../../design/primitives';

export function TimelineZoomNavigator({
  multiplier,
  maximumMultiplier,
  pixelsPerSecond,
  pixelsPerFrame,
  viewportWidth,
  contentWidth,
  scrollLeft,
  compact,
  onZoom,
  onScroll,
}: {
  readonly multiplier: number;
  readonly maximumMultiplier: number;
  readonly pixelsPerSecond: number;
  readonly pixelsPerFrame: number;
  readonly viewportWidth: number;
  readonly contentWidth: number;
  readonly scrollLeft: number;
  readonly compact: boolean;
  readonly onZoom: (multiplier: number, anchorPx?: number) => void;
  readonly onScroll: (scrollLeft: number) => void;
}) {
  const laneRef = useRef<HTMLDivElement>(null);
  const gesture = useRef<{
    readonly pointerId: number;
    readonly mode: 'pan' | 'start' | 'end';
    readonly clientX: number;
    readonly scrollLeft: number;
    readonly multiplier: number;
    readonly thumbWidth: number;
    readonly laneWidth: number;
  } | null>(null);
  const maximumScroll = Math.max(0, contentWidth - viewportWidth);
  const visibleFraction = Math.min(1, viewportWidth / Math.max(1, contentWidth));
  const leftPercent = maximumScroll <= 0 ? 0 : scrollLeft / contentWidth * 100;
  const widthPercent = visibleFraction * 100;
  const beginGesture = (event: ReactPointerEvent, mode: 'pan' | 'start' | 'end') => {
    if (event.button !== 0) return;
    const lane = laneRef.current;
    if (lane === null) return;
    event.preventDefault();
    event.stopPropagation();
    lane.setPointerCapture?.(event.pointerId);
    const laneWidth = Math.max(1, lane.getBoundingClientRect().width);
    gesture.current = {
      pointerId: event.pointerId,
      mode,
      clientX: event.clientX,
      scrollLeft,
      multiplier,
      thumbWidth: Math.max(10, visibleFraction * laneWidth),
      laneWidth,
    };
  };
  const updateGesture = (event: ReactPointerEvent) => {
    const active = gesture.current;
    if (active === null || active.pointerId !== event.pointerId) return;
    event.preventDefault();
    const delta = event.clientX - active.clientX;
    if (active.mode === 'pan') {
      const travel = Math.max(1, active.laneWidth - active.thumbWidth);
      onScroll(active.scrollLeft + delta / travel * maximumScroll);
      return;
    }
    const requestedWidth = Math.min(
      active.laneWidth,
      Math.max(10, active.thumbWidth + (active.mode === 'start' ? -delta : delta)),
    );
    const requestedMultiplier = active.multiplier * active.thumbWidth / requestedWidth;
    onZoom(requestedMultiplier);
  };
  const finishGesture = (event: ReactPointerEvent) => {
    if (gesture.current?.pointerId !== event.pointerId) return;
    gesture.current = null;
    event.currentTarget.releasePointerCapture?.(event.pointerId);
  };

  return (
    <span className={cn('flex items-center text-neutral-600', compact ? 'w-56 flex-none gap-1' : 'min-w-56 max-w-[720px] flex-1 gap-1.5')}>
      <Button
        variant="ghost"
        size="sm"
        icon
        className="rounded-sm text-neutral-500"
        aria-label={t`缩小时间轴`}
        onClick={() => onZoom(multiplier / 1.25)}
      >
        <ZoomOut className="size-3.5" strokeWidth={1.5} aria-hidden="true" />
      </Button>
      <input
        type="range"
        aria-label={t`时间轴缩放`}
        aria-valuetext={t`${pixelsPerSecond.toFixed(1)} 像素/秒，${pixelsPerFrame.toFixed(2)} 像素/帧`}
        min={0}
        max={Math.log2(maximumMultiplier)}
        step="any"
        value={Math.log2(multiplier)}
        className={cn('timeline-zoom', compact ? 'w-10' : 'w-14')}
        data-timeline-pixels-per-second={pixelsPerSecond}
        data-timeline-pixels-per-frame={pixelsPerFrame}
        onChange={(event) => onZoom(2 ** Number(event.currentTarget.value))}
      />
      <Button
        variant="ghost"
        size="sm"
        icon
        className="rounded-sm text-neutral-500"
        aria-label={t`放大时间轴`}
        onClick={() => onZoom(multiplier * 1.25)}
      >
        <ZoomIn className="size-3.5" strokeWidth={1.5} aria-hidden="true" />
      </Button>
      <div
        ref={laneRef}
        data-timeline-zoom-navigator="true"
        role="scrollbar"
        tabIndex={0}
        aria-label={t`时间轴可视范围`}
        aria-orientation="horizontal"
        aria-valuemin={0}
        aria-valuemax={maximumScroll}
        aria-valuenow={Math.min(maximumScroll, scrollLeft)}
        className={cn('relative h-2.5 flex-1 rounded-full border border-divider bg-neutral-100 outline-none focus-visible:ring-2 focus-visible:ring-accent-500', compact ? 'min-w-10' : 'min-w-28')}
        onPointerDown={(event) => {
          if (event.target !== event.currentTarget || event.button !== 0) return;
          const bounds = event.currentTarget.getBoundingClientRect();
          const pointer = event.clientX - bounds.left;
          const thumbBounds = event.currentTarget.firstElementChild?.getBoundingClientRect();
          const thumbStart = (thumbBounds?.left ?? bounds.left) - bounds.left;
          const thumbEnd = (thumbBounds?.right ?? bounds.left) - bounds.left;
          onScroll(scrollLeft + (pointer < thumbStart ? -viewportWidth : pointer > thumbEnd ? viewportWidth : 0));
        }}
        onPointerMove={updateGesture}
        onPointerUp={finishGesture}
        onPointerCancel={finishGesture}
        onDoubleClick={() => onZoom(1)}
        onKeyDown={(event) => {
          if (event.key === 'Home') {
            event.preventDefault();
            onScroll(0);
          } else if (event.key === 'End') {
            event.preventDefault();
            onScroll(maximumScroll);
          } else if (event.key === 'ArrowLeft' || event.key === 'ArrowRight') {
            event.preventDefault();
            onScroll(scrollLeft + (event.key === 'ArrowLeft' ? -1 : 1) * viewportWidth * (event.shiftKey ? 1 : 0.1));
          }
        }}
      >
        <span
          className="absolute inset-y-0 min-w-2.5 cursor-grab rounded-full border border-accent-500 bg-accent-200 active:cursor-grabbing"
          style={{
            left: `min(${leftPercent}%, calc(100% - 10px))`,
            width: `max(${widthPercent}%, 10px)`,
          }}
          onPointerDown={(event) => beginGesture(event, 'pan')}
        >
          <span
            role="separator"
            aria-label={t`调整时间轴可视范围起点`}
            className="absolute inset-y-0 -left-px w-1.5 cursor-ew-resize border-l border-accent-700"
            onPointerDown={(event) => beginGesture(event, 'start')}
          />
          <span
            role="separator"
            aria-label={t`调整时间轴可视范围终点`}
            className="absolute inset-y-0 -right-px w-1.5 cursor-ew-resize border-r border-accent-700"
            onPointerDown={(event) => beginGesture(event, 'end')}
          />
        </span>
      </div>
      <Button variant="ghost" size="sm" className="flex-none rounded-sm px-2 text-xs text-neutral-600 hover:not-disabled:bg-neutral-100 hover:not-disabled:text-text" onClick={() => onZoom(1)}><Trans>适应</Trans></Button>
    </span>
  );
}
