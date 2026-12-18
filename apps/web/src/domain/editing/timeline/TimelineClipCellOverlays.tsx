import { t } from '@lingui/core/macro';
import { useEffect, useLayoutEffect, useRef } from 'react';
import type { PointerEvent as ReactPointerEvent, RefObject } from 'react';

import { cn } from '../../../design/primitives';
import { formatMillisecondTimecode, pxToTime, timeToPx, type TimeScale } from '../../../design/timeline/timeScale';
import type { EditorMarker, TimelineClip } from '../../../shared/desktop/dto';
import { moveClipKeyframeGroup, removeClipKeyframeGroup } from '../keyframeEditing';
import type { TimelineClipCompactLabel } from '../timelineClipLabel';
import { resolveTimelineSnap, snapTimeToFrame } from '../timelineInteraction';
import { resolveTimelineMaterial } from '../timelineMaterial';
import type { TimelineEditTool } from '../TimelineToolStrip';
import { formatSignedTimelineDelta } from './helpers';
import { TimelineClipChangeOverlay } from './TimelineReviewOverlays';
import { TimelineGainControl } from './TimelineGainControl';
import { TimelineClipWaveform } from './TimelineTrackAudio';
import { TimelineTransitionControls } from './TimelineTransitionControls';
import type { TimelineClipChange } from '../timelineChangeProjection';
import type {
  RenderedTrack,
  SelectedTimelineTransition,
  TimelineClipReplaceMode,
  TimelineDisplaySettings,
  TimelineSnapPoint,
} from './types';
import type { ClipDragMode } from './useClipCellGesture';

export interface TimelineKeyframeDragState {
  readonly originTime: number;
  readonly previewTime: number;
  readonly snapTime: number | null;
  readonly propertyCount: number;
}

export function TimelineDerivedAudioClipCell({
  clip,
  compactLabel,
  scale,
  change,
  displaySettings,
  trackHeight,
  gainReadOnly,
  selected,
  localTime,
  fps,
  selectedTransition,
  scrollLeftRef,
  onSelect,
  onSelectTransition,
  onInspect,
  onPreviewTransition,
  onClearPreview,
  onStopTransport,
  onDragAutoScroll,
  onReplace,
}: {
  readonly clip: TimelineClip;
  /** Short story-clip label (R1a, 3…) for the chip, so the audio half names its picture without repeating the full name. */
  readonly compactLabel: TimelineClipCompactLabel;
  readonly scale: TimeScale;
  readonly change: TimelineClipChange | null;
  readonly displaySettings: TimelineDisplaySettings;
  readonly trackHeight: number;
  readonly gainReadOnly: boolean;
  readonly selected: boolean;
  readonly localTime: number;
  readonly fps: number;
  readonly selectedTransition: SelectedTimelineTransition | null;
  readonly scrollLeftRef: React.RefObject<number>;
  readonly onSelect: (additive: boolean, range: boolean) => void;
  readonly onSelectTransition: (channel: 'video' | 'audio', edge: 'in' | 'out') => void;
  readonly onInspect: () => void;
  readonly onPreviewTransition: (clip: TimelineClip) => void;
  readonly onClearPreview: () => void;
  readonly onStopTransport: () => void;
  readonly onDragAutoScroll: (clientX: number | null, onScroll?: (scrollLeft: number) => void) => void;
  readonly onReplace: (clip: TimelineClip, mode: TimelineClipReplaceMode) => boolean;
}) {
  const widthPx = Math.max(2, timeToPx(scale, clip.placement.duration));
  const hasWaveform = resolveTimelineMaterial(clip.material).waveform !== null;
  return (
    <div
      className={cn(
        'group/timeline-clip absolute inset-y-0.5 overflow-hidden rounded-md border transition-colors',
        hasWaveform ? 'bg-accent-600/80' : 'bg-neutral-100',
        selected
          ? "z-20 border-accent ring-1 ring-accent/30 after:pointer-events-none after:absolute after:inset-0 after:z-50 after:rounded-md after:border-2 after:border-accent after:content-['']"
          : hasWaveform ? 'border-accent-600 hover:border-accent-800' : 'border-neutral-300 hover:border-neutral-500',
        change?.kind === 'modified' && 'bg-accent-100/40',
      )}
      style={{
        left: timeToPx(scale, clip.placement.start),
        width: widthPx,
      }}
    >
      {displaySettings.waveforms ? <TimelineClipWaveform widthPx={widthPx} clip={clip} change={change} /> : null}
      {displaySettings.names && widthPx >= 60 ? (
        <span
          className={cn(
            'pointer-events-none absolute left-1 top-1 z-10 h-4 max-w-[calc(100%-8px)] truncate rounded-sm px-1.5 text-xs font-medium leading-4',
            hasWaveform ? 'bg-media/70 text-on-media' : selected ? 'bg-accent text-on-accent' : 'bg-neutral-200 text-neutral-700',
          )}
          aria-hidden="true"
        >{compactLabel.text}</span>
      ) : null}
      <TimelineGainControl
        clip={clip}
        trackHeight={trackHeight}
        readOnly={gainReadOnly}
        selected={selected}
        localTime={localTime}
        fps={fps}
        onReplace={(replacement) => onReplace(replacement, 'volume')}
      />
      <TimelineTransitionControls
        clip={clip}
        channel="audio"
        scale={scale}
        fps={fps}
        readOnly={gainReadOnly}
        selected={selected}
        selectedEdge={selectedTransition?.channel === 'audio' ? selectedTransition.edge : null}
        onSelect={() => onSelect(false, false)}
        onSelectTransition={(edge) => onSelectTransition('audio', edge)}
        onInspect={onInspect}
        onPreview={onPreviewTransition}
        onClearPreview={onClearPreview}
        onStopTransport={onStopTransport}
        scrollLeftRef={scrollLeftRef}
        onDragAutoScroll={onDragAutoScroll}
        onReplace={(replacement) => onReplace(replacement, 'transition')}
      />
      {change === null ? null : <TimelineClipChangeOverlay change={change} clip={clip} scale={scale} compact />}
    </div>
  );
}

