import { t } from '@lingui/core/macro';
import { memo, useMemo, useRef, useState } from 'react';
import type { DragEvent as ReactDragEvent, RefObject } from 'react';

import { cn } from '../../../design/primitives';
import type { TimeScale } from '../../../design/timeline/timeScale';
import type {
  EditorMarker,
  TimelineClip,
  TimelineClipMaterializationState,
  TimelineTrack,
} from '../../../shared/desktop/dto';
import { clipLocalTimeAtTimeline } from '../keyframeEditing';
import type { ProjectMediaDragPayload } from '../mediaDrag';
import type { TimelineClipChange } from '../timelineChangeProjection';
import { timelineClipCompactLabels } from '../timelineClipLabel';
import { repeatedFrameClipIds, timelineThroughEditCuts } from '../timelineDisplayEvidence';
import type { TimelineGap } from '../timelineGaps';
import type { TimelineRollingPreview, TimelineSlidePreview } from '../timelineInteraction';
import type { TimelineEditTool } from '../TimelineToolStrip';
import type { TrackAudioProperty } from '../trackAudioEditing';
import { rollingEditPoints, slideEditTriples, timelineClipsEqual } from './helpers';
import { TimelineClipCell } from './TimelineClipCell';
import { TimelineRollingHandle } from './TimelineRollingHandle';
import { TimelineTrackAutomation } from './TimelineTrackAudio';
import { TimelineTrackHead } from './TimelineTrackHead';
import { TimelineTrackLaneOverlays } from './TimelineTrackLaneOverlays';
import { resolveTrackClipReplace } from './timelineTrackReplace';
import {
  MAX_TRACK_HEIGHT,
  MIN_TRACK_HEIGHT,
  type RenderedTrack,
  type SelectedTimelineGap,
  type SelectedTimelineTransition,
  type TimelineDisplaySettings,
  type TimelineSnapPoint,
} from './types';
import { useTrackRowPreviews } from './useTrackRowPreviews';

