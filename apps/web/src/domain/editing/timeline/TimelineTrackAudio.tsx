import { t } from '@lingui/core/macro';
import { Diamond } from 'lucide-react';
import { useRef, useState } from 'react';
import type { PointerEvent as ReactPointerEvent } from 'react';

import { useAssetWaveform, useRecordedClipWaveform } from '../../../data/mediaAssets';
import { Tooltip } from '../../../design/feedback';
import { Button, cn } from '../../../design/primitives';
import { formatMillisecondTimecode, pxToTime, timeToPx, type TimeScale } from '../../../design/timeline/timeScale';
import { Waveform } from '../../media';
import type { TimelineClip, TimelineTrack } from '../../../shared/desktop/dto';
import type { TimelineClipChange } from '../timelineChangeProjection';
import {
  dbToLinearGain,
  gainToTrackPercent,
  linearGainToDb,
  MAX_CLIP_GAIN_DB,
  MIN_CLIP_GAIN_DB,
  snapTimeToFrame,
} from '../timelineInteraction';
import { resolveTimelineMaterial } from '../timelineMaterial';
import {
  evaluateTrackAudioProperty,
  moveTrackAudioKeyframe,
  removeTrackAudioKeyframe,
  setTrackAudioAtTime,
  trackAudioKeyframeAtTime,
  upsertTrackAudioKeyframe,
  type TrackAudioProperty,
} from '../trackAudioEditing';
import { formatGainDb, formatPan } from './helpers';

export function TimelineClipWaveform({ clip, change }: { readonly clip: TimelineClip; readonly change: TimelineClipChange | null }) {
  const locator = resolveTimelineMaterial(clip.material).waveform;
  const asset = useAssetWaveform(locator?.kind === 'asset' ? locator.id : null, 120);
  const take = useRecordedClipWaveform(locator?.kind === 'take' ? locator.id : null, 120);
  if (locator === null) return <div className="size-full bg-neutral-100" />;
  const query = locator.kind === 'asset' ? asset : take;
  return (
    <Waveform
      peaks={query.data?.waveform ?? []}
      durationSeconds={clip.placement.duration}
      loading={query.isPending}
      symmetric
      className={cn(
        'pointer-events-none !h-full !min-h-0 !rounded-none !border-0 bg-accent-100 [&_.blueprint]:border-0 [&_svg_path:first-child]:fill-accent-400 [&_svg_path:nth-child(2)]:stroke-accent-600',
        change?.kind === 'added' && 'bg-ok-surface [&_svg_path:first-child]:fill-ok-border [&_svg_path:nth-child(2)]:stroke-ok',
      )}
    />
  );
}

export function TimelineTrackAudioControls({ track, timelineTimeSeconds, fps, property, readOnly, onPropertyChange, onReplaceTrack }: {
  readonly track: TimelineTrack;
  readonly timelineTimeSeconds: number;
  readonly fps: number;
  readonly property: TrackAudioProperty;
  readonly readOnly: boolean;
  readonly onPropertyChange: (property: TrackAudioProperty) => void;
  readonly onReplaceTrack: (track: TimelineTrack) => void;
}) {
  const value = evaluateTrackAudioProperty(track, property, timelineTimeSeconds);
  const current = trackAudioKeyframeAtTime(track, property, timelineTimeSeconds, fps);
  const step = property === 'volume' ? 0.05 : 0.05;
  const label = property === 'volume' ? formatGainDb(linearGainToDb(value)) : formatPan(value);
  const adjust = (direction: -1 | 1) => onReplaceTrack(setTrackAudioAtTime(
    track,
    property,
    timelineTimeSeconds,
    value + direction * step,
    fps,
    globalThis.crypto.randomUUID(),
  ));
  return (
    <span className="absolute bottom-1 left-10 right-2 flex h-5 items-center gap-1 font-normal text-neutral-500">
      <Tooltip content={property === 'volume' ? t`显示 Pan 轨道自动化` : t`显示 Volume 轨道自动化`} side="top">
        <Button
          variant="secondary"
          size="xs"
          icon
          className="size-5 rounded-sm border-divider font-mono text-xs text-neutral-500"
          aria-label={t`切换轨道自动化属性，当前 ${property === 'volume' ? 'Volume' : 'Pan'}`}
          onClick={() => onPropertyChange(property === 'volume' ? 'pan' : 'volume')}
        >{property === 'volume' ? 'V' : 'P'}</Button>
      </Tooltip>
      <Tooltip content={property === 'volume' ? t`降低轨道音量` : t`向左调整声像`} side="top" wrap wrapFocusable={readOnly}>
        <Button variant="ghost" size="xs" icon className="size-5 rounded-sm text-neutral-500 disabled:pointer-events-none" disabled={readOnly} onClick={() => adjust(-1)}>−</Button>
      </Tooltip>
      <span className="w-9 whitespace-nowrap text-center font-mono text-xs text-text" aria-label={t`当前轨道自动化值 ${label}`}>{property === 'volume' ? linearGainToDb(value).toFixed(1) : label}</span>
      <Tooltip content={property === 'volume' ? t`提高轨道音量` : t`向右调整声像`} side="top" wrap wrapFocusable={readOnly}>
        <Button variant="ghost" size="xs" icon className="size-5 rounded-sm text-neutral-500 disabled:pointer-events-none" disabled={readOnly} onClick={() => adjust(1)}>+</Button>
      </Tooltip>
      <Tooltip content={current === null ? t`在播放头添加轨道关键帧` : t`删除播放头的轨道关键帧`} side="top" wrap wrapFocusable={readOnly}>
        <Button
          variant="ghost"
          size="xs"
          icon
          className={cn('size-5 rounded-sm text-neutral-500 disabled:pointer-events-none', current !== null && 'text-accent-700')}
          aria-label={current === null ? t`添加轨道关键帧` : t`删除轨道关键帧`}
          disabled={readOnly}
          onClick={() => onReplaceTrack(current === null
            ? upsertTrackAudioKeyframe(track, property, timelineTimeSeconds, value, fps, globalThis.crypto.randomUUID())
            : removeTrackAudioKeyframe(track, property, timelineTimeSeconds, fps))}
        >
          <Diamond className="size-3" fill={current === null ? 'none' : 'currentColor'} aria-hidden="true" />
        </Button>
      </Tooltip>
    </span>
  );
}