export function TimelineKeyframeDragReadout({
  drag,
  scale,
  clipLeft,
}: {
  readonly drag: TimelineKeyframeDragState;
  readonly scale: TimeScale;
  readonly clipLeft: number;
}) {
  const time = formatMillisecondTimecode(drag.previewTime);
  const delta = formatSignedTimelineDelta(drag.previewTime - drag.originTime);
  const snapped = drag.snapTime !== null;
  const anchorPx = clipLeft + timeToPx(scale, drag.previewTime);
  const summary = [
    t`关键帧 ${time} ${delta}`,
    snapped ? t`已吸附` : null,
  ].filter((part) => part !== null).join(' · ');
  return (
    <span
      role="status"
      data-timeline-keyframe-drag-readout
      aria-label={summary}
      style={{ left: `clamp(0px, ${anchorPx}px - 88px, 100% - 210px)` }}
      className="pointer-events-none absolute top-1 z-50 flex items-center gap-1.5 whitespace-nowrap rounded-md border border-media-divider bg-media/95 px-2 py-0.5 font-mono text-xs text-on-media shadow-sm"
    >
      <span className="font-sans">{t`关键帧`}</span>
      <span>{time}</span>
      <strong className="text-accent-200">{delta}</strong>
      {snapped ? <span className="rounded-sm border border-accent-200 px-1 font-sans text-accent-200">{t`吸附`}</span> : null}
    </span>
  );
}