export interface TimelineTrackRowProps {
  readonly simpleMode?: boolean | undefined;
  readonly track: RenderedTrack;
  readonly scale: TimeScale;
  readonly contentWidth: number;
  readonly thumbnailWindowStartPx: number;
  readonly thumbnailWindowEndPx: number;
  readonly selectedClipId: string | null;
  readonly selectedClipIds: ReadonlySet<string>;
  readonly selectedTransition: SelectedTimelineTransition | null;
  readonly selectedGap: SelectedTimelineGap | null;
  readonly displaySettings: TimelineDisplaySettings;
  readonly selectedEditPoint: { readonly clipId: string; readonly edge: 'start' | 'end' } | null;
  readonly deliveryStateByClipId: ReadonlyMap<string, TimelineClipMaterializationState>;
  readonly sourceMarkersByAssetId: ReadonlyMap<string, readonly EditorMarker[]>;
  readonly outOfSyncFramesByClipId: ReadonlyMap<string, number>;
  readonly editTool: TimelineEditTool;
  readonly fps: number;
  readonly readOnly: boolean;
  readonly onSelectClip: (clipId: string, additive?: boolean, range?: boolean) => void;
  readonly onSelectTransition: (transition: SelectedTimelineTransition | null) => void;
  readonly onSelectGap: (gap: TimelineGap) => void;
  readonly onSelectEditPoint: (clipId: string, edge: 'start' | 'end') => void;
  readonly onPromoteClip: (clipId: string) => void;
  readonly onInspectClip: (clipId: string) => void;
  readonly onRestoreClipSync: (clipId: string) => void;
  readonly onSeek: (seconds: number) => void;
  readonly onSeekIntoClip: (clip: TimelineClip, time: number) => void;
  readonly onRazor: (time: number, allTracks: boolean, followLinkedClips: boolean) => void;
  readonly onTrackSelect: (time: number, direction: 'forward' | 'backward', allTracks: boolean) => void;
  readonly onReplaceClip: (clip: TimelineClip) => void;
  readonly onReplaceTrack: (track: TimelineTrack) => void;
  readonly onReplaceTrackClips: (trackId: string, clips: readonly TimelineClip[]) => void;
  readonly onRemoveTrack: (trackId: string) => void;
  readonly storyTrackId: string;
  readonly changeByClipId: ReadonlyMap<string, TimelineClipChange>;
  readonly ghostChanges: readonly TimelineClipChange[];
  readonly snapPoints: readonly TimelineSnapPoint[];
  readonly snapThresholdSeconds: number;
  readonly onSnapChange: (time: number | null) => void;
  readonly nonStoryTrackIds: readonly string[];
  readonly onReorderTrack: (trackId: string, direction: -1 | 1) => void;
  readonly targetTrackIds: ReadonlySet<string>;
  readonly syncLocked: boolean;
  readonly crossTrackTargeted: boolean;
  readonly timelineTimeSeconds: number;
  readonly onTargetTrack: (trackId: string, kind: TimelineTrack['kind']) => void;
  readonly onToggleSyncLock: (trackId: string, kind: TimelineTrack['kind'], allOfKind: boolean) => void;
  readonly onCrossTrackPreview: (candidateTrackId: string | null) => string | null;
  readonly onMoveCrossTrack: (targetTrackId: string, clipId: string, start: number) => boolean;
  readonly height: number;
  readonly collapsed: boolean;
  readonly onHeightChange: (height: number) => void;
  readonly onToggleCollapse: () => void;
  readonly scrollLeftRef: RefObject<number>;
  readonly onDragAutoScroll: (clientX: number | null, onScroll?: (scrollLeft: number) => void) => void;
  readonly selectedTrackGroups: readonly { readonly track: TimelineTrack; readonly clips: readonly TimelineClip[] }[];
  readonly onReplaceTrackClipGroups: (groups: readonly { readonly trackId: string; readonly clips: readonly TimelineClip[] }[]) => void;
  readonly onPreviewClips: (clips: readonly TimelineClip[]) => void;
  readonly onPreviewRollingEdit: (preview: TimelineRollingPreview | null) => void;
  readonly onPreviewSlideEdit: (preview: TimelineSlidePreview | null) => void;
  readonly onStopTransport: () => void;
  readonly onPreviewDuration: (clips: readonly TimelineClip[] | null) => void;
  readonly mediaDropPreview: (ProjectMediaDragPayload & {
    readonly timeSeconds: number;
    readonly mode: 'insert' | 'overwrite';
  }) | null;
  readonly selectedTrimModeEditKeys: ReadonlySet<string>;
  readonly trimModeActive: boolean;
  readonly onToggleTrimModeEdit: (leftClipId: string, rightClipId: string, editTime: number) => void;
  readonly onMediaDragOver: (event: ReactDragEvent<HTMLDivElement>) => void;
  readonly onMediaDragLeave: (event: ReactDragEvent<HTMLDivElement>) => void;
  readonly onMediaDrop: (event: ReactDragEvent<HTMLDivElement>) => void;
}

