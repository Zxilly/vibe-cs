import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { ZoomIn } from 'lucide-react';
import type { PointerEvent as ReactPointerEvent } from 'react';

import { Button, cn } from '../../../design/primitives';
import {
  formatMillisecondTimecode,
  timeToPx,
  type rulerTicks,
  type TimeScale,
} from '../../../design/timeline/timeScale';
import type { TimelineTimeDisplayMode } from '../../../design/timeline/timelineTimecode';
import type { TimelineClip } from '../../../shared/desktop/dto';
import type { ProjectRenderPreviewSegment } from '../renderPreview';
import { hasTimelineDelta, type TimelineClipChange } from '../timelineChangeProjection';
import { TimelineTimecodeControl } from './TimelineTimecodeControl';
import { TimelineZoomNavigator } from './TimelineZoomNavigator';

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
  onSeekFromPointer,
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
  readonly onSeekFromPointer: (event: ReactPointerEvent<HTMLElement>) => void;
}) {
  return (
    <div className="grid h-8 flex-none grid-cols-[var(--w-track-head)_minmax(0,1fr)] border-b border-divider font-mono text-xs text-neutral-500">
      <div className="min-w-0 pl-10">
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
        className="relative min-w-0 cursor-col-resize overflow-hidden"
        onPointerDown={(event) => {
          if (event.button === 0 && !(event.target instanceof Element && event.target.closest('button'))) {
            event.preventDefault();
            onSeekFromPointer(event);
          }
        }}
      >
        <div className="relative h-full" style={{ width: contentWidth, transform: `translateX(${-scrollLeft}px)` }}>
          {ticks.filter((tick) => tick.major).map((tick) => (
            <span key={tick.time} className="absolute inset-y-0" style={{ left: tick.px }}>
              <span className="absolute inset-y-0 border-l border-divider" aria-hidden="true" />
              <span
                className="absolute bottom-0 left-0 whitespace-nowrap px-1 pb-0.5"
                style={{ transform: `translateX(clamp(${-tick.px}px, -50%, calc(${contentWidth - tick.px}px - 100%)))` }}
              >{tick.label}</span>
            </span>
          ))}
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

export function TimelineFooter({
  selectedClip,
  selectedClips,
  displayedDuration,
  recordedCount,
  plannedCount,
  ratePreviewDuration,
  selectedChange,
  previousDuration,
  currentDuration,
  effectiveZoomMultiplier,
  maximumZoomMultiplier,
  pixelsPerSecond,
  fps,
  viewportWidth,
  contentWidth,
  scrollLeft,
  onInspectClip,
  onZoomToSelection,
  onZoom,
  onScroll,
}: {
  readonly selectedClip: TimelineClip | null;
  readonly selectedClips: readonly TimelineClip[];
  readonly displayedDuration: number;
  readonly recordedCount: number;
  readonly plannedCount: number;
  readonly ratePreviewDuration: number | null;
  readonly selectedChange: TimelineClipChange | null;
  readonly previousDuration: number | null;
  readonly currentDuration: number;
  readonly effectiveZoomMultiplier: number;
  readonly maximumZoomMultiplier: number;
  readonly pixelsPerSecond: number;
  readonly fps: number;
  readonly viewportWidth: number;
  readonly contentWidth: number;
  readonly scrollLeft: number;
  readonly onInspectClip: (clipId: string) => void;
  readonly onZoomToSelection: () => void;
  readonly onZoom: (multiplier: number, anchorPx?: number) => void;
  readonly onScroll: (scrollLeft: number) => void;
}) {
  return (
    <footer className="flex h-10 flex-none items-center gap-2 overflow-x-auto whitespace-nowrap border-t border-divider bg-surface-chrome px-2 text-xs text-neutral-600">
      {selectedClip === null ? (
        <>
          <span><Trans>序列时长：</Trans><strong className="font-mono font-medium text-text">{formatMillisecondTimecode(displayedDuration)}</strong></span>
          <span className="flex items-center gap-1.5"><span className="size-2 bg-accent-400" /><Trans>已录制 {recordedCount}</Trans></span>
          {plannedCount === 0 ? null : <span className="flex items-center gap-1.5"><span className="size-2 bg-neutral-200" /><Trans>未录制 {plannedCount}</Trans></span>}
        </>
      ) : (
        <div className="flex min-w-0 flex-1 items-center gap-2" role="status" aria-label={t`所选片段信息`}>
          <div className="flex min-w-0 flex-1 items-center gap-2">
            <strong className="truncate font-medium text-text" title={selectedClip.name}>{selectedClip.name}</strong>
            {selectedClips.length > 1 ? <span className="flex-none"><Trans>已选 {selectedClips.length} 个</Trans></span> : null}
            {ratePreviewDuration === null ? null : <span className="flex-none"><Trans>序列时长：</Trans><span className="font-mono">{formatMillisecondTimecode(displayedDuration)}</span></span>}
            {selectedChange !== null && previousDuration !== null && previousDuration > 0 && hasTimelineDelta(currentDuration - previousDuration) ? (
              <span className="flex-none text-neutral-500"><span className="font-mono">{formatMillisecondTimecode(displayedDuration)}</span> · <Trans>原序列</Trans> <span className="font-mono">{formatMillisecondTimecode(previousDuration)}</span></span>
            ) : null}
          </div>
          <Button variant="ghost" size="sm" className="flex-none rounded-sm px-2 text-xs text-neutral-600" aria-label={t`查看片段详情 ${selectedClip.name}`} onClick={() => onInspectClip(selectedClip.id)}><Trans>片段详情</Trans></Button>
          <Button
            variant="secondary"
            size="sm"
            className="flex-none gap-1 rounded-sm border-divider px-2 text-xs"
            aria-label={t`缩放至所选片段`}
            onClick={onZoomToSelection}
          >
            <ZoomIn className="size-3.5" aria-hidden="true" />
            <Trans>缩放所选</Trans>
          </Button>
        </div>
      )}
      <TimelineZoomNavigator
        multiplier={effectiveZoomMultiplier}
        maximumMultiplier={maximumZoomMultiplier}
        pixelsPerSecond={pixelsPerSecond}
        pixelsPerFrame={pixelsPerSecond / fps}
        viewportWidth={viewportWidth}
        contentWidth={contentWidth}
        scrollLeft={scrollLeft}
        compact={selectedClip !== null}
        onZoom={onZoom}
        onScroll={onScroll}
      />
    </footer>
  );
}

export function TimelinePlayheadOverlay({
  durationSeconds,
  fps,
  playheadSeconds,
  visiblePlayheadSeconds,
  playheadViewportPx,
  snapGuideTime,
  rangeStart,
  rangeEnd,
  scale,
  scrollLeft,
  onSeek,
  onSeekFromPointer,
  onQueueSeekFromPointer,
  onCancelQueuedSeek,
  onNavigateEditPoint,
}: {
  readonly durationSeconds: number;
  readonly fps: number;
  readonly playheadSeconds: number;
  readonly visiblePlayheadSeconds: number;
  readonly playheadViewportPx: number;
  readonly snapGuideTime: number | null;
  readonly rangeStart: number | null;
  readonly rangeEnd: number | null;
  readonly scale: TimeScale;
  readonly scrollLeft: number;
  readonly onSeek: (seconds: number) => void;
  readonly onSeekFromPointer: (event: ReactPointerEvent<HTMLElement>) => void;
  readonly onQueueSeekFromPointer: (event: ReactPointerEvent<HTMLElement>) => void;
  readonly onCancelQueuedSeek: () => void;
  readonly onNavigateEditPoint: (direction: -1 | 1, allTracks: boolean) => void;
}) {
  return (
    /* Everything drawn across the track content — playhead, snap guide, In/Out range —
        lives in one clipped overlay so a position scrolled past the left edge is cut
        off at the track head instead of being painted over it. */
    <div className="pointer-events-none absolute bottom-10 left-[var(--w-track-head)] right-0 top-[var(--h-timeline-toolbar)] z-20 overflow-hidden">
      <div
        className="pointer-events-auto absolute inset-y-0 z-20 w-px bg-accent-600"
        style={{ left: playheadViewportPx }}
      >
        <span className="absolute -left-1 top-0 h-2 w-2 rounded-b-sm bg-accent-600" aria-hidden="true" />
        <button
          type="button"
          role="slider"
          aria-label={t`时间轴播放头`}
          aria-valuemin={0}
          aria-valuemax={durationSeconds}
          aria-valuenow={visiblePlayheadSeconds}
          aria-valuetext={formatMillisecondTimecode(visiblePlayheadSeconds)}
          className="absolute -left-2 top-0 h-full w-4 touch-none select-none cursor-col-resize bg-transparent outline-none focus-visible:ring-2 focus-visible:ring-accent-500"
          onPointerDown={(event) => {
            if (event.button !== 0) return;
            event.preventDefault();
            event.currentTarget.setPointerCapture?.(event.pointerId);
            onSeekFromPointer(event);
          }}
          onPointerMove={(event) => {
            if (event.currentTarget.hasPointerCapture?.(event.pointerId)) {
              event.preventDefault();
              onQueueSeekFromPointer(event);
            }
          }}
          onPointerUp={(event) => {
            event.preventDefault();
            onCancelQueuedSeek();
            onSeekFromPointer(event);
            event.currentTarget.releasePointerCapture?.(event.pointerId);
          }}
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
    </div>
  );
}
