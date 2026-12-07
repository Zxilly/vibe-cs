import { t } from '@lingui/core/macro';
import { useEffect, useRef, useState } from 'react';

import { cn } from '../../../design/primitives';
import type { TimelineClip } from '../../../shared/desktop/dto';
import { evaluateClipKeyframeProperty, setClipVolumeAtTime } from '../keyframeEditing';
import {
  adjustLinearGainByTrackDelta,
  dbToLinearGain,
  gainToTrackPercent,
  linearGainToDb,
  MAX_CLIP_GAIN_DB,
  MIN_CLIP_GAIN_DB,
} from '../timelineInteraction';
import { formatGainDb } from './helpers';
import { MIN_TRACK_HEIGHT } from './types';

export function TimelineGainControl({ clip, trackHeight, readOnly, selected, localTime, fps, onReplace }: {
  readonly clip: TimelineClip;
  readonly trackHeight: number;
  readonly readOnly: boolean;
  readonly selected: boolean;
  readonly localTime: number;
  readonly fps: number;
  readonly onReplace: (clip: TimelineClip) => void;
}) {
  const persistedVolume = evaluateClipKeyframeProperty(clip, 'volume', localTime, clip.placement.volume);
  const [visualVolume, setVisualVolume] = useState(persistedVolume);
  const [active, setActive] = useState(false);
  const visualVolumeRef = useRef(visualVolume);
  // oxlint-disable-next-line react/refs -- latest-value ref for handlers and effects; render does not read it
  visualVolumeRef.current = visualVolume;
  const gesture = useRef<{
    readonly pointerId: number;
    readonly clientY: number;
    readonly volume: number;
  } | null>(null);
  useEffect(() => {
    // oxlint-disable-next-line react/set-state-in-effect -- follows the persisted volume after a commit or undo; a drag writes the same state
    setVisualVolume(persistedVolume);
    visualVolumeRef.current = persistedVolume;
  }, [persistedVolume]);
  const commit = (volume: number) => {
    if (Math.abs(volume - persistedVolume) <= 1e-6) return;
    onReplace(setClipVolumeAtTime(clip, localTime, volume, fps, globalThis.crypto.randomUUID()));
  };
  const db = linearGainToDb(visualVolume);
  return (
    <span
      role="slider"
      tabIndex={readOnly ? -1 : 0}
      aria-label={t`调整片段增益 ${clip.name}`}
      aria-disabled={readOnly}
      aria-valuemin={MIN_CLIP_GAIN_DB}
      aria-valuemax={MAX_CLIP_GAIN_DB}
      aria-valuenow={db}
      aria-valuetext={formatGainDb(db)}
      className={cn(
        'absolute inset-x-0 z-30 h-3 -translate-y-1/2 touch-none cursor-ns-resize outline-none focus-visible:ring-1 focus-visible:ring-accent-500',
        !selected && !active && 'opacity-0 group-hover/timeline-clip:opacity-60 focus-visible:opacity-100',
        readOnly && 'pointer-events-none',
      )}
      style={{ top: `${gainToTrackPercent(visualVolume)}%` }}
      onPointerDown={(event) => {
        if (readOnly || event.button !== 0) return;
        event.preventDefault();
        event.stopPropagation();
        event.currentTarget.setPointerCapture?.(event.pointerId);
        gesture.current = { pointerId: event.pointerId, clientY: event.clientY, volume: persistedVolume };
        setActive(true);
      }}
      onPointerMove={(event) => {
        const current = gesture.current;
        if (current === null || current.pointerId !== event.pointerId) return;
        event.preventDefault();
        event.stopPropagation();
        setVisualVolume(adjustLinearGainByTrackDelta(
          current.volume,
          event.clientY - current.clientY,
          Math.max(MIN_TRACK_HEIGHT, trackHeight),
        ));
      }}
      onPointerUp={(event) => {
        if (gesture.current?.pointerId !== event.pointerId) return;
        event.preventDefault();
        event.stopPropagation();
        gesture.current = null;
        setActive(false);
        event.currentTarget.releasePointerCapture?.(event.pointerId);
        commit(visualVolumeRef.current);
      }}
      onPointerCancel={() => {
        gesture.current = null;
        setActive(false);
        setVisualVolume(persistedVolume);
      }}
      onKeyDown={(event) => {
        if (readOnly || (event.key !== 'ArrowUp' && event.key !== 'ArrowDown')) return;
        event.preventDefault();
        event.stopPropagation();
        const direction = event.key === 'ArrowUp' ? 1 : -1;
        const volume = dbToLinearGain(db + direction * (event.shiftKey ? 3 : 1));
        setVisualVolume(volume);
        commit(volume);
      }}
    >
      <span className={cn('absolute inset-x-0 top-1/2 h-px -translate-y-1/2 bg-accent-500/80', selected && 'bg-accent-600')} aria-hidden="true" />
      {selected || active ? <span className="absolute left-1/2 top-1/2 size-1.5 -translate-x-1/2 -translate-y-1/2 rounded-full border border-accent-600 bg-bg" aria-hidden="true" /> : null}
      {active ? <span className="absolute left-1/2 bottom-full mb-1 -translate-x-1/2 whitespace-nowrap rounded-sm bg-media px-1.5 py-0.5 font-mono text-xs text-on-media">{formatGainDb(db)}</span> : null}
    </span>
  );
}
