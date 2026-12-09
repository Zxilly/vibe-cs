import { t } from '@lingui/core/macro';
import { memo, useMemo } from 'react';
import type { RefObject } from 'react';

import { cn } from '../../../design/primitives';
import { formatMillisecondTimecode, timeToPx, type TimeScale } from '../../../design/timeline/timeScale';
import type { EditorMarker, TimelineClip, TimelineClipMaterializationState } from '../../../shared/desktop/dto';
import type { TimelineClipChange } from '../timelineChangeProjection';
import { timelineClipStripLabel, type TimelineClipCompactLabel } from '../timelineClipLabel';
import {
  canRateStretchTimelineClip,
  canSlipTimelineClip,
  clipLocalTimeAtSourceTime,
} from '../timelineInteraction';
import { resolveTimelineMaterial } from '../timelineMaterial';
import type { TimelineEditTool } from '../TimelineToolStrip';
import { timelineClipMaterialState } from './helpers';
import { TimelineClipCellMedia } from './TimelineClipCellMedia';
import {
  TimelineClipStatusBadges,
  TimelineClipTrimHandles,
  TimelineDerivedAudioClipCell,
} from './TimelineClipCellOverlays';
import { TimelineClipChangeOverlay } from './TimelineReviewOverlays';
import { TimelineSpeedBand } from './TimelineSpeedBand';
import { TimelineTransitionControls } from './TimelineTransitionControls';
import type {
  RenderedTrack,
  SelectedTimelineTransition,
  TimelineClipReplaceMode,
  TimelineDisplaySettings,
  TimelineSnapPoint,
} from './types';
import { useClipCellGesture } from './useClipCellGesture';

export interface TimelineClipCellProps {
  readonly clip: TimelineClip;
  /** What the name strip collapses to when the name does not fit. */
  readonly compactLabel: TimelineClipCompactLabel;
  readonly kind: RenderedTrack['kind'];
  readonly derivedAudio: boolean;
  readonly selected: boolean;
  readonly primary: boolean;
  readonly selectedTransition: SelectedTimelineTransition | null;
  readonly selectedEditPoint: 'start' | 'end' | null;
  readonly displaySettings: TimelineDisplaySettings;
  readonly repeatedFrames: boolean;
  readonly deliveryState?: TimelineClipMaterializationState | undefined;
  readonly sourceMarkers: readonly EditorMarker[];
  readonly outOfSyncFrames: number;
  readonly editTool: TimelineEditTool;
  readonly storyTrack: boolean;
  readonly canSlide: boolean;
  readonly scale: TimeScale;
  readonly fps: number;
  readonly readOnly: boolean;
  readonly razorEnabled: boolean;
  readonly gainReadOnly: boolean;
  readonly trackHeight: number;
  readonly thumbnailWindowStartPx: number;
  readonly thumbnailWindowEndPx: number;
  readonly localTime: number;
  readonly change: TimelineClipChange | null;
  readonly onSelect: (additive: boolean, range: boolean) => void;
  readonly onSelectTransition: (channel: 'video' | 'audio', edge: 'in' | 'out') => void;
  readonly onSelectEditPoint: (edge: 'start' | 'end') => void;
  readonly onCrossTrackPreview: (candidateTrackId: string | null) => string | null;
  readonly onMoveCrossTrack: (targetTrackId: string, start: number) => boolean;
  readonly onPromote: () => void;
  readonly onInspect: () => void;
  readonly onRestoreSync: () => void;
  readonly onSeek: (seconds: number) => void;
  /** A plain click on the clip, with no drag: the playhead follows the selection. */
  readonly onSeekInto: (time: number) => void;
  readonly onRazor: (time: number, allTracks: boolean, followLinkedClips: boolean) => void;
  readonly onTrackSelect: (time: number, direction: 'forward' | 'backward', allTracks: boolean) => void;
  readonly onReplace: (clip: TimelineClip, mode: TimelineClipReplaceMode) => boolean;
  readonly snapPoints: readonly TimelineSnapPoint[];
  readonly snapThresholdSeconds: number;
  readonly onSnapChange: (time: number | null) => void;
  readonly scrollLeftRef: RefObject<number>;
  readonly onDragAutoScroll: (clientX: number | null, onScroll?: (scrollLeft: number) => void) => void;
  readonly onPreviewSlip: (requestedSourceDelta: number) => TimelineClip;
  readonly onPreviewRipple: (edge: 'start' | 'end', timelineTime: number) => TimelineClip;
  readonly onPreviewRateStretch: (edge: 'start' | 'end', timelineTime: number) => TimelineClip;
  readonly onPreviewSlide: (timelineTime: number) => TimelineClip;
  readonly onPreviewTransition: (clip: TimelineClip) => void;
  readonly onStopTransport: () => void;
  readonly onClearPreview: () => void;
}