export function TimelineTrackAutomation({ track, property, scale, contentWidth, height, fps, readOnly, onReplaceTrack }: {
  readonly track: TimelineTrack;
  readonly property: TrackAudioProperty;
  readonly scale: TimeScale;
  readonly contentWidth: number;
  readonly height: number;
  readonly fps: number;
  readonly readOnly: boolean;
  readonly onReplaceTrack: (track: TimelineTrack) => void;
}) {
  const [draft, setDraft] = useState<{ readonly id: string; readonly time: number; readonly value: number } | null>(null);
  const draftRef = useRef(draft);
  // oxlint-disable-next-line react/refs -- latest-value ref for handlers and effects; render does not read it
  draftRef.current = draft;
  const gesture = useRef<{ readonly pointerId: number; readonly id: string } | null>(null);
  const endTime = pxToTime(scale, contentWidth);
  const keyframes = track.keyframes
    .filter((keyframe) => keyframe.property === property)
    .map((keyframe) => keyframe.id === draft?.id ? { ...keyframe, time: draft.time, value: draft.value } : keyframe)
    .toSorted((left, right) => left.time - right.time);
  const yForValue = (value: number) => (property === 'volume'
    ? gainToTrackPercent(value)
    : (1 - Math.min(1, Math.max(-1, value))) * 50) / 100 * Math.max(1, height - 8) + 4;
  const points = [
    { time: 0, value: evaluateTrackAudioProperty(track, property, 0) },
    ...keyframes,
    { time: endTime, value: evaluateTrackAudioProperty(track, property, endTime) },
  ];
  const updateDraft = (event: ReactPointerEvent<HTMLButtonElement>) => {
    const active = gesture.current;
    const lane = event.currentTarget.parentElement;
    if (active === null || active.pointerId !== event.pointerId || lane === null) return;
    const bounds = lane.getBoundingClientRect();
    const time = snapTimeToFrame(pxToTime(scale, Math.min(contentWidth, Math.max(0, event.clientX - bounds.left))), fps);
    const ratio = Math.min(1, Math.max(0, (event.clientY - bounds.top - 4) / Math.max(1, height - 8)));
    const value = property === 'volume'
      ? dbToLinearGain(MAX_CLIP_GAIN_DB + ratio * (MIN_CLIP_GAIN_DB - MAX_CLIP_GAIN_DB))
      : 1 - ratio * 2;
    setDraft({ id: active.id, time, value });
  };
  const commit = (event: ReactPointerEvent<HTMLButtonElement>) => {
    const active = gesture.current;
    if (active === null || active.pointerId !== event.pointerId) return;
    gesture.current = null;
    event.currentTarget.releasePointerCapture?.(event.pointerId);
    const replacement = draftRef.current;
    setDraft(null);
    if (replacement !== null) onReplaceTrack(moveTrackAudioKeyframe(track, replacement.id, replacement.time, replacement.value, fps));
  };
  return (
    <div className="pointer-events-none absolute inset-0 z-40" data-track-automation-property={property}>
      <svg className="absolute inset-0 size-full overflow-visible" aria-hidden="true">
        <polyline
          fill="none"
          stroke="currentColor"
          strokeWidth="1"
          className="text-accent-600"
          points={points.map((point) => `${timeToPx(scale, point.time)},${yForValue(point.value)}`).join(' ')}
        />
      </svg>
      {keyframes.map((keyframe) => (
        <button
          key={keyframe.id}
          type="button"
          className="pointer-events-auto absolute size-3 -translate-x-1/2 -translate-y-1/2 rotate-45 border border-accent-700 bg-bg hover:bg-accent-100 disabled:pointer-events-none"
          style={{ left: timeToPx(scale, keyframe.time), top: yForValue(keyframe.value) }}
          aria-label={t`${property === 'volume' ? 'Volume' : 'Pan'} 轨道关键帧 ${formatMillisecondTimecode(keyframe.time)}`}
          disabled={readOnly}
          onPointerDown={(event) => {
            if (event.button !== 0) return;
            event.preventDefault();
            event.stopPropagation();
            event.currentTarget.setPointerCapture?.(event.pointerId);
            gesture.current = { pointerId: event.pointerId, id: keyframe.id };
            setDraft({ id: keyframe.id, time: keyframe.time, value: keyframe.value });
          }}
          onPointerMove={updateDraft}
          onPointerUp={commit}
          onPointerCancel={() => { gesture.current = null; setDraft(null); }}
          onKeyDown={(event) => {
            if (event.key !== 'Delete' && event.key !== 'Backspace') return;
            event.preventDefault();
            onReplaceTrack({ ...track, keyframes: track.keyframes.filter((candidate) => candidate.id !== keyframe.id) });
          }}
        />
      ))}
    </div>
  );
}
