import { t } from '@lingui/core/macro';
import { useEffect, useRef, type PointerEventHandler } from 'react';

import { cn } from '../../../design/primitives';
import {
  formatMillisecondTimecode,
  pxToTime,
  timeToPx,
  type rulerTicks,
  type TimeScale,
} from '../../../design/timeline/timeScale';
import { formatTimelinePosition, type TimelineTimeDisplayMode } from '../../../design/timeline/timelineTimecode';
import type { ProjectRenderPreviewSegment } from '../renderPreview';
import { TimelineTimecodeControl } from './TimelineTimecodeControl';
import { TimelineZoomNavigator } from './TimelineZoomNavigator';

interface TimelineScrubHandlers {
  readonly onPointerDown: PointerEventHandler<HTMLElement>;
  readonly onPointerMove: PointerEventHandler<HTMLElement>;
  readonly onPointerUp: PointerEventHandler<HTMLElement>;
  readonly onPointerCancel: PointerEventHandler<HTMLElement>;
}

export interface VisibleRulerLabel {
  readonly text: string;
  readonly alignRight: boolean;
}

/**
 * Resolves which major tick labels fit cleanly without colliding with a
 * preceding label (notably when a right-edge tick label would shift left onto
 * the previous major tick such as `00:05.500` vs `00:06.000`).
 */
export function visibleRulerMajorLabels(
  ticks: ReturnType<typeof rulerTicks>,
  contentWidth: number,
  scrollLeft: number,
  timeDisplayMode: TimelineTimeDisplayMode,
  fps: number,
): ReadonlyMap<number, VisibleRulerLabel> {
  const labels = new Map<number, VisibleRulerLabel>();
  let lastRightEdge = -Infinity;
  for (const tick of ticks) {
    if (!tick.major || tick.px < scrollLeft) continue;
    const text = timeDisplayMode === 'frames'
      ? formatTimelinePosition(tick.time, fps, timeDisplayMode)
      : (tick.label ?? '');
    if (text === '') continue;
    // 12px mono (~7.5px/char) + 8px horizontal padding + 4px minimum gutter.
    const estimatedWidth = Math.ceil(text.length * 7.5) + 12;
    if (tick.px + estimatedWidth <= contentWidth) {
      if (tick.px < lastRightEdge) continue;
      labels.set(tick.time, { text, alignRight: false });
      lastRightEdge = tick.px + estimatedWidth;
      continue;
    }
    const shiftedLeft = Math.max(scrollLeft, contentWidth - estimatedWidth);
    if (shiftedLeft < lastRightEdge) continue;
    labels.set(tick.time, { text, alignRight: true });
    lastRightEdge = contentWidth;
  }
  return labels;
}

export function TimelineRulerBar({
  seconds,
  durationSeconds,
  fps,
  timeDisplayMode,
  onTimeDisplayModeChange,
  onSeek,
  contentWidth,
  scrollLeft,
  ticks,
  renderPreviewSegments,
  scale,
  scrubHandlers,
}: {
  readonly seconds: number;
  readonly durationSeconds: number;
  readonly fps: number;
  readonly timeDisplayMode: TimelineTimeDisplayMode;
  readonly onTimeDisplayModeChange: (mode: TimelineTimeDisplayMode) => void;
  readonly onSeek: (seconds: number) => void;
  readonly contentWidth: number;
  readonly scrollLeft: number;
  readonly ticks: ReturnType<typeof rulerTicks>;
  readonly renderPreviewSegments: readonly ProjectRenderPreviewSegment[];
  readonly scale: TimeScale;
  readonly scrubHandlers: TimelineScrubHandlers;
}) {
  const majorLabels = visibleRulerMajorLabels(ticks, contentWidth, scrollLeft, timeDisplayMode, fps);
  return (
    <div className="grid h-7 flex-none items-center grid-cols-[var(--w-track-head)_minmax(0,1fr)] border-b border-divider font-mono text-xs text-neutral-500">
      <div className="min-w-0 px-1">
        <TimelineTimecodeControl
          seconds={seconds}
          durationSeconds={durationSeconds}
          fps={fps}
          mode={timeDisplayMode}
          onModeChange={onTimeDisplayModeChange}
          onSeek={onSeek}
        />
      </div>
      <div
        role="group"
        aria-label={t`时间轴标尺`}
        className="relative h-full min-w-0 touch-none select-none cursor-col-resize overflow-hidden"
        {...scrubHandlers}
      >
        <div className="relative h-full" style={{ width: contentWidth, transform: `translateX(${-scrollLeft}px)` }}>
          {ticks.map((tick) => {
            const label = majorLabels.get(tick.time);
            return (
              <span
                key={tick.time}
                className={cn('pointer-events-none absolute bottom-0 border-l', tick.major ? 'h-3 border-neutral-400' : 'h-1.5 border-divider')}
                style={{ left: tick.px }}
              >
                {label !== undefined && (
                  <span
                    className="absolute left-0 bottom-2 whitespace-nowrap px-1 leading-4 tabular-nums"
                    style={label.alignRight
                      ? { transform: `translateX(min(0px, calc(${contentWidth - tick.px}px - 100%)))` }
                      : undefined}
                  >{label.text}</span>
                )}
              </span>
            );
          })}
          {renderPreviewSegments.map((segment) => (
            <span
              key={segment.id}
              className={cn(
                'pointer-events-none absolute bottom-0 h-1 min-w-px',
                segment.state === 'ready' && 'bg-ok',
                segment.state === 'rendering' && 'bg-warn',
                (segment.state === 'stale' || segment.state === 'failed') && 'bg-fail',
              )}
              style={{
                left: timeToPx(scale, segment.start),
                width: Math.max(1, timeToPx(scale, segment.end - segment.start)),
              }}
              title={`${segment.state} · ${formatMillisecondTimecode(segment.start)}–${formatMillisecondTimecode(segment.end)}`}
              data-render-preview-state={segment.state}
            />
          ))}
        </div>
      </div>
    </div>
  );
}