export const TimelineTrackRow = memo(function TimelineTrackRow({
  simpleMode = false,
  track,
  scale,
  contentWidth,
  thumbnailWindowStartPx,
  thumbnailWindowEndPx,
  selectedClipId,
  selectedClipIds,
  selectedTransition,
  selectedGap,
  displaySettings,
  selectedEditPoint,
  deliveryStateByClipId,
  sourceMarkersByAssetId,
  outOfSyncFramesByClipId,
  editTool,
  fps,
  readOnly,
  onSelectClip,
  onSelectTransition,
  onSelectGap,
  onSelectEditPoint,
  onPromoteClip,
  onInspectClip,
  onRestoreClipSync,
  onSeek,
  onSeekIntoClip,
  onRazor,
  onTrackSelect,
  onReplaceClip,
  onReplaceTrack,
  onReplaceTrackClips,
  onRemoveTrack,
  storyTrackId,
  changeByClipId,
  ghostChanges,
  snapPoints,
  snapThresholdSeconds,
  onSnapChange,
  nonStoryTrackIds,
  onReorderTrack,
  targetTrackIds,
  syncLocked,
  crossTrackTargeted,
  timelineTimeSeconds,
  onTargetTrack,
  onToggleSyncLock,
  onCrossTrackPreview,
  onMoveCrossTrack,
  height,
  collapsed,
  onHeightChange,
  onToggleCollapse,
  scrollLeftRef,
  onDragAutoScroll,
  selectedTrackGroups,
  onReplaceTrackClipGroups,
  onPreviewClips,
  onPreviewRollingEdit,
  onPreviewSlideEdit,
  onStopTransport,
  onPreviewDuration,
  mediaDropPreview,
  selectedTrimModeEditKeys,
  trimModeActive,
  onToggleTrimModeEdit,
  onMediaDragOver,
  onMediaDragLeave,
  onMediaDrop,
}: TimelineTrackRowProps) {
  const nonStoryIndex = nonStoryTrackIds.indexOf(track.track.id);
  const resizeGesture = useRef<{ readonly pointerId: number; readonly clientY: number; readonly height: number } | null>(null);
  const [automationProperty, setAutomationProperty] = useState<TrackAudioProperty>('volume');

  const commitTrackClips = (clips: readonly TimelineClip[]): boolean => {
    if (timelineClipsEqual(track.track.clips, clips)) return false;
    onReplaceTrackClips(track.track.id, clips);
    return true;
  };
  const commitTrackClipGroups = (
    groups: readonly { readonly trackId: string; readonly clips: readonly TimelineClip[] }[],
  ): boolean => {
    const changed = groups.filter((group) => {
      const current = selectedTrackGroups.find((candidate) => candidate.track.id === group.trackId)?.track.clips;
      return current === undefined || !timelineClipsEqual(current, group.clips);
    });
    if (changed.length === 0) return false;
    onReplaceTrackClipGroups(changed);
    return true;
  };

  const editPoints = useMemo(() => rollingEditPoints(track.track.clips, fps), [fps, track.track.clips]);
  const slidePoints = useMemo(() => slideEditTriples(track.track.clips, fps), [fps, track.track.clips]);
  const repeatedClipIds = useMemo(() => repeatedFrameClipIds(track.track.clips), [track.track.clips]);
  const throughEditCuts = useMemo(() => timelineThroughEditCuts(track.track.clips, fps), [fps, track.track.clips]);
  const compactLabels = useMemo(() => timelineClipCompactLabels(track.clips), [track.clips]);

  const {
    rollingDrafts,
    rippleDrafts,
    rateDrafts,
    slideDrafts,
    previewSlip,
    previewRolling,
    previewRateStretch,
    previewRipple,
    previewSlide,
    clearRollingPreview,
    commitRolling,
    clearAllPreviews,
  } = useTrackRowPreviews({
    track: track.track,
    storyTrackId,
    fps,
    editTool,
    selectedClipIds,
    selectedTrackGroups,
    slidePoints,
    onSeek,
    onPreviewClips,
    onPreviewRollingEdit,
    onPreviewSlideEdit,
    onPreviewDuration,
    commitTrackClips,
  });

  return (
    <div
      className={cn(
        'relative grid min-h-0 grid-cols-[var(--w-track-head)_minmax(0,1fr)] border-b border-divider',
        crossTrackTargeted && 'bg-accent-100 ring-2 ring-inset ring-accent-500',
      )}
      role="group"
      aria-label={track.ariaLabel}
      data-timeline-track-id={track.track.id}
      data-timeline-track-kind={track.track.kind}
      data-track-output-enabled={!track.track.hidden}
      onDragOver={onMediaDragOver}
      onDragLeave={onMediaDragLeave}
      onDrop={onMediaDrop}
    >
      <TimelineTrackHead
        simpleMode={simpleMode}
        icon={track.icon}
        targetLabel={track.targetLabel}
        label={track.label}
        controls={track.controls}
        track={track.track}
        readOnly={readOnly}
        onReplaceTrack={onReplaceTrack}
        removable={track.track.id !== storyTrackId && !track.derivedAudio}
        renamable={!track.derivedAudio}
        onRemoveTrack={onRemoveTrack}
        canMoveUp={!track.derivedAudio && nonStoryIndex > 0}
        canMoveDown={!track.derivedAudio && nonStoryIndex >= 0 && nonStoryIndex < nonStoryTrackIds.length - 1}
        onMoveTrack={onReorderTrack}
        targeted={!simpleMode && targetTrackIds.has(track.track.id)}
        onTargetTrack={onTargetTrack}
        syncLocked={syncLocked}
        syncLockVisible={!track.derivedAudio && !simpleMode}
        onToggleSyncLock={onToggleSyncLock}
        collapsed={collapsed}
        onToggleCollapse={onToggleCollapse}
        timelineTimeSeconds={timelineTimeSeconds}
        fps={fps}
        automationProperty={automationProperty}
        showAutomationControls={height >= 80}
        onAutomationPropertyChange={setAutomationProperty}
      />
      <div className={cn('relative isolate min-h-0 overflow-hidden', track.track.hidden && 'opacity-45')} style={{ width: contentWidth }}>
        <TimelineTrackLaneOverlays
          track={track}
          storyTrackId={storyTrackId}
          scale={scale}
          ghostChanges={ghostChanges}
          selectedGap={selectedGap}
          displaySettings={displaySettings}
          throughEditCuts={throughEditCuts}
          mediaDropPreview={mediaDropPreview}
          onSelectGap={onSelectGap}
        />
        {track.clips.map((clip) => (
          <TimelineClipCell
            key={`${track.id}:${clip.id}`}
            clip={rippleDrafts.get(clip.id) ?? rollingDrafts.get(clip.id) ?? rateDrafts.get(clip.id) ?? slideDrafts.get(clip.id) ?? clip}
            compactLabel={compactLabels.get(clip.id)!}
            kind={track.kind}
            derivedAudio={track.derivedAudio}
            selected={selectedClipIds.has(clip.id)}
            primary={selectedClipId === clip.id}
            selectedTransition={selectedTransition?.trackId === track.track.id && selectedTransition.clipId === clip.id
              ? selectedTransition
              : null}
            selectedEditPoint={selectedEditPoint?.clipId === clip.id ? selectedEditPoint.edge : null}
            displaySettings={displaySettings}
            repeatedFrames={displaySettings.repeatedFrames && repeatedClipIds.has(clip.id)}
            deliveryState={deliveryStateByClipId.get(clip.id)}
            sourceMarkers={clip.material.kind === 'planned' || clip.material.kind === 'sequence'
              ? []
              : sourceMarkersByAssetId.get(clip.material.asset_id) ?? []}
            outOfSyncFrames={outOfSyncFramesByClipId.get(clip.id) ?? 0}
            editTool={editTool}
            scale={scale}
            fps={fps}
            readOnly={readOnly || track.track.locked || track.derivedAudio}
            gainReadOnly={readOnly || track.track.locked}
            trackHeight={height}
            thumbnailWindowStartPx={thumbnailWindowStartPx}
            thumbnailWindowEndPx={thumbnailWindowEndPx}
            localTime={clipLocalTimeAtTimeline(clip, timelineTimeSeconds, fps)}
            change={changeByClipId.get(clip.id) ?? null}
            onSelect={(additive, range) => {
              onSelectTransition(null);
              onSelectClip(clip.id, additive, range);
            }}
            onSelectTransition={(channel, edge) => {
              onSelectClip(clip.id, false, false);
              onSelectTransition({ trackId: track.track.id, clipId: clip.id, channel, edge });
            }}
            onSelectEditPoint={(edge) => onSelectEditPoint(clip.id, edge)}
            onCrossTrackPreview={onCrossTrackPreview}
            onMoveCrossTrack={(targetTrackId, start) => onMoveCrossTrack(targetTrackId, clip.id, start)}
            onPromote={() => onPromoteClip(clip.id)}
            onInspect={() => onInspectClip(clip.id)}
            onRestoreSync={() => onRestoreClipSync(clip.id)}
            onSeek={onSeek}
            onSeekInto={(time) => onSeekIntoClip(clip, time)}
            razorEnabled={!readOnly && !track.track.locked}
            onRazor={onRazor}
            onTrackSelect={onTrackSelect}
            snapPoints={snapPoints}
            snapThresholdSeconds={snapThresholdSeconds}
            onSnapChange={onSnapChange}
            scrollLeftRef={scrollLeftRef}
            onDragAutoScroll={onDragAutoScroll}
            onPreviewSlip={(requestedSourceDelta) => previewSlip(clip, requestedSourceDelta)}
            storyTrack={track.track.id === storyTrackId}
            storyClips={track.track.id === storyTrackId ? track.track.clips : null}
            selectedClipIds={selectedClipIds}
            canSlide={slidePoints.some((point) => point.clip.id === clip.id)}
            onPreviewRateStretch={(edge, timelineTime) => previewRateStretch(clip, edge, timelineTime)}
            onPreviewRipple={(edge, timelineTime) => previewRipple(clip, edge, timelineTime)}
            onPreviewSlide={(timelineTime) => previewSlide(clip, timelineTime)}
            onPreviewTransition={(replacement) => onPreviewClips([replacement])}
            onStopTransport={onStopTransport}
            onClearPreview={clearAllPreviews}
            onReplace={(replacement, mode) => resolveTrackClipReplace({
              track: track.track,
              storyTrackId,
              fps,
              replacement,
              mode,
              selectedClipIds,
              selectedTrackGroups,
              slidePoints,
              onSeek,
              onReplaceClip,
              commitTrackClips,
              commitTrackClipGroups,
            })}
          />
        ))}
        {track.controls !== 'audio' || collapsed || !displaySettings.keyframes ? null : (
          <TimelineTrackAutomation
            track={track.track}
            property={automationProperty}
            scale={scale}
            contentWidth={contentWidth}
            height={height}
            fps={fps}
            readOnly={readOnly || track.track.locked}
            onReplaceTrack={onReplaceTrack}
          />
        )}
        {editTool !== 'rolling' || track.derivedAudio ? null : editPoints.map((point) => (
          <TimelineRollingHandle
            key={`${point.left.id}:${point.right.id}`}
            left={point.left}
            right={point.right}
            scale={scale}
            fps={fps}
            readOnly={readOnly || track.track.locked}
            selected={selectedTrimModeEditKeys.has(`${track.track.id}:${point.left.id}:${point.right.id}`)}
            selectionEnabled={trimModeActive}
            snapPoints={snapPoints}
            snapThresholdSeconds={snapThresholdSeconds}
            scrollLeftRef={scrollLeftRef}
            onDragAutoScroll={onDragAutoScroll}
            onSnapChange={onSnapChange}
            onBegin={(editTime) => {
              onStopTransport();
              onSeek(editTime);
            }}
            onPreview={previewRolling}
            onCancel={clearRollingPreview}
            onCommit={commitRolling}
            onToggleSelection={() => onToggleTrimModeEdit(
              point.left.id,
              point.right.id,
              point.left.placement.start + point.left.placement.duration,
            )}
          />
        ))}
      </div>
      <span
        role="separator"
        aria-label={t`调整轨道高度 ${track.label}`}
        aria-orientation="horizontal"
        aria-valuemin={MIN_TRACK_HEIGHT}
        aria-valuemax={MAX_TRACK_HEIGHT}
        aria-valuenow={height}
        className="absolute inset-x-0 -bottom-0.5 z-40 h-1 cursor-row-resize touch-none bg-transparent hover:bg-accent-300"
        onPointerDown={(event) => {
          if (event.button !== 0) return;
          event.preventDefault();
          event.stopPropagation();
          event.currentTarget.setPointerCapture?.(event.pointerId);
          resizeGesture.current = { pointerId: event.pointerId, clientY: event.clientY, height };
        }}
        onPointerMove={(event) => {
          const gesture = resizeGesture.current;
          if (gesture === null || gesture.pointerId !== event.pointerId) return;
          event.preventDefault();
          event.stopPropagation();
          onHeightChange(gesture.height + event.clientY - gesture.clientY);
        }}
        onPointerUp={(event) => {
          if (resizeGesture.current?.pointerId !== event.pointerId) return;
          event.preventDefault();
          event.stopPropagation();
          resizeGesture.current = null;
          event.currentTarget.releasePointerCapture?.(event.pointerId);
        }}
      />
    </div>
  );
}, (previous, next) => previous.track === next.track
  && previous.scale.pixelsPerSecond === next.scale.pixelsPerSecond
  && previous.contentWidth === next.contentWidth
  && previous.selectedClipId === next.selectedClipId
  && previous.selectedClipIds === next.selectedClipIds
  && previous.selectedTransition === next.selectedTransition
  && previous.selectedGap === next.selectedGap
  && previous.displaySettings === next.displaySettings
  && previous.outOfSyncFramesByClipId === next.outOfSyncFramesByClipId
  && previous.selectedEditPoint === next.selectedEditPoint
  && previous.editTool === next.editTool
  && previous.fps === next.fps
  && previous.readOnly === next.readOnly
  && previous.storyTrackId === next.storyTrackId
  && previous.changeByClipId === next.changeByClipId
  && previous.ghostChanges === next.ghostChanges
  && previous.snapPoints === next.snapPoints
  && previous.snapThresholdSeconds === next.snapThresholdSeconds
  && previous.nonStoryTrackIds === next.nonStoryTrackIds
  && previous.targetTrackIds === next.targetTrackIds
  && previous.syncLocked === next.syncLocked
  && previous.crossTrackTargeted === next.crossTrackTargeted
  && previous.height === next.height
  && previous.collapsed === next.collapsed
  && previous.mediaDropPreview === next.mediaDropPreview
  && previous.selectedTrimModeEditKeys === next.selectedTrimModeEditKeys
  && previous.trimModeActive === next.trimModeActive);
