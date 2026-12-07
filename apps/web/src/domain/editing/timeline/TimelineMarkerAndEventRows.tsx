import { t } from '@lingui/core/macro';
import { Bookmark, Star } from 'lucide-react';
import { memo, useEffect, useMemo, useRef, useState } from 'react';

import { cn } from '../../../design/primitives';
import {
  formatMillisecondTimecode,
  pxToTime,
  timeToPx,
  type rulerTicks,
  type TimeScale,
} from '../../../design/timeline/timeScale';
import type { EditorMarker, TimelineClip } from '../../../shared/desktop/dto';
import { resolveTimelineSnap, snapTimeToFrame } from '../timelineInteraction';
import { markerKindLabel, TimelineGrid } from './helpers';
import { TimelineTrackHead } from './TimelineTrackHead';
import type { TimelineSnapPoint } from './types';

export const TimelineMarkerRow = memo(function TimelineMarkerRow({ markers, selectedMarkerId, scale, contentWidth, ticks, durationSeconds, fps, readOnly, snapPoints, snapThresholdSeconds, onSnapChange, onSeek, onSelectMarker, onEditMarker, onMoveMarker }: {
  readonly markers: readonly EditorMarker[];
  readonly selectedMarkerId: string | null;
  readonly scale: TimeScale;
  readonly contentWidth: number;
  readonly ticks: ReturnType<typeof rulerTicks>;
  readonly durationSeconds: number;
  readonly fps: number;
  readonly readOnly: boolean;
  readonly snapPoints: readonly TimelineSnapPoint[];
  readonly snapThresholdSeconds: number;
  readonly onSnapChange: (time: number | null) => void;
  readonly onSeek: (seconds: number) => void;
  readonly onSelectMarker: (marker: EditorMarker) => void;
  readonly onEditMarker: (marker: EditorMarker) => void;
  readonly onMoveMarker: (markerId: string, time: number) => void;
}) {
  const ordered = useMemo(
    () => markers.toSorted((left, right) => left.time - right.time),
    [markers],
  );
  return (
    <div className="grid min-h-0 grid-cols-[var(--w-track-head)_minmax(0,1fr)] border-b border-divider" role="group" aria-label={t`标记`}>
      <TimelineTrackHead icon={<Bookmark className="size-4" />} label={t`标记`} controls="none" />
      <div className="relative isolate min-h-0 overflow-hidden" style={{ width: contentWidth }}>
        <TimelineGrid ticks={ticks} />
        {ordered.map((marker, index) => (
          <TimelineMarkerItem
            key={marker.id}
            marker={marker}
            selected={marker.id === selectedMarkerId}
            nextMarkerTime={ordered[index + 1]?.time ?? null}
            scale={scale}
            contentWidth={contentWidth}
            durationSeconds={durationSeconds}
            fps={fps}
            readOnly={readOnly}
            snapPoints={snapPoints}
            snapThresholdSeconds={snapThresholdSeconds}
            onSnapChange={onSnapChange}
            onSeek={onSeek}
            onSelect={onSelectMarker}
            onEdit={onEditMarker}
            onMove={onMoveMarker}
          />
        ))}
      </div>
    </div>
  );
}, (previous, next) => previous.markers === next.markers
  && previous.selectedMarkerId === next.selectedMarkerId
  && previous.scale.pixelsPerSecond === next.scale.pixelsPerSecond
  && previous.contentWidth === next.contentWidth
  && previous.durationSeconds === next.durationSeconds
  && previous.fps === next.fps
  && previous.readOnly === next.readOnly
  && previous.snapPoints === next.snapPoints
  && previous.snapThresholdSeconds === next.snapThresholdSeconds
  && previous.onSnapChange === next.onSnapChange
  && previous.onSeek === next.onSeek
  && previous.onSelectMarker === next.onSelectMarker
  && previous.onEditMarker === next.onEditMarker
  && previous.onMoveMarker === next.onMoveMarker);