export function TimelineViewControls({
  effectiveZoomMultiplier,
  maximumZoomMultiplier,
  pixelsPerSecond,
  fps,
  viewportWidth,
  contentWidth,
  scrollLeft,
  onZoom,
  onScroll,
}: {
  readonly effectiveZoomMultiplier: number;
  readonly maximumZoomMultiplier: number;
  readonly pixelsPerSecond: number;
  readonly fps: number;
  readonly viewportWidth: number;
  readonly contentWidth: number;
  readonly scrollLeft: number;
  readonly onZoom: (multiplier: number, anchorPx?: number) => void;
  readonly onScroll: (scrollLeft: number) => void;
}) {
  /* Zoom and visible-range navigation live at the right end of the one timeline
     toolbar; the compact status readout sits just before them, so there is no footer. */
  return (
    <span data-timeline-view-controls className="flex flex-none items-center gap-1 pl-2">
      <TimelineZoomNavigator
        multiplier={effectiveZoomMultiplier}
        maximumMultiplier={maximumZoomMultiplier}
        pixelsPerSecond={pixelsPerSecond}
        pixelsPerFrame={pixelsPerSecond / fps}
        viewportWidth={viewportWidth}
        contentWidth={contentWidth}
        scrollLeft={scrollLeft}
        compact
        onZoom={onZoom}
        onScroll={onScroll}
      />
    </span>
  );
}

