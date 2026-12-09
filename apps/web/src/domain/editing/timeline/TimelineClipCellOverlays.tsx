import { t } from '@lingui/core/macro';
import type { PointerEvent as ReactPointerEvent } from 'react';

import { cn } from '../../../design/primitives';
import { formatMillisecondTimecode, timeToPx, type TimeScale } from '../../../design/timeline/timeScale';
import type { EditorMarker, TimelineClip } from '../../../shared/desktop/dto';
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
} from './types';
import type { ClipDragMode } from './useClipCellGesture';

export function TimelineDerivedAudioClipCell({
  clip,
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
  return (
    <div
      className={cn(
        'group/timeline-clip absolute inset-y-0 border-r border-divider bg-surface',
        change?.kind === 'modified' && 'bg-accent-100/40',
      )}
      style={{
        left: timeToPx(scale, clip.placement.start),
        width: Math.max(2, timeToPx(scale, clip.placement.duration)),
      }}
    >
      {displaySettings.waveforms ? <TimelineClipWaveform clip={clip} change={change} /> : null}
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

export function TimelineClipStatusBadges({
  clip,
  visualClip,
  kind,
  scale,
  readOnly,
  outOfSyncFrames,
  enabledEffectCount,
  slipDelta,
  rateStretching,
  slideDelta,
  displayKeyframes,
  keyframeGroups,
  clipMarkers,
  repeatedFrames,
  onRestoreSync,
  onSeek,
}: {
  readonly clip: TimelineClip;
  readonly visualClip: TimelineClip;
  readonly kind: RenderedTrack['kind'];
  readonly scale: TimeScale;
  readonly readOnly: boolean;
  readonly outOfSyncFrames: number;
  readonly enabledEffectCount: number;
  readonly slipDelta: number;
  readonly rateStretching: boolean;
  readonly slideDelta: number;
  readonly displayKeyframes: boolean;
  readonly keyframeGroups: readonly { readonly timeSeconds: number; readonly propertyCount: number }[];
  readonly clipMarkers: readonly { readonly marker: EditorMarker; readonly start: number; readonly duration: number }[];
  readonly repeatedFrames: boolean;
  readonly onRestoreSync: () => void;
  readonly onSeek: (seconds: number) => void;
}) {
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
        <span className="pointer-events-none absolute bottom-4 right-1 z-30 rounded-sm border border-accent-500 bg-bg/90 px-1 font-mono text-xs text-accent-700" aria-label={t`已启用 ${enabledEffectCount} 个效果`}>fx{enabledEffectCount}</span>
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
      {displayKeyframes ? keyframeGroups.map(({ timeSeconds, propertyCount }) => (
        <span
          key={`keyframe:${timeSeconds}`}
          role="button"
          tabIndex={0}
          className="absolute bottom-4 z-40 size-2 -translate-x-1/2 rotate-45 border border-accent-700 bg-accent-100 outline-none focus-visible:ring-1 focus-visible:ring-accent-500"
          style={{ left: timeToPx(scale, timeSeconds) }}
          aria-label={t`关键帧 ${formatMillisecondTimecode(timeSeconds)} ${propertyCount} 个属性`}
          onPointerDown={(event) => {
            event.preventDefault();
            event.stopPropagation();
          }}
          onClick={(event) => {
            event.preventDefault();
            event.stopPropagation();
            onSeek(clip.placement.start + timeSeconds);
          }}
          onKeyDown={(event) => {
            if (event.key !== 'Enter' && event.key !== ' ') return;
            event.preventDefault();
            event.stopPropagation();
            onSeek(clip.placement.start + timeSeconds);
          }}
        />
      )) : null}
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
      {primary && !readOnly && editTool === 'selection' ? (
        <>
          <span
            role="separator"
            tabIndex={0}
            aria-label={t`裁切片段起点`}
            className={cn(
              'absolute inset-y-0 left-0 z-10 w-2 cursor-ew-resize border-l-2 border-accent-500 bg-accent-100/20 outline-none focus-visible:ring-2 focus-visible:ring-accent-600',
              selectedEditPoint === 'start' && 'bg-accent-200/70 ring-2 ring-inset ring-accent-600',
            )}
            onFocus={() => onSelectEditPoint('start')}
            onPointerDown={(event) => beginGesture(event, 'start')}
            onPointerMove={updateGesture}
            onPointerUp={finishGesture}
          />
          <span
            role="separator"
            tabIndex={0}
            aria-label={t`裁切片段终点`}
            className={cn(
              'absolute inset-y-0 right-0 z-10 w-2 cursor-ew-resize border-r-2 border-accent-500 bg-accent-100/20 outline-none focus-visible:ring-2 focus-visible:ring-accent-600',
              selectedEditPoint === 'end' && 'bg-accent-200/70 ring-2 ring-inset ring-accent-600',
            )}
            onFocus={() => onSelectEditPoint('end')}
            onPointerDown={(event) => beginGesture(event, 'end')}
            onPointerMove={updateGesture}
            onPointerUp={finishGesture}
          />
        </>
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