function TimelineMarkerItem({ marker, selected, nextMarkerTime, scale, contentWidth, durationSeconds, fps, readOnly, snapPoints, snapThresholdSeconds, onSnapChange, onSeek, onSelect, onEdit, onMove }: {
  readonly marker: EditorMarker;
  readonly selected: boolean;
  readonly nextMarkerTime: number | null;
  readonly scale: TimeScale;
  readonly contentWidth: number;
  readonly durationSeconds: number;
  readonly fps: number;
  readonly readOnly: boolean;
  readonly snapPoints: readonly TimelineSnapPoint[];
  readonly snapThresholdSeconds: number;
  readonly onSnapChange: (time: number | null) => void;
  readonly onSeek: (seconds: number) => void;
  readonly onSelect: (marker: EditorMarker) => void;
  readonly onEdit: (marker: EditorMarker) => void;
  readonly onMove: (markerId: string, time: number) => void;
}) {
  const [visualTime, setVisualTime] = useState(marker.time);
  const ignoreClickRef = useRef(false);
  const gesture = useRef<{
    readonly pointerId: number;
    readonly clientX: number;
    readonly time: number;
    moved: boolean;
  } | null>(null);
  useEffect(() => {
    if (gesture.current !== null) return;
    setVisualTime(marker.time);
  }, [marker.time]);
  const timeFromClientX = (clientX: number, active: NonNullable<typeof gesture.current>, shiftKey: boolean) => {
    const frameTime = snapTimeToFrame(
      Math.min(
        Math.max(0, durationSeconds - marker.duration),
        Math.max(0, active.time + pxToTime(scale, clientX - active.clientX)),
      ),
      fps,
    );
    if (shiftKey || snapPoints.length === 0) {
      onSnapChange(null);
      return frameTime;
    }
    const snap = resolveTimelineSnap(
      frameTime,
      [0],
      snapPoints
        .filter((point) => point.clipId !== null || Math.abs(point.time - marker.time) > 0.5 / fps)
        .map((point) => point.time),
      snapThresholdSeconds,
    );
    onSnapChange(snap.snapTime);
    return snap.anchorTime;
  };
  const left = timeToPx(scale, visualTime);
  const available = nextMarkerTime === null
    ? contentWidth - left
    : timeToPx(scale, nextMarkerTime - visualTime);
  const width = marker.duration > 0
    ? Math.max(6, Math.min(contentWidth - left, timeToPx(scale, marker.duration)))
    : Math.max(6, Math.min(160, available - 3));
  const markerTitle = [
    `${markerKindLabel(marker.kind)} · ${marker.label}`,
    formatMillisecondTimecode(visualTime),
    ...(marker.duration > 0 ? [t`持续 ${formatMillisecondTimecode(marker.duration)}`] : []),
    ...(marker.comment.trim() === '' ? [] : [marker.comment.trim()]),
  ].join(' · ');
  return (
    <button
      type="button"
      className={cn(
        'absolute inset-y-1 z-10 flex touch-none select-none items-center gap-1.5 overflow-hidden text-left text-xs text-neutral-700 outline-none hover:bg-neutral-100 focus-visible:ring-1 focus-visible:ring-accent-500',
        selected && 'bg-accent-100 ring-1 ring-inset ring-accent-500',
        readOnly ? 'cursor-pointer' : 'cursor-ew-resize',
      )}
      style={{ left, width }}
      aria-label={t`标记 ${marker.label} ${formatMillisecondTimecode(visualTime)}`}
      title={markerTitle}
      onClick={() => {
        if (ignoreClickRef.current) {
          ignoreClickRef.current = false;
          return;
        }
        onSelect(marker);
        onSeek(marker.time);
      }}
      onDoubleClick={() => {
        onSelect(marker);
        if (!readOnly) onEdit(marker);
      }}
      onPointerDown={(event) => {
        if (readOnly || event.button !== 0) return;
        event.preventDefault();
        event.stopPropagation();
        event.currentTarget.setPointerCapture?.(event.pointerId);
        gesture.current = {
          pointerId: event.pointerId,
          clientX: event.clientX,
          time: marker.time,
          moved: false,
        };
      }}
      onPointerMove={(event) => {
        const active = gesture.current;
        if (active === null || active.pointerId !== event.pointerId) return;
        event.preventDefault();
        if (Math.abs(event.clientX - active.clientX) >= 2) active.moved = true;
        const next = timeFromClientX(event.clientX, active, event.shiftKey);
        setVisualTime(next);
      }}
      onPointerUp={(event) => {
        const active = gesture.current;
        if (active === null || active.pointerId !== event.pointerId) return;
        event.preventDefault();
        const next = timeFromClientX(event.clientX, active, event.shiftKey);
        setVisualTime(next);
        gesture.current = null;
        onSnapChange(null);
        event.currentTarget.releasePointerCapture?.(event.pointerId);
        ignoreClickRef.current = active.moved;
        if (active.moved) globalThis.setTimeout(() => { ignoreClickRef.current = false; }, 0);
        onSelect(marker);
        if (active.moved && Math.abs(next - marker.time) > 0.5 / fps) onMove(marker.id, next);
        else onSeek(marker.time);
      }}
      onPointerCancel={(event) => {
        gesture.current = null;
        onSnapChange(null);
        setVisualTime(marker.time);
        event.currentTarget.releasePointerCapture?.(event.pointerId);
      }}
      onKeyDown={(event) => {
        if (event.key === 'Enter' || event.key === ' ') {
          event.preventDefault();
          onSelect(marker);
          onSeek(marker.time);
          return;
        }
        if (readOnly || (event.key !== 'ArrowLeft' && event.key !== 'ArrowRight')) return;
        event.preventDefault();
        const direction = event.key === 'ArrowRight' ? 1 : -1;
        const step = event.shiftKey ? 1 : 1 / fps;
        onMove(marker.id, snapTimeToFrame(
          Math.min(
            Math.max(0, durationSeconds - marker.duration),
            Math.max(0, marker.time + direction * step),
          ),
          fps,
        ));
      }}
    >
      <span className="h-full w-1.5 flex-none" style={{ backgroundColor: marker.color }} aria-hidden="true" />
      <span className="min-w-0 truncate">{marker.label}</span>
    </button>
  );
}