export function TimelineClipStatusBadges({
  clip,
  visualClip,
  kind,
  scale,
  fps,
  readOnly,
  localTime,
  outOfSyncFrames,
  enabledEffectCount,
  slipDelta,
  rateStretching,
  slideDelta,
  displayKeyframes,
  keyframeGroups,
  selectedKeyframeTime,
  keyframeDrag,
  snapPoints,
  snapThresholdSeconds,
  scrollLeftRef,
  clipMarkers,
  repeatedFrames,
  onSelect,
  onSelectKeyframeTime,
  onKeyframeDragChange,
  onSnapChange,
  onDragAutoScroll,
  onReplace,
  onRestoreSync,
  onSeek,
}: {
  readonly clip: TimelineClip;
  readonly visualClip: TimelineClip;
  readonly kind: RenderedTrack['kind'];
  readonly scale: TimeScale;
  readonly fps: number;
  readonly readOnly: boolean;
  readonly localTime: number;
  readonly outOfSyncFrames: number;
  readonly enabledEffectCount: number;
  readonly slipDelta: number;
  readonly rateStretching: boolean;
  readonly slideDelta: number;
  readonly displayKeyframes: boolean;
  readonly keyframeGroups: readonly {
    readonly keyId: string;
    readonly timeSeconds: number;
    readonly propertyCount: number;
  }[];
  readonly selectedKeyframeTime: number | null;
  readonly keyframeDrag: TimelineKeyframeDragState | null;
  readonly snapPoints: readonly TimelineSnapPoint[];
  readonly snapThresholdSeconds: number;
  readonly scrollLeftRef: RefObject<number>;
  readonly clipMarkers: readonly { readonly marker: EditorMarker; readonly start: number; readonly duration: number }[];
  readonly repeatedFrames: boolean;
  readonly onSelect: (additive: boolean, range: boolean) => void;
  readonly onSelectKeyframeTime: (timeSeconds: number | null) => void;
  readonly onKeyframeDragChange: (drag: TimelineKeyframeDragState | null) => void;
  readonly onSnapChange: (time: number | null) => void;
  readonly onDragAutoScroll: (clientX: number | null, onScroll?: (scrollLeft: number) => void) => void;
  readonly onReplace: (clip: TimelineClip, mode: TimelineClipReplaceMode) => boolean;
  readonly onRestoreSync: () => void;
  readonly onSeek: (seconds: number) => void;
}) {
  const dragRef = useRef<{
    readonly pointerId: number;
    readonly startClientX: number;
    readonly startScrollLeft: number;
    readonly originTime: number;
    readonly propertyCount: number;
    lastClientX: number;
    shiftKey: boolean;
    moved: boolean;
    previewTime: number;
    snapTime: number | null;
  } | null>(null);
  const handledPointerClickRef = useRef(false);
  const cleanupListenersRef = useRef<(() => void) | null>(null);
  const keyframeElementsRef = useRef<Map<string, HTMLElement>>(new Map());
  const pendingFocusTimeRef = useRef<number | null>(null);

  const detachDragListeners = () => {
    const cleanup = cleanupListenersRef.current;
    cleanupListenersRef.current = null;
    cleanup?.();
  };

  useEffect(() => () => {
    detachDragListeners();
  }, []);

  const frameTolerance = 0.5 / Math.max(1, fps);

  useLayoutEffect(() => {
    const targetTime = pendingFocusTimeRef.current;
    if (targetTime === null) return;
    pendingFocusTimeRef.current = null;
    const match = keyframeGroups.find((group) => Math.abs(group.timeSeconds - targetTime) <= frameTolerance);
    if (match === undefined) return;
    keyframeElementsRef.current.get(match.keyId)?.focus({ preventScroll: true });
  }, [frameTolerance, keyframeGroups]);

  const computeDraggedKeyframeTime = (
    active: NonNullable<typeof dragRef.current>,
    clientX: number,
    currentScrollLeft: number,
    shiftKey: boolean,
  ) => {
    const deltaPx = clientX - active.startClientX + currentScrollLeft - active.startScrollLeft;
    if (Math.abs(deltaPx) > 3) active.moved = true;
    const rawTimelineTime = clip.placement.start + active.originTime + pxToTime(scale, deltaPx);
    const otherKeyframeTimes = keyframeGroups
      .filter((group) => Math.abs(group.timeSeconds - active.originTime) > 1e-6)
      .map((group) => clip.placement.start + group.timeSeconds);
    const candidateSnapTimes = [
      ...snapPoints.map((point) => point.time),
      ...otherKeyframeTimes,
    ];
    const snap = shiftKey || snapPoints.length === 0
      ? { anchorTime: rawTimelineTime, snapTime: null }
      : resolveTimelineSnap(rawTimelineTime, [0], candidateSnapTimes, snapThresholdSeconds);
    const localTarget = snapTimeToFrame(
      Math.min(clip.placement.duration, Math.max(0, snap.anchorTime - clip.placement.start)),
      fps,
    );
    const clampedSnapTime = snap.snapTime !== null
      && Math.abs(snap.snapTime - (clip.placement.start + localTarget)) <= Math.max(snapThresholdSeconds, 1 / Math.max(1, fps))
      ? snap.snapTime
      : null;
    active.previewTime = localTarget;
    active.snapTime = clampedSnapTime;
    onSnapChange(clampedSnapTime);
    onKeyframeDragChange({
      originTime: active.originTime,
      previewTime: localTarget,
      snapTime: clampedSnapTime,
      propertyCount: active.propertyCount,
    });
  };

  const cancelKeyframeDrag = () => {
    dragRef.current = null;
    detachDragListeners();
    onDragAutoScroll(null);
    onSnapChange(null);
    onKeyframeDragChange(null);
  };

  const finishKeyframeDrag = () => {
    const active = dragRef.current;
    if (active === null) return;
    dragRef.current = null;
    detachDragListeners();
    onDragAutoScroll(null);
    onSnapChange(null);
    onKeyframeDragChange(null);
    handledPointerClickRef.current = true;
    if (!active.moved) {
      onSelect(false, false);
      onSelectKeyframeTime(active.originTime);
      onSeek(clip.placement.start + active.originTime);
      return;
    }
    const nextClip = moveClipKeyframeGroup(clip, active.originTime, active.previewTime, fps);
    if (nextClip !== clip) {
      pendingFocusTimeRef.current = active.previewTime;
      onReplace(nextClip, 'keyframes');
    }
    onSelect(false, false);
    onSelectKeyframeTime(active.previewTime);
    onSeek(clip.placement.start + active.previewTime);
  };

  const beginKeyframeDrag = (
    event: ReactPointerEvent<HTMLElement>,
    originTime: number,
    propertyCount: number,
  ) => {
    if (event.button !== 0) return;
    event.preventDefault();
    event.stopPropagation();
    event.currentTarget.focus({ preventScroll: true });
    if (readOnly) {
      handledPointerClickRef.current = true;
      onSelect(false, false);
      onSelectKeyframeTime(originTime);
      onSeek(clip.placement.start + originTime);
      return;
    }
    event.currentTarget.setPointerCapture?.(event.pointerId);
    dragRef.current = {
      pointerId: event.pointerId,
      startClientX: event.clientX,
      startScrollLeft: scrollLeftRef.current ?? 0,
      originTime,
      propertyCount,
      lastClientX: event.clientX,
      shiftKey: event.shiftKey,
      moved: false,
      previewTime: originTime,
      snapTime: null,
    };
    onSelect(false, false);
    onSelectKeyframeTime(originTime);
    onDragAutoScroll(event.clientX, (nextScrollLeft) => {
      const active = dragRef.current;
      if (active !== null) {
        computeDraggedKeyframeTime(active, active.lastClientX, nextScrollLeft, active.shiftKey);
      }
    });
    detachDragListeners();
    const onEscape = (keyEvent: KeyboardEvent) => {
      if (keyEvent.key !== 'Escape' || dragRef.current === null) return;
      keyEvent.preventDefault();
      keyEvent.stopPropagation();
      cancelKeyframeDrag();
    };
    const onBlur = () => {
      if (dragRef.current !== null) cancelKeyframeDrag();
    };
    const onWindowMouseUp = () => finishKeyframeDrag();
    window.addEventListener('keydown', onEscape, true);
    window.addEventListener('blur', onBlur);
    window.addEventListener('mouseup', onWindowMouseUp, { once: true });
    cleanupListenersRef.current = () => {
      window.removeEventListener('keydown', onEscape, true);
      window.removeEventListener('blur', onBlur);
      window.removeEventListener('mouseup', onWindowMouseUp);
    };
  };

  return (
    <>
      {outOfSyncFrames === 0 ? null : (
        <span
          role="button"
          tabIndex={readOnly ? -1 : 0}
          className="absolute right-1 top-1 z-50 rounded-sm border border-fail-border bg-fail-surface px-1 font-mono text-xs font-semibold text-fail-text outline-none focus-visible:ring-2 focus-visible:ring-fail-border"
          aria-label={t`恢复同步 ${clip.name} ${outOfSyncFrames > 0 ? '+' : ''}${outOfSyncFrames} 帧`}
          onPointerDown={(event) => {
            event.preventDefault();
            event.stopPropagation();
          }}
          onClick={(event) => {
            event.preventDefault();
            event.stopPropagation();
            if (!readOnly) onRestoreSync();
          }}
          onKeyDown={(event) => {
            if (readOnly || (event.key !== 'Enter' && event.key !== ' ')) return;
            event.preventDefault();
            event.stopPropagation();
            onRestoreSync();
          }}
        >
          {outOfSyncFrames > 0 ? '+' : ''}{outOfSyncFrames}f
        </span>
      )}
      {kind === 'video' && enabledEffectCount > 0 ? (
        <span className="pointer-events-none absolute bottom-1 right-1 z-30 rounded-sm border border-accent-500 bg-bg/90 px-1 font-mono text-xs text-accent-700" aria-label={t`已启用 ${enabledEffectCount} 个效果`}>fx{enabledEffectCount}</span>
      ) : null}
      {Math.abs(slipDelta) <= 1e-9 ? null : (
        <span className="pointer-events-none absolute inset-x-1 top-1 z-50 grid grid-cols-[1fr_auto_1fr] items-center gap-1 rounded-sm bg-media/90 px-1.5 py-1 font-mono text-xs text-on-media" aria-label={t`滑移 ${formatSignedTimelineDelta(slipDelta)}`}>
          <span className="truncate">In {formatMillisecondTimecode(visualClip.placement.source_in)}</span>
          <strong className="text-accent-200">{formatSignedTimelineDelta(slipDelta)}</strong>
          <span className="truncate text-right">Out {formatMillisecondTimecode(visualClip.placement.source_out)}</span>
        </span>
      )}
      {!rateStretching ? null : (
        <span className="pointer-events-none absolute inset-x-1 top-1 z-50 rounded-sm bg-media/90 px-1.5 py-1 text-center font-mono text-xs text-on-media" aria-label={t`比率伸缩 ${(visualClip.placement.speed * 100).toFixed(1)}%`}>
          {(visualClip.placement.speed * 100).toFixed(1)}% · {formatMillisecondTimecode(visualClip.placement.duration)}
        </span>
      )}
      {Math.abs(slideDelta) <= 1e-9 ? null : (
        <span className="pointer-events-none absolute inset-x-1 top-1 z-50 rounded-sm bg-media/90 px-1.5 py-1 text-center font-mono text-xs text-on-media" aria-label={t`滑动 ${formatSignedTimelineDelta(slideDelta)}`}>
          {formatSignedTimelineDelta(slideDelta)} · {formatMillisecondTimecode(visualClip.placement.start)}
        </span>
      )}
      {displayKeyframes ? keyframeGroups.map(({ keyId, timeSeconds, propertyCount }) => {
        const draggingThis = keyframeDrag !== null && Math.abs(keyframeDrag.originTime - timeSeconds) <= 1e-6;
        const displayedTime = draggingThis ? keyframeDrag.previewTime : timeSeconds;
        const isSelected = draggingThis
          || (selectedKeyframeTime !== null && Math.abs(selectedKeyframeTime - timeSeconds) <= frameTolerance);
        const atPlayhead = Math.abs(localTime - displayedTime) <= frameTolerance;
        return (
          <span
            key={`keyframe:${keyId}`}
            ref={(element) => {
              if (element === null) keyframeElementsRef.current.delete(keyId);
              else keyframeElementsRef.current.set(keyId, element);
            }}
            role="button"
            tabIndex={0}
            data-clip-keyframe-time={displayedTime}
            data-clip-keyframe-selected={isSelected ? 'true' : undefined}
            aria-pressed={isSelected}
            className={cn(
              'absolute bottom-1 z-40 size-2.5 -translate-x-1/2 rotate-45 touch-none border outline-none transition-transform focus-visible:ring-1 focus-visible:ring-accent-500',
              readOnly ? 'cursor-pointer' : 'cursor-ew-resize',
              draggingThis || isSelected
                ? 'scale-125 border-accent-700 bg-accent ring-1 ring-accent/40'
                : atPlayhead
                  ? 'border-accent-700 bg-accent-200 hover:scale-125'
                  : 'border-accent-700 bg-accent-100 hover:scale-125 hover:bg-accent-200',
            )}
            style={{ left: timeToPx(scale, displayedTime) }}
            aria-label={t`关键帧 ${formatMillisecondTimecode(displayedTime)} ${propertyCount} 个属性`}
            title={readOnly
              ? t`关键帧 ${formatMillisecondTimecode(displayedTime)} · ${propertyCount} 个属性`
              : t`关键帧 ${formatMillisecondTimecode(displayedTime)} · ${propertyCount} 个属性 · 拖动调整时间，Delete 删除`}
            onPointerDown={(event) => beginKeyframeDrag(event, timeSeconds, propertyCount)}
            onPointerMove={(event) => {
              const active = dragRef.current;
              if (active === null || active.pointerId !== event.pointerId) return;
              event.preventDefault();
              event.stopPropagation();
              active.lastClientX = event.clientX;
              active.shiftKey = event.shiftKey;
              onDragAutoScroll(event.clientX);
              computeDraggedKeyframeTime(active, event.clientX, scrollLeftRef.current ?? 0, event.shiftKey);
            }}
            onPointerUp={(event) => {
              const active = dragRef.current;
              if (active === null || active.pointerId !== event.pointerId) return;
              event.preventDefault();
              event.stopPropagation();
              finishKeyframeDrag();
              event.currentTarget.releasePointerCapture?.(event.pointerId);
            }}
            onPointerCancel={(event) => {
              if (dragRef.current?.pointerId !== event.pointerId) return;
              event.preventDefault();
              event.stopPropagation();
              cancelKeyframeDrag();
            }}
            onClick={(event) => {
              event.preventDefault();
              event.stopPropagation();
              if (handledPointerClickRef.current) {
                handledPointerClickRef.current = false;
                return;
              }
              onSelect(false, false);
              onSelectKeyframeTime(timeSeconds);
              onSeek(clip.placement.start + timeSeconds);
            }}
            onKeyDown={(event) => {
              if (event.key === 'Enter' || event.key === ' ') {
                event.preventDefault();
                event.stopPropagation();
                onSelect(false, false);
                onSelectKeyframeTime(timeSeconds);
                onSeek(clip.placement.start + timeSeconds);
                return;
              }
              if (readOnly) return;
              if (event.key === 'Delete' || event.key === 'Backspace') {
                event.preventDefault();
                event.stopPropagation();
                const nextClip = removeClipKeyframeGroup(clip, timeSeconds, fps);
                if (nextClip !== clip) {
                  onSelectKeyframeTime(null);
                  onReplace(nextClip, 'keyframes');
                }
                return;
              }
              if (event.key === 'ArrowLeft' || event.key === 'ArrowRight') {
                event.preventDefault();
                event.stopPropagation();
                const step = (event.key === 'ArrowRight' ? 1 : -1) * (event.shiftKey ? 5 : 1) / Math.max(1, fps);
                const target = snapTimeToFrame(
                  Math.min(clip.placement.duration, Math.max(0, timeSeconds + step)),
                  fps,
                );
                const nextClip = moveClipKeyframeGroup(clip, timeSeconds, target, fps);
                if (nextClip !== clip) {
                  pendingFocusTimeRef.current = target;
                  onSelectKeyframeTime(target);
                  onReplace(nextClip, 'keyframes');
                  onSeek(clip.placement.start + target);
                }
              }
            }}
          />
        );
      }) : null}
      {clipMarkers.map(({ marker, start, duration }) => (
        <span
          key={`source-marker:${marker.id}`}
          role="button"
          tabIndex={0}
          className="absolute top-0 z-40 h-2 min-w-0 border border-neutral-950/60 outline-none focus-visible:ring-1 focus-visible:ring-accent-500"
          style={{
            left: timeToPx(scale, start),
            width: duration > 0 ? Math.max(2, timeToPx(scale, duration)) : 2,
            backgroundColor: marker.color,
          }}
          aria-label={t`片段标记 ${marker.label} ${formatMillisecondTimecode(marker.time)}`}
          title={[
            marker.label,
            formatMillisecondTimecode(marker.time),
            ...(marker.duration > 0 ? [t`持续 ${formatMillisecondTimecode(marker.duration)}`] : []),
            ...(marker.comment.trim() === '' ? [] : [marker.comment.trim()]),
          ].join(' · ')}
          onPointerDown={(event) => {
            event.preventDefault();
            event.stopPropagation();
          }}
          onClick={(event) => {
            event.preventDefault();
            event.stopPropagation();
            onSeek(clip.placement.start + start);
          }}
          onKeyDown={(event) => {
            if (event.key !== 'Enter' && event.key !== ' ') return;
            event.preventDefault();
            event.stopPropagation();
            onSeek(clip.placement.start + start);
          }}
        />
      ))}
      {repeatedFrames ? <span className="pointer-events-none absolute inset-x-0 top-0 z-40 h-1 bg-[repeating-linear-gradient(90deg,var(--color-warn)_0_4px,transparent_4px_8px)]" role="img" aria-label={t`重复帧 ${clip.name}`} /> : null}
    </>
  );
}

