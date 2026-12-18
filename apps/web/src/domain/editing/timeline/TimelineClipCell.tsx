import { useCameraEditor } from '../CameraEditor';
import { t } from '@lingui/core/macro';
import { memo, useMemo, useState } from 'react';
import type { RefObject } from 'react';

import { cn } from '../../../design/primitives';
import { formatMillisecondTimecode, timeToPx, type TimeScale } from '../../../design/timeline/timeScale';
import type { EditorMarker, TimelineClip, TimelineClipMaterializationState } from '../../../shared/desktop/dto';
import { cameraStyleLabel } from '../cameraStyleLabel';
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
  TimelineKeyframeDragReadout,
  type TimelineKeyframeDragState,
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
import { TimelineClipDragReadout } from './TimelineClipDragReadout';

const CLIP_LABEL_BAND_PX = 18;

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
  readonly storyClips: readonly TimelineClip[] | null;
  readonly selectedClipIds: ReadonlySet<string>;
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
  storyClips,
  selectedClipIds,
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
  const [selectedKeyframeTime, setSelectedKeyframeTime] = useState<number | null>(null);
  const [keyframeDrag, setKeyframeDrag] = useState<TimelineKeyframeDragState | null>(null);
  const keyframeGroups = useMemo(() => {
    const groups = new Map<number, { readonly keyId: string; count: number }>();
    for (const keyframe of clip.keyframes) {
      const existing = groups.get(keyframe.time);
      if (existing === undefined) {
        groups.set(keyframe.time, { keyId: keyframe.id, count: 1 });
      } else {
        existing.count += 1;
      }
    }
    return [...groups.entries()]
      .map(([timeSeconds, group]) => ({ keyId: group.keyId, timeSeconds, propertyCount: group.count }))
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
    dragFeedback,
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
        compactLabel={compactLabel}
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
  const stripLabel = kind === 'caption' || kind === 'text'
    ? clip.name
    : timelineClipStripLabel(clip, compactLabel, kind === 'audio' ? visualWidth - 8 : visualWidth);
  const labelBand = displaySettings.names && stripLabel !== null;
  const solidVisual = clip.capture_intent !== null || material.streamAssetId !== null || kind !== 'video' || clip.material.kind === 'sequence';
  const filmstrip = kind === 'video'
    && (material.streamAssetId !== null || clip.capture_intent !== null)
    && displaySettings.thumbnailMode === 'frames'
    && trackHeight >= 48;
  const compactPlanned = !filmstrip && kind === 'video' && visualWidth < 48;

  return (
    <>
    {dragFeedback && <TimelineClipDragReadout feedback={dragFeedback} clip={clip} storyClips={storyClips}
      selectedClipIds={selectedClipIds} scale={scale} left={visualLeft} width={visualWidth} />}
    {keyframeDrag && <TimelineKeyframeDragReadout drag={keyframeDrag} scale={scale} clipLeft={visualLeft} />}
    <button
      type="button"
      className={cn(
        'group/timeline-clip absolute inset-y-0.5 touch-none select-none overflow-hidden rounded-md border text-left transition-colors outline-none',
        selected && 'z-20 border-accent ring-1 ring-accent/30',
        material.state === 'stale' && clip.capture_intent === null
          ? cn('bg-warn-surface/75', !selected && 'border-warn-border hover:border-warn')
          : kind === 'audio'
            ? material.streamAssetId !== null
              ? cn('bg-accent-600/80', !selected && 'border-accent-600 hover:border-accent-800')
              : cn('bg-neutral-100', !selected && 'border-neutral-300 hover:border-neutral-500')
            : solidVisual
              ? cn('bg-accent-100', !selected && 'border-accent-400 hover:border-accent-600')
              : cn('bg-accent-100/50', !selected && 'border-accent-300 hover:border-accent-500'),
        !clip.placement.enabled && 'opacity-55',
        change?.kind === 'added' && 'border-t-2 border-t-ok',
        change?.kind === 'modified' && 'border-t-2 border-t-accent-500',
        selected && "after:pointer-events-none after:absolute after:inset-0 after:z-50 after:rounded-md after:border-2 after:border-accent after:content-['']",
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
      onPointerDown={(event) => {
        setSelectedKeyframeTime(null);
        handleClipPointerDown(event);
      }}
      onPointerMove={updateGesture}
      onPointerUp={finishGesture}
      onPointerCancel={cancelGesture}
      onKeyDown={handleClipKeyDown}
      aria-label={`${clip.name} ${clip.placement.duration.toFixed(1)}s · ${clip.text !== null ? t`已生成` : material.state === 'recorded' ? t`已录制` : material.state === 'stale' ? t`需要重录` : t`未录制`}`}
      aria-pressed={selected}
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
        bodyTop={labelBand && !filmstrip && kind !== 'audio' ? CLIP_LABEL_BAND_PX : 0}
        statusLabel={clip.capture_intent ? cameraStyleLabel(clip.capture_intent.camera_style) : material.state === 'stale' ? t`需要重录` : t`未录制`}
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
      {clip.capture_intent?.camera_style === 'free' && clip.capture_intent.camera_keys.length > 0 && (
        <CameraMarkers
          clip={visualClip}
          scale={scale}
          onSelect={() => onSelect(false, false)}
          onSeek={onSeek}
        />
      )}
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
        fps={fps}
        readOnly={readOnly}
        localTime={localTime}
        outOfSyncFrames={outOfSyncFrames}
        enabledEffectCount={enabledEffectCount}
        slipDelta={slipDelta}
        rateStretching={rateStretching}
        slideDelta={slideDelta}
        displayKeyframes={displaySettings.keyframes}
        keyframeGroups={keyframeGroups}
        selectedKeyframeTime={selected ? selectedKeyframeTime : null}
        keyframeDrag={keyframeDrag}
        snapPoints={snapPoints}
        snapThresholdSeconds={snapThresholdSeconds}
        scrollLeftRef={scrollLeftRef}
        clipMarkers={clipMarkers}
        repeatedFrames={repeatedFrames}
        onSelect={onSelect}
        onSelectKeyframeTime={setSelectedKeyframeTime}
        onKeyframeDragChange={setKeyframeDrag}
        onSnapChange={onSnapChange}
        onDragAutoScroll={onDragAutoScroll}
        onReplace={onReplace}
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
      {labelBand ? <span
        className={cn(
          'pointer-events-none absolute z-10 truncate text-xs transition-colors',
          filmstrip
            ? 'inset-x-0 top-0 border-b px-1.5 font-medium leading-[17px]'
            : kind === 'audio'
              ? 'left-1 top-1 max-w-[calc(100%-8px)] rounded-sm border px-1.5 font-medium leading-4'
              : compactPlanned
              ? 'inset-0 grid place-items-center px-0.5'
              : 'inset-x-0 top-0 border-b px-1 leading-[17px]',
          selected
            ? 'border-accent bg-accent font-medium text-on-accent'
            : material.state === 'stale' && clip.capture_intent === null
              ? 'border-warn-border bg-warn-surface text-warn-text'
              : filmstrip
                ? 'border-media-divider bg-media/95 text-on-media'
                : kind === 'audio'
                  ? material.streamAssetId !== null ? 'border-ok-border bg-ok-surface/95 text-ok-text' : 'border-neutral-300 bg-neutral-200 text-neutral-700'
                  : solidVisual
                    ? 'border-accent-300 bg-accent-200 font-medium text-accent-900'
                    : 'border-accent-200 bg-accent-200/60 text-accent-800',
        )}
        style={kind === 'audio' || compactPlanned ? undefined : { height: CLIP_LABEL_BAND_PX }}
        data-timeline-clip-label
      >{stripLabel}</span> : null}
      <TimelineClipTrimHandles
        clip={clip}
        widthPx={visualWidth}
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
    </>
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
  && previous.storyClips === next.storyClips
  && previous.selectedClipIds === next.selectedClipIds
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

const FALLBACK_DEMO_TICK_RATE = 64;

function CameraMarkers({
  clip,
  scale,
  onSelect,
  onSeek,
}: {
  readonly clip: TimelineClip;
  readonly scale: TimeScale;
  readonly onSelect: () => void;
  readonly onSeek: (seconds: number) => void;
}) {
  const editor = useCameraEditor(clip.id);
  const intent = clip.capture_intent;
  if (intent === null) return null;

  const fallbackStartTick = Math.max(0, Math.round(intent.start_tick - intent.pre_roll_seconds * FALLBACK_DEMO_TICK_RATE));
  const markers = editor !== null && editor.hasPreview
    ? editor.visible.map((key) => ({
        tick: key.tick,
        localSeconds: editor.local(key.tick),
        active: editor.exact?.tick === key.tick,
        jump: () => {
          onSelect();
          editor.go(key.tick);
        },
      }))
    : intent.camera_keys
        .filter((key) => {
          const seconds = (key.tick - fallbackStartTick) / FALLBACK_DEMO_TICK_RATE;
          return seconds >= clip.placement.source_in - 1e-6 && seconds <= clip.placement.source_out + 1e-6;
        })
        .map((key) => {
          const localSeconds = clipLocalTimeAtSourceTime(clip, (key.tick - fallbackStartTick) / FALLBACK_DEMO_TICK_RATE);
          return {
            tick: key.tick,
            localSeconds,
            active: false,
            jump: () => {
              onSelect();
              onSeek(clip.placement.start + localSeconds);
            },
          };
        });

  return markers.map((marker) => (
    <span
      key={marker.tick}
      role="button"
      tabIndex={0}
      data-camera-key={marker.tick}
      data-camera-key-active={marker.active ? 'true' : undefined}
      aria-label={t`机位关键帧 Tick ${marker.tick}`}
      title={t`跳转到机位关键帧 Tick ${marker.tick}`}
      className={cn(
        'absolute bottom-1 z-40 size-2.5 -translate-x-1/2 rotate-45 cursor-pointer border outline-none transition-transform hover:scale-125 focus-visible:ring-1 focus-visible:ring-accent-500',
        marker.active
          ? 'border-accent-700 bg-accent text-on-accent'
          : 'border-accent-700 bg-surface hover:bg-accent-100',
      )}
      style={{ left: Math.max(5, timeToPx(scale, marker.localSeconds)) }}
      onPointerDown={(event) => {
        event.preventDefault();
        event.stopPropagation();
      }}
      onClick={(event) => {
        event.preventDefault();
        event.stopPropagation();
        marker.jump();
      }}
      onKeyDown={(event) => {
        if (event.key !== 'Enter' && event.key !== ' ') return;
        event.preventDefault();
        event.stopPropagation();
        marker.jump();
      }}
    />
  ));
}