export const TimelineEventRow = memo(function TimelineEventRow({ clips, scale, contentWidth, ticks, onSelectClip, onSeek }: {
  readonly clips: readonly TimelineClip[];
  readonly scale: TimeScale;
  readonly contentWidth: number;
  readonly ticks: ReturnType<typeof rulerTicks>;
  readonly onSelectClip: (clipId: string) => void;
  readonly onSeek: (seconds: number) => void;
}) {
  return (
    <div className="grid min-h-0 grid-cols-[var(--w-track-head)_minmax(0,1fr)] border-b border-divider" role="group" aria-label={t`事件`}>
      <TimelineTrackHead icon={<Star className="size-4" />} label={t`事件`} controls="none" />
      <div className="relative isolate min-h-0 overflow-hidden" style={{ width: contentWidth }}>
        <TimelineGrid ticks={ticks} />
        {clips.map((clip) => (
          <button
            key={`event:${clip.id}`}
            type="button"
            className="absolute inset-y-1 flex items-center gap-1.5 overflow-hidden px-0.5 text-left text-xs text-neutral-700 outline-none hover:bg-neutral-100 focus-visible:ring-1 focus-visible:ring-accent-500"
            style={{
              left: timeToPx(scale, clip.placement.start),
              width: Math.max(3, timeToPx(scale, clip.placement.duration) - 3),
            }}
            aria-label={t`事件 ${clip.name} ${formatMillisecondTimecode(clip.placement.start)}`}
            title={`${clip.name} · ${formatMillisecondTimecode(clip.placement.start)}`}
            onClick={() => {
              onSelectClip(clip.id);
              onSeek(clip.placement.start);
            }}
          >
            <span className="h-2 w-1 flex-none rounded-sm bg-neutral-400" aria-hidden="true" />
            {timeToPx(scale, clip.placement.duration) >= 48 ? <span className="min-w-0 truncate">{clip.name}</span> : null}
          </button>
        ))}
      </div>
    </div>
  );
}, (previous, next) => previous.clips === next.clips
  && previous.scale.pixelsPerSecond === next.scale.pixelsPerSecond
  && previous.contentWidth === next.contentWidth
  && previous.onSelectClip === next.onSelectClip
  && previous.onSeek === next.onSeek);