export function TimelineClipTrimHandles({
  clip,
  widthPx,
  primary,
  readOnly,
  editTool,
  canRateStretch,
  storyTrack,
  fps,
  selectedEditPoint,
  onSelectEditPoint,
  beginGesture,
  updateGesture,
  finishGesture,
  onPreviewRateStretch,
  onClearPreview,
  onReplace,
}: {
  readonly clip: TimelineClip;
  readonly widthPx: number;
  readonly primary: boolean;
  readonly readOnly: boolean;
  readonly editTool: TimelineEditTool;
  readonly canRateStretch: boolean;
  readonly storyTrack: boolean;
  readonly fps: number;
  readonly selectedEditPoint: 'start' | 'end' | null;
  readonly onSelectEditPoint: (edge: 'start' | 'end') => void;
  readonly beginGesture: (event: ReactPointerEvent<HTMLElement>, mode: ClipDragMode) => void;
  readonly updateGesture: (event: ReactPointerEvent<HTMLElement>) => void;
  readonly finishGesture: (event: ReactPointerEvent<HTMLElement>) => void;
  readonly onPreviewRateStretch: (edge: 'start' | 'end', timelineTime: number) => TimelineClip;
  readonly onClearPreview: () => void;
  readonly onReplace: (clip: TimelineClip, mode: TimelineClipReplaceMode) => boolean;
}) {
  return (
    <>
      {!readOnly && editTool === 'selection' && (primary || widthPx >= 32) ? (
        (['start', 'end'] as const).map((edge) => (
          <span
            key={edge}
            role="separator"
            tabIndex={primary ? 0 : undefined}
            aria-hidden={!primary}
            aria-label={edge === 'start' ? t`裁切片段起点` : t`裁切片段终点`}
            className={cn(
              'absolute inset-y-0 z-10 w-2 cursor-ew-resize outline-none focus-visible:ring-2 focus-visible:ring-accent-600',
              edge === 'start' ? 'left-0' : 'right-0',
              !primary && 'opacity-0 group-hover/timeline-clip:opacity-100',
              primary && selectedEditPoint === edge && 'bg-accent-200/70 ring-2 ring-inset ring-accent-600',
            )}
            onFocus={() => onSelectEditPoint(edge)}
            onPointerDown={(event) => beginGesture(event, edge)}
            onPointerMove={updateGesture}
            onPointerUp={finishGesture}
          >
            <span className="pointer-events-none absolute inset-y-2 left-0.5 w-0.5 rounded-full bg-accent-600 ring-1 ring-bg/80" aria-hidden="true" />
          </span>
        ))
      ) : null}
      {editTool === 'rate' && !readOnly && canRateStretch ? (
        <>
          {storyTrack ? null : (
            <span
              role="separator"
              tabIndex={0}
              aria-label={t`从起点比率伸缩 ${clip.name}`}
              className="absolute inset-y-0 left-0 z-50 w-2 cursor-ew-resize border-l-2 border-warn-border bg-warn-surface/30 outline-none focus-visible:ring-2 focus-visible:ring-warn-border"
              onPointerDown={(event) => beginGesture(event, 'rate_start')}
              onPointerMove={updateGesture}
              onPointerUp={finishGesture}
              onKeyDown={(event) => {
                if (event.key !== 'ArrowLeft' && event.key !== 'ArrowRight') return;
                event.preventDefault();
                const direction = event.key === 'ArrowRight' ? 1 : -1;
                const replacement = onPreviewRateStretch('start', clip.placement.start + direction * (event.shiftKey ? 1 : 1 / fps));
                onClearPreview();
                onReplace(replacement, 'rate_start');
              }}
            />
          )}
          <span
            role="separator"
            tabIndex={0}
            aria-label={t`从终点比率伸缩 ${clip.name}`}
            className="absolute inset-y-0 right-0 z-50 w-2 cursor-ew-resize border-r-2 border-warn-border bg-warn-surface/30 outline-none focus-visible:ring-2 focus-visible:ring-warn-border"
            onPointerDown={(event) => beginGesture(event, 'rate_end')}
            onPointerMove={updateGesture}
            onPointerUp={finishGesture}
            onKeyDown={(event) => {
              if (event.key !== 'ArrowLeft' && event.key !== 'ArrowRight') return;
              event.preventDefault();
              const direction = event.key === 'ArrowRight' ? 1 : -1;
              const replacement = onPreviewRateStretch('end', clip.placement.start + clip.placement.duration + direction * (event.shiftKey ? 1 : 1 / fps));
              onClearPreview();
              onReplace(replacement, 'rate_end');
            }}
          />
        </>
      ) : null}
    </>
  );
}