export function TimelinePlayheadOverlay({
  durationSeconds,
  fps,
  playheadSeconds,
  visiblePlayheadSeconds,
  timeDisplayMode,
  playheadViewportPx,
  snapGuideTime,
  rangeStart,
  rangeEnd,
  agentCursorTimeSeconds = null,
  agentCursorLabel = null,
  scale,
  scrollLeft,
  onSeek,
  scrubHandlers,
  onNavigateEditPoint,
}: {
  readonly durationSeconds: number;
  readonly fps: number;
  readonly playheadSeconds: number;
  readonly visiblePlayheadSeconds: number;
  readonly timeDisplayMode: TimelineTimeDisplayMode;
  readonly playheadViewportPx: number;
  readonly snapGuideTime: number | null;
  readonly rangeStart: number | null;
  readonly rangeEnd: number | null;
  readonly agentCursorTimeSeconds?: number | null | undefined;
  readonly agentCursorLabel?: string | null | undefined;
  readonly scale: TimeScale;
  readonly scrollLeft: number;
  readonly onSeek: (seconds: number) => void;
  readonly scrubHandlers: TimelineScrubHandlers;
  readonly onNavigateEditPoint: (direction: -1 | 1, allTracks: boolean) => void;
}) {
  const guide = useRef<HTMLDivElement>(null);
  // A cursor probe must not seek the transport or render the media pool on every move.
  useEffect(() => {
    const line = guide.current;
    const overlay = line?.parentElement;
    const panel = overlay?.parentElement;
    if (!line || !overlay || !panel) return;
    function hide() {
      if (line) line.hidden = true;
    }
    const move = (event: PointerEvent) => {
      if (event.buttons || event.pointerType === 'touch') return hide();
      const rect = overlay.getBoundingClientRect();
      if (event.clientY < rect.top || event.clientX < rect.left || event.clientX > rect.right) return hide();
      const marker = event.target instanceof Element ? event.target.closest<HTMLElement>('[data-combat-event]') : null;
      const seconds = marker
        ? Number(marker.dataset.eventTime)
        : Math.round(pxToTime(scale, event.clientX - rect.left + scrollLeft) * fps) / fps;
      if (seconds < 0 || seconds > durationSeconds) return hide();
      const x = timeToPx(scale, seconds) - scrollLeft;
      line.hidden = false;
      line.style.transform = `translateX(${x}px)`;
      const badge = line.firstElementChild as HTMLElement;
      badge.style.transform = x > rect.width / 2 ? 'translateX(-100%)' : '';
      badge.textContent = marker ? `${formatMillisecondTimecode(seconds)} · Tick ${marker.dataset.eventTick}`
        : formatTimelinePosition(seconds, fps, timeDisplayMode);
    };
    panel.addEventListener('pointermove', move);
    panel.addEventListener('pointerdown', hide);
    panel.addEventListener('pointerleave', hide);
    return () => {
      hide();
      panel.removeEventListener('pointermove', move);
      panel.removeEventListener('pointerdown', hide);
      panel.removeEventListener('pointerleave', hide);
    };
  }, [durationSeconds, fps, scale, scrollLeft, timeDisplayMode]);
  return (
    /* Everything drawn across the track content — playhead, snap guide, In/Out range —
        lives in one clipped overlay so a position scrolled past the left edge is cut
        off at the track head instead of being painted over it. */
    <div className="pointer-events-none absolute bottom-0 left-[var(--w-track-head)] right-0 top-[var(--h-timeline-toolbar)] z-20 overflow-hidden">
      <div ref={guide} hidden aria-hidden="true" data-timeline-cursor className="absolute inset-y-0 z-30 border-l border-dashed border-accent-600/65">
        <span className="absolute top-0.5 whitespace-nowrap rounded-sm bg-media px-1.5 py-0.5 font-mono text-xs text-on-media" />
      </div>
      <div
        data-timeline-playhead
        className="absolute inset-y-0 z-20 w-px bg-accent-600"
        style={{ left: playheadViewportPx }}
      >
        <span className="absolute -left-1 top-0.5 size-2 rotate-45 rounded-sm border border-accent-700 bg-bg shadow-sm" aria-hidden="true" />
        <button
          type="button"
          role="slider"
          aria-label={t`时间轴播放头`}
          aria-valuemin={0}
          aria-valuemax={durationSeconds}
          aria-valuenow={visiblePlayheadSeconds}
          aria-valuetext={formatMillisecondTimecode(visiblePlayheadSeconds)}
          className="pointer-events-auto absolute -left-2 top-0 h-7 w-4 touch-none select-none cursor-col-resize bg-transparent outline-none focus-visible:ring-2 focus-visible:ring-accent-500"
          {...scrubHandlers}
          onKeyDown={(event) => {
            if (event.key === 'ArrowUp' || event.key === 'ArrowDown') {
              event.preventDefault();
              onNavigateEditPoint(event.key === 'ArrowDown' ? 1 : -1, event.shiftKey);
              return;
            }
            if (event.key !== 'ArrowLeft' && event.key !== 'ArrowRight') return;
            event.preventDefault();
            const direction = event.key === 'ArrowRight' ? 1 : -1;
            const step = (event.shiftKey ? 5 : 1) / fps;
            onSeek(Math.min(durationSeconds, Math.max(0, playheadSeconds + direction * step)));
          }}
        />
      </div>
      {snapGuideTime === null ? null : (
        <span
          className="absolute inset-y-0 z-30 w-0.5 bg-accent-400/80"
          style={{ left: timeToPx(scale, snapGuideTime) - scrollLeft }}
          aria-label={t`吸附到 ${formatMillisecondTimecode(snapGuideTime)}`}
        />
      )}
      {rangeStart === null || rangeEnd === null || rangeEnd <= rangeStart ? null : (
        <span
          className="absolute inset-y-0 z-10 border-x border-accent-400 bg-accent-100/35"
          style={{
            left: timeToPx(scale, rangeStart) - scrollLeft,
            width: timeToPx(scale, rangeEnd - rangeStart),
          }}
          aria-label={t`入出点范围 ${formatMillisecondTimecode(rangeStart)} 到 ${formatMillisecondTimecode(rangeEnd)}`}
        />
      )}
      {agentCursorTimeSeconds === null ? null : (
        <div
          data-agent-cursor
          className="absolute inset-y-0 z-25 border-l-2 border-dashed border-accent-500"
          style={{ left: timeToPx(scale, agentCursorTimeSeconds) - scrollLeft }}
        >
          <span className="absolute left-1 top-1 max-w-44 truncate rounded-sm border border-accent-300 bg-accent-100 px-1.5 py-0.5 text-xs font-medium text-accent-700 shadow-sm">
            {agentCursorLabel ?? 'Agent'}
          </span>
        </div>
      )}
    </div>
  );
}