export const TimelineClipCell = memo(function TimelineClipCell({
  clip,
  compactLabel,
  kind,
  derivedAudio,
  selected,
  primary,
  selectedTransition,
  selectedEditPoint,
  displaySettings,
  repeatedFrames,
  deliveryState,
  sourceMarkers,
  outOfSyncFrames,
  editTool,
  storyTrack,
  canSlide,
  scale,
  fps,
  readOnly,
  razorEnabled,
  gainReadOnly,
  trackHeight,
  thumbnailWindowStartPx,
  thumbnailWindowEndPx,
  localTime,
  change,
  onSelect,
  onSelectTransition,
  onSelectEditPoint,
  onCrossTrackPreview,
  onMoveCrossTrack,
  onPromote,
  onInspect,
  onRestoreSync,
  onSeek,
  onSeekInto,
  onRazor,
  onTrackSelect,
  onReplace,
  snapPoints,
  snapThresholdSeconds,
  onSnapChange,
  scrollLeftRef,
  onDragAutoScroll,
  onPreviewSlip,
  onPreviewRipple,
  onPreviewRateStretch,
  onPreviewSlide,
  onPreviewTransition,
  onStopTransport,
  onClearPreview,
}: TimelineClipCellProps) {
  const resolvedMaterial = resolveTimelineMaterial(clip.material, clip.placement);
  const material = {
    ...resolvedMaterial,
    state: timelineClipMaterialState(clip, deliveryState),
  };
  const enabledEffectCount = clip.effects.filter((effect) => effect.enabled).length;
  const keyframeGroups = useMemo(() => {
    const groups = new Map<number, number>();
    for (const keyframe of clip.keyframes) groups.set(keyframe.time, (groups.get(keyframe.time) ?? 0) + 1);
    return [...groups.entries()]
      .map(([timeSeconds, propertyCount]) => ({ timeSeconds, propertyCount }))
      .toSorted((left, right) => left.timeSeconds - right.timeSeconds);
  }, [clip.keyframes]);
  const clipMarkers = sourceMarkers.flatMap((marker) => {
    const markerEnd = marker.time + marker.duration;
    if (markerEnd < clip.placement.source_in - 1e-6 || marker.time > clip.placement.source_out + 1e-6) return [];
    const start = clipLocalTimeAtSourceTime(clip, Math.max(marker.time, clip.placement.source_in));
    const end = clipLocalTimeAtSourceTime(clip, Math.min(markerEnd, clip.placement.source_out));
    return [{ marker, start: Math.min(start, end), duration: Math.abs(end - start) }];
  });
  const canSlip = kind !== 'text' && kind !== 'caption' && canSlipTimelineClip(clip, fps);
  const canRateStretch = kind !== 'text' && kind !== 'caption' && canRateStretchTimelineClip(clip);
  const {
    visualClip,
    lastGestureWasDragRef,
    slipDelta,
    slideDelta,
    rateStretching,
    beginGesture,
    updateGesture,
    finishGesture,
    cancelGesture,
    handleClipPointerDown,
    handleClipKeyDown,
  } = useClipCellGesture({
    clip,
    selected,
    canSlip,
    canSlide,
    canRateStretch,
    scale,
    fps,
    readOnly,
    editTool,
    razorEnabled,
    localTime,
    snapPoints,
    snapThresholdSeconds,
    scrollLeftRef,
    onSelect,
    onCrossTrackPreview,
    onMoveCrossTrack,
    onSeek,
    onSeekInto,
    onRazor,
    onTrackSelect,
    onReplace,
    onSnapChange,
    onDragAutoScroll,
    onPreviewSlip,
    onPreviewRipple,
    onPreviewRateStretch,
    onPreviewSlide,
    onStopTransport,
    onClearPreview,
  });

  if (derivedAudio) {
    return (
      <TimelineDerivedAudioClipCell
        clip={clip}
        scale={scale}
        change={change}
        displaySettings={displaySettings}
        trackHeight={trackHeight}
        gainReadOnly={gainReadOnly}
        selected={selected}
        localTime={localTime}
        fps={fps}
        selectedTransition={selectedTransition}
        scrollLeftRef={scrollLeftRef}
        onSelect={onSelect}
        onSelectTransition={onSelectTransition}
        onInspect={onInspect}
        onPreviewTransition={onPreviewTransition}
        onClearPreview={onClearPreview}
        onStopTransport={onStopTransport}
        onDragAutoScroll={onDragAutoScroll}
        onReplace={onReplace}
      />
    );
  }

  const visualLeft = timeToPx(scale, visualClip.placement.start);
  const visualWidth = Math.max(2, timeToPx(scale, visualClip.placement.duration));
  const stripLabel = timelineClipStripLabel(clip, compactLabel, visualWidth);

  return (
    <button
      type="button"
      className={cn(
        'group/timeline-clip absolute inset-y-0.5 touch-none select-none overflow-hidden rounded-sm border text-left transition-colors outline-none',
        selected
          ? material.state === 'stale'
            ? 'z-20 border-accent bg-warn-surface/75'
            : kind === 'audio' && material.streamAssetId !== null
              ? 'z-20 border-accent bg-ok-surface/70'
              : material.streamAssetId !== null
                ? 'z-20 border-accent bg-accent-100'
                : 'z-20 border-accent bg-neutral-100'
          : material.state === 'stale'
            ? 'border-warn-border bg-warn-surface/75'
            : kind === 'audio'
              ? material.streamAssetId !== null
                ? 'border-ok-border bg-ok-surface/70'
                : 'border-dashed border-neutral-400 bg-surface'
              : kind === 'video' && material.streamAssetId !== null
                ? 'border-accent-400 bg-accent-100'
                : 'border-dashed border-neutral-400 bg-neutral-100',
        !clip.placement.enabled && 'opacity-55',
        change?.kind === 'added' && 'border-t-2 border-t-ok',
        change?.kind === 'modified' && 'border-t-2 border-t-accent-500',
        selected && "after:pointer-events-none after:absolute after:inset-0 after:z-50 after:rounded-sm after:border-2 after:border-accent after:content-['']",
        editTool === 'track_forward' && 'cursor-e-resize',
        editTool === 'track_backward' && 'cursor-w-resize',
        editTool === 'razor' && razorEnabled && 'cursor-crosshair',
        editTool === 'razor' && !razorEnabled && 'cursor-not-allowed',
        editTool === 'ripple' && 'cursor-ew-resize',
        editTool === 'slip' && canSlip && 'cursor-ew-resize',
        editTool === 'slip' && !canSlip && 'cursor-not-allowed',
        editTool === 'slide' && canSlide && 'cursor-ew-resize',
        editTool === 'slide' && !canSlide && 'cursor-not-allowed',
      )}
      style={{ left: visualLeft, width: visualWidth }}
      aria-disabled={editTool === 'razor'
        ? !razorEnabled
        : editTool === 'track_forward' || editTool === 'track_backward' ? false : readOnly}
      onClick={(event) => {
        if (editTool === 'razor' || editTool === 'track_forward' || editTool === 'track_backward') return;
        if (event.detail === 0) onSelect(event.ctrlKey || event.metaKey, event.shiftKey);
        else if (selected && !lastGestureWasDragRef.current) onPromote();
      }}
      onDoubleClick={(event) => {
        if (editTool === 'razor' || editTool === 'track_forward' || editTool === 'track_backward') {
          event.preventDefault();
          event.stopPropagation();
          return;
        }
        onInspect();
      }}
      onPointerDown={handleClipPointerDown}
      onPointerMove={updateGesture}
      onPointerUp={finishGesture}
      onPointerCancel={cancelGesture}
      onKeyDown={handleClipKeyDown}
      aria-label={`${clip.name} ${clip.placement.duration.toFixed(1)}s · ${clip.text !== null ? t`已生成` : material.state === 'recorded' ? t`已录制` : material.state === 'stale' ? t`需要重录` : t`未录制`}`}
      data-timeline-clip-id={clip.id}
      data-clip-material-state={material.state}
      data-source-in={visualClip.placement.source_in}
      data-source-out={visualClip.placement.source_out}
      data-clip-speed={visualClip.placement.speed}
      title={`${clip.name} · ${formatMillisecondTimecode(clip.placement.duration)} · ${material.state === 'recorded' ? t`已录制` : material.state === 'stale' ? t`需要重录` : t`未录制`}`}
    >
      <TimelineClipCellMedia
        clip={clip}
        visualClip={visualClip}
        visualLeft={visualLeft}
        visualWidth={visualWidth}
        kind={kind}
        streamAssetId={material.streamAssetId}
        displaySettings={displaySettings}
        change={change}
        trackHeight={trackHeight}
        gainReadOnly={gainReadOnly}
        selected={selected}
        localTime={localTime}
        fps={fps}
        scale={scale}
        selectedTransition={selectedTransition}
        thumbnailWindowStartPx={thumbnailWindowStartPx}
        thumbnailWindowEndPx={thumbnailWindowEndPx}
        scrollLeftRef={scrollLeftRef}
        onSelect={onSelect}
        onSelectTransition={onSelectTransition}
        onInspect={onInspect}
        onPreviewTransition={onPreviewTransition}
        onClearPreview={onClearPreview}
        onStopTransport={onStopTransport}
        onDragAutoScroll={onDragAutoScroll}
        onReplace={onReplace}
      />
      {change === null ? null : <TimelineClipChangeOverlay change={change} clip={visualClip} scale={scale} />}
      {kind === 'video' ? (
        <TimelineTransitionControls
          clip={clip}
          channel="video"
          scale={scale}
          fps={fps}
          readOnly={readOnly}
          selected={selected}
          selectedEdge={selectedTransition?.channel === 'video' ? selectedTransition.edge : null}
          onSelect={() => onSelect(false, false)}
          onSelectTransition={(edge) => onSelectTransition('video', edge)}
          onInspect={onInspect}
          onPreview={onPreviewTransition}
          onClearPreview={onClearPreview}
          onStopTransport={onStopTransport}
          scrollLeftRef={scrollLeftRef}
          onDragAutoScroll={onDragAutoScroll}
          onReplace={(replacement) => onReplace(replacement, 'transition')}
        />
      ) : null}
      <TimelineClipStatusBadges
        clip={clip}
        visualClip={visualClip}
        kind={kind}
        scale={scale}
        readOnly={readOnly}
        outOfSyncFrames={outOfSyncFrames}
        enabledEffectCount={enabledEffectCount}
        slipDelta={slipDelta}
        rateStretching={rateStretching}
        slideDelta={slideDelta}
        displayKeyframes={displaySettings.keyframes}
        keyframeGroups={keyframeGroups}
        clipMarkers={clipMarkers}
        repeatedFrames={repeatedFrames}
        onRestoreSync={onRestoreSync}
        onSeek={onSeek}
      />
      <TimelineSpeedBand
        clip={visualClip}
        scale={scale}
        fps={fps}
        interactive={selected && primary && !readOnly}
        onCommit={(replacement) => onReplace(replacement, 'speed_remap')}
      />
      {displaySettings.names && stripLabel !== null ? <span className={cn(
        'absolute inset-x-0 bottom-0 h-[18px] truncate px-1 py-px text-xs transition-colors',
        selected
          ? 'bg-accent font-medium text-on-accent'
          : material.state === 'stale'
            ? 'bg-warn-surface text-warn-text'
            : kind === 'video'
              ? material.streamAssetId !== null
                ? 'bg-accent-200/95 font-medium text-accent-900'
                : 'bg-neutral-200/95 text-neutral-700'
              : material.streamAssetId !== null
                ? 'bg-ok-surface/95 text-ok-text'
                : 'bg-neutral-100/95 text-neutral-700',
      )}>{stripLabel}</span> : null}
      <TimelineClipTrimHandles
        clip={clip}
        primary={primary}
        readOnly={readOnly}
        editTool={editTool}
        canRateStretch={canRateStretch}
        storyTrack={storyTrack}
        fps={fps}
        selectedEditPoint={selectedEditPoint}
        onSelectEditPoint={onSelectEditPoint}
        beginGesture={beginGesture}
        updateGesture={updateGesture}
        finishGesture={finishGesture}
        onPreviewRateStretch={onPreviewRateStretch}
        onClearPreview={onClearPreview}
        onReplace={onReplace}
      />
    </button>
  );
}, (previous, next) => previous.clip === next.clip
  && previous.kind === next.kind
  && previous.derivedAudio === next.derivedAudio
  && previous.selected === next.selected
  && previous.primary === next.primary
  && previous.selectedTransition === next.selectedTransition
  && previous.displaySettings === next.displaySettings
  && previous.repeatedFrames === next.repeatedFrames
  && previous.selectedEditPoint === next.selectedEditPoint
  && previous.deliveryState === next.deliveryState
  && previous.sourceMarkers === next.sourceMarkers
  && previous.outOfSyncFrames === next.outOfSyncFrames
  && previous.editTool === next.editTool
  && previous.storyTrack === next.storyTrack
  && previous.canSlide === next.canSlide
  && previous.scale.pixelsPerSecond === next.scale.pixelsPerSecond
  && previous.fps === next.fps
  && previous.readOnly === next.readOnly
  && previous.gainReadOnly === next.gainReadOnly
  && previous.trackHeight === next.trackHeight
  && previous.thumbnailWindowStartPx === next.thumbnailWindowStartPx
  && previous.thumbnailWindowEndPx === next.thumbnailWindowEndPx
  && previous.localTime === next.localTime
  && previous.change === next.change
  && previous.snapPoints === next.snapPoints
  && previous.snapThresholdSeconds === next.snapThresholdSeconds);
