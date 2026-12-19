import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { Plus } from 'lucide-react';
import type { DragEvent as ReactDragEvent, MutableRefObject, PointerEvent as ReactPointerEvent, RefObject } from 'react';

import { cn } from '../../../design/primitives';
import { formatMillisecondTimecode, timeToPx, type TimeScale } from '../../../design/timeline/timeScale';
import type {
  EditingDocument,
  EditorMarker,
  TimelineClip,
  TimelineClipMaterializationState,
  TimelineTrack,
} from '../../../shared/desktop/dto';
import type { TimelineClipChange } from '../timelineChangeProjection';
import type { TimelineRollingPreview, TimelineSlidePreview } from '../timelineInteraction';
import { timelineTrackSelection } from '../timelineSelection';
import type { TimelineEditTool } from '../TimelineToolStrip';
import { defaultTrackHeight, timelineDurationWithTrack } from './helpers';
import type { CombatMarker } from './combatMarkers';
import { TimelineCombatRow } from './TimelineCombatRow';
import { TimelineEventRow, TimelineMarkerRow } from './TimelineMarkerAndEventRows';
import { TimelineTrackRow } from './TimelineTrackRow';
import {
  MIN_TRACK_HEIGHT,
  type ClipContextMenuState,
  type RenderedTrack,
  type SelectedTimelineGap,
  type SelectedTimelineTransition,
  type TimelineDisplaySettings,
  type TimelineMediaDropPreview,
  type TimelineSnapPoint,
  type TrimModeEdit,
} from './types';

export interface TimelineTrackGridProps {
  readonly simpleMode?: boolean | undefined;
  readonly document: EditingDocument;
  readonly readOnly: boolean;
  readonly viewportRef: RefObject<HTMLDivElement | null>;
  readonly timelineScrollLeftRef: MutableRefObject<number>;
  readonly setScrollLeft: (scrollLeft: number) => void;
  readonly viewportWidth: number;
  readonly contentWidth: number;
  readonly thumbnailWindowStartPx: number;
  readonly thumbnailWindowEndPx: number;
  readonly scale: TimeScale;
  readonly compactRows: boolean;
  readonly editTool: TimelineEditTool;
  readonly renderedTracks: readonly RenderedTrack[];
  readonly eventsPending: boolean;
  readonly combatMarkers: readonly CombatMarker[];
  readonly eventClips: readonly TimelineClip[];
  readonly selectedClipId: string | null;
  readonly selectedClipIdSet: ReadonlySet<string>;
  readonly selectedTransition: SelectedTimelineTransition | null;
  readonly selectedGap: SelectedTimelineGap | null;
  readonly displaySettings: TimelineDisplaySettings;
  readonly selectedEditPoint: { readonly clipId: string; readonly edge: 'start' | 'end' } | null;
  readonly deliveryStateByClipId: ReadonlyMap<string, TimelineClipMaterializationState>;
  readonly sourceMarkersByAssetId: ReadonlyMap<string, readonly EditorMarker[]>;
  readonly outOfSyncFramesByClipId: ReadonlyMap<string, number>;
  readonly changeByClipId: ReadonlyMap<string, TimelineClipChange>;
  readonly ghostChanges: readonly TimelineClipChange[];
  readonly activeSnapPoints: readonly TimelineSnapPoint[];
  readonly nonStoryTrackIds: readonly string[];
  readonly targetTrackIdSet: ReadonlySet<string>;
  readonly syncLockedTrackIdSet: ReadonlySet<string>;
  readonly crossTrackTargetId: string | null;
  readonly playheadSeconds: number;
  readonly trackHeights: Readonly<Record<string, number>>;
  readonly collapsedTrackRows: ReadonlySet<string>;
  readonly editableSelectedTrackGroups: readonly { readonly track: TimelineTrack; readonly clips: readonly TimelineClip[] }[];
  readonly mediaDropPreview: TimelineMediaDropPreview | null;
  readonly selectedTrimModeEditKeys: ReadonlySet<string>;
  readonly trimModeActive: boolean;
  readonly selectedMarkerId: string | null;
  readonly marqueeBounds: {
    readonly left: number;
    readonly top: number;
    readonly width: number;
    readonly height: number;
  } | null;
  readonly gridPointerHandlers: {
    readonly onPointerDownCapture: (event: ReactPointerEvent<HTMLDivElement>) => void;
    readonly onPointerMoveCapture: (event: ReactPointerEvent<HTMLDivElement>) => void;
    readonly onPointerUpCapture: (event: ReactPointerEvent<HTMLDivElement>) => void;
    readonly onPointerDown: (event: ReactPointerEvent<HTMLDivElement>) => void;
    readonly onPointerMove: (event: ReactPointerEvent<HTMLDivElement>) => void;
    readonly onPointerUp: (event: ReactPointerEvent<HTMLDivElement>) => void;
    readonly onPointerCancel: () => void;
  };
  readonly onSeekFromPointer: (event: ReactPointerEvent<HTMLElement>) => void;
  readonly onOpenClipContextMenu: (menu: ClipContextMenuState) => void;
  readonly onSelectClip: (clipId: string, additive?: boolean, range?: boolean) => void;
  readonly onSelectClips: (clipIds: readonly string[]) => void;
  readonly onSelectTransition: (transition: SelectedTimelineTransition | null) => void;
  readonly onSelectGap: (gap: SelectedTimelineGap | null) => void;
  readonly onSelectEditPoint: (point: { readonly clipId: string; readonly edge: 'start' | 'end' } | null) => void;
  readonly onPromoteClip: (clipId: string) => void;
  readonly onInspectClip: (clipId: string) => void;
  readonly onOpenNestedSequence?: ((projectId: string) => void) | undefined;
  readonly onRestoreClipSync: (clipId: string) => void;
  readonly onSeek: (seconds: number) => void;
  readonly onSeekIntoClip: (clip: TimelineClip, time: number) => void;
  readonly onAddEditAt: (args: {
    readonly time: number;
    readonly allTracks?: boolean;
    readonly followLinkedClips?: boolean;
    readonly explicitTrackId?: string | null;
    readonly snap?: boolean;
  }) => void;
  readonly onReplaceClip: (clip: TimelineClip) => void;
  readonly onReplaceTrack: (track: TimelineTrack) => void;
  readonly onReplaceTrackClips: (trackId: string, clips: readonly TimelineClip[]) => void;
  readonly onRequestRemoveTrack: (trackId: string) => void;
  readonly onSnapGuideChange: (time: number | null) => void;
  readonly onReorderTrack: (trackId: string, direction: -1 | 1) => void;
  readonly onTargetTrack: (trackId: string, kind: TimelineTrack['kind']) => void;
  readonly onToggleSyncLock: (trackId: string, kind: TimelineTrack['kind'], allOfKind: boolean) => void;
  readonly onPreviewCrossTrackTarget: (sourceTrackId: string, candidateTrackId: string | null) => string | null;
  readonly onMoveSelectionAcrossTrack: (sourceTrackId: string, targetTrackId: string, clipId: string, start: number) => boolean;
  readonly onUpdateTrackHeight: (rowId: string, height: number) => void;
  readonly onToggleTrackCollapse: (rowId: string) => void;
  readonly onDragAutoScroll: (clientX: number | null, onScroll?: (scrollLeft: number) => void) => void;
  readonly onReplaceTrackClipGroups: (groups: readonly { readonly trackId: string; readonly clips: readonly TimelineClip[] }[]) => void;
  readonly onPreviewClips: (clips: readonly TimelineClip[]) => void;
  readonly onRollingPreviewChange: (preview: TimelineRollingPreview | null) => void;
  readonly onSlidePreviewChange: (preview: TimelineSlidePreview | null) => void;
  readonly onStopTransport: () => void;
  readonly onRatePreviewDurationChange: (duration: number | null) => void;
  readonly onToggleTrimModeEdit: (edit: TrimModeEdit) => void;
  readonly onPreviewMediaDrop: (event: ReactDragEvent<HTMLElement>, track: RenderedTrack) => void;
  readonly onClearMediaDropPreview: () => void;
  readonly onCommitMediaDrop: (event: ReactDragEvent<HTMLElement>, track: RenderedTrack) => void;
  readonly onPreviewEmptyAreaMediaDrop: (event: ReactDragEvent<HTMLElement>) => void;
  readonly onCommitEmptyAreaMediaDrop: (event: ReactDragEvent<HTMLElement>) => void;
  readonly onSelectMarker: (markerId: string) => void;
  readonly onEditMarker: (marker: EditorMarker) => void;
  readonly onReplaceMarkers: (markers: readonly EditorMarker[]) => void;
}

export function TimelineTrackGrid({
  simpleMode = false,
  document,
  readOnly,
  viewportRef,
  timelineScrollLeftRef,
  setScrollLeft,
  viewportWidth,
  contentWidth,
  thumbnailWindowStartPx,
  thumbnailWindowEndPx,
  scale,
  compactRows,
  editTool,
  renderedTracks,
  eventsPending,
  combatMarkers,
  eventClips,
  selectedClipId,
  selectedClipIdSet,
  selectedTransition,
  selectedGap,
  displaySettings,
  selectedEditPoint,
  deliveryStateByClipId,
  sourceMarkersByAssetId,
  outOfSyncFramesByClipId,
  changeByClipId,
  ghostChanges,
  activeSnapPoints,
  nonStoryTrackIds,
  targetTrackIdSet,
  syncLockedTrackIdSet,
  crossTrackTargetId,
  playheadSeconds,
  trackHeights,
  collapsedTrackRows,
  editableSelectedTrackGroups,
  mediaDropPreview,
  selectedTrimModeEditKeys,
  trimModeActive,
  selectedMarkerId,
  marqueeBounds,
  gridPointerHandlers,
  onSeekFromPointer,
  onOpenClipContextMenu,
  onSelectClip,
  onSelectClips,
  onSelectTransition,
  onSelectGap,
  onSelectEditPoint,
  onPromoteClip,
  onInspectClip,
  onOpenNestedSequence,
  onRestoreClipSync,
  onSeek,
  onSeekIntoClip,
  onAddEditAt,
  onReplaceClip,
  onReplaceTrack,
  onReplaceTrackClips,
  onRequestRemoveTrack,
  onSnapGuideChange,
  onReorderTrack,
  onTargetTrack,
  onToggleSyncLock,
  onPreviewCrossTrackTarget,
  onMoveSelectionAcrossTrack,
  onUpdateTrackHeight,
  onToggleTrackCollapse,
  onDragAutoScroll,
  onReplaceTrackClipGroups,
  onPreviewClips,
  onRollingPreviewChange,
  onSlidePreviewChange,
  onStopTransport,
  onRatePreviewDurationChange,
  onToggleTrimModeEdit,
  onPreviewMediaDrop,
  onClearMediaDropPreview,
  onCommitMediaDrop,
  onPreviewEmptyAreaMediaDrop,
  onCommitEmptyAreaMediaDrop,
  onSelectMarker,
  onEditMarker,
  onReplaceMarkers,
}: TimelineTrackGridProps) {
  const heights = renderedTracks.map((track) => collapsedTrackRows.has(track.id)
    ? MIN_TRACK_HEIGHT
    : trackHeights[track.id] ?? defaultTrackHeight(track, compactRows));
  const rowTemplate = [
    ...heights.map((height) => `${height}px`),
    ...(document.markers.length ? ['28px'] : []),
    ...(combatMarkers.length ? [compactRows ? '41px' : '48px'] : eventClips.length ? ['28px'] : []),
  ].join(' ');
  const emptyAreaDropPreview = mediaDropPreview?.trackId === null ? mediaDropPreview : null;
  return (
    <div
      ref={viewportRef}
      className={cn(
        'timeline-viewport flex min-h-0 flex-1 flex-col overscroll-contain overflow-y-auto',
        contentWidth <= viewportWidth + 0.5 ? 'overflow-x-hidden' : 'overflow-x-auto',
      )}
      role="region"
      aria-label={t`时间轴内容`}
      onScroll={(event) => {
        timelineScrollLeftRef.current = event.currentTarget.scrollLeft;
        setScrollLeft(event.currentTarget.scrollLeft);
      }}
      onPointerDown={(event) => {
        if (event.button === 0 && event.target === event.currentTarget) {
          event.preventDefault();
          onSeekFromPointer(event);
        }
      }}
    >
      <div
        className={cn('relative grid flex-none content-start', !compactRows && 'pt-1', editTool === 'hand' && 'cursor-grab active:cursor-grabbing', editTool === 'zoom' && 'cursor-zoom-in')}
        role="group"
        aria-label={t`时间轴轨道网格`}
        style={{ minWidth: `calc(var(--w-track-head) + ${contentWidth}px)`, gridTemplateRows: rowTemplate }}
        onContextMenu={(event) => {
          if (!(event.target instanceof Element)) return;
          const clipElement = event.target.closest<HTMLElement>('[data-timeline-clip-id]');
          const clipId = clipElement?.dataset.timelineClipId;
          if (clipId === undefined) return;
          event.preventDefault();
          event.stopPropagation();
          if (!selectedClipIdSet.has(clipId)) onSelectClip(clipId, false, false);
          onOpenClipContextMenu({ clipId, x: event.clientX, y: event.clientY });
        }}
        {...gridPointerHandlers}
      >
        {renderedTracks.map((track, index) => (
          <TimelineTrackRow
            key={track.id}
            simpleMode={simpleMode}
            track={track}
            scale={scale}
            contentWidth={contentWidth}
            thumbnailWindowStartPx={thumbnailWindowStartPx}
            thumbnailWindowEndPx={thumbnailWindowEndPx}
            selectedClipId={selectedClipId}
            selectedClipIds={selectedClipIdSet}
            selectedTransition={selectedTransition}
            selectedGap={selectedGap}
            displaySettings={displaySettings}
            selectedEditPoint={selectedEditPoint}
            deliveryStateByClipId={deliveryStateByClipId}
            sourceMarkersByAssetId={sourceMarkersByAssetId}
            outOfSyncFramesByClipId={outOfSyncFramesByClipId}
            editTool={editTool}
            fps={document.fps}
            readOnly={readOnly}
            onSelectClip={onSelectClip}
            onSelectTransition={onSelectTransition}
            onSelectGap={(gap) => {
              onSelectTransition(null);
              onSelectClips([]);
              onSelectGap({ trackId: track.track.id, ...gap });
            }}
            onSelectEditPoint={(clipId, edge) => {
              onSelectEditPoint({ clipId, edge });
              onSelectClip(clipId, false, false);
            }}
            onPromoteClip={onPromoteClip}
            onInspectClip={(clipId) => {
              const candidate = track.clips.find((clip) => clip.id === clipId);
              if (candidate?.material.kind === 'sequence') {
                onOpenNestedSequence?.(candidate.material.project_id);
              } else {
                onInspectClip(clipId);
              }
            }}
            onRestoreClipSync={onRestoreClipSync}
            onSeek={onSeek}
            onSeekIntoClip={onSeekIntoClip}
            onRazor={(time, allTracks, followLinkedClips) => onAddEditAt({
              time,
              allTracks,
              followLinkedClips,
              explicitTrackId: allTracks ? null : track.track.id,
              snap: true,
            })}
            onTrackSelect={(time, direction, allTracks) => onSelectClips(timelineTrackSelection({
              tracks: document.tracks,
              trackId: track.track.id,
              timelineTime: time,
              direction,
              allTracks,
            }))}
            onReplaceClip={onReplaceClip}
            onReplaceTrack={onReplaceTrack}
            onReplaceTrackClips={onReplaceTrackClips}
            onRemoveTrack={onRequestRemoveTrack}
            storyTrackId={document.story_track_id}
            changeByClipId={changeByClipId}
            ghostChanges={ghostChanges}
            snapPoints={activeSnapPoints}
            snapThresholdSeconds={10 / scale.pixelsPerSecond}
            onSnapChange={onSnapGuideChange}
            nonStoryTrackIds={nonStoryTrackIds}
            onReorderTrack={onReorderTrack}
            targetTrackIds={targetTrackIdSet}
            syncLocked={syncLockedTrackIdSet.has(track.track.id)}
            crossTrackTargeted={crossTrackTargetId === track.track.id}
            timelineTimeSeconds={playheadSeconds}
            onTargetTrack={onTargetTrack}
            onToggleSyncLock={onToggleSyncLock}
            onCrossTrackPreview={(candidateTrackId) => onPreviewCrossTrackTarget(track.track.id, candidateTrackId)}
            onMoveCrossTrack={(targetTrackId, clipId, start) => onMoveSelectionAcrossTrack(track.track.id, targetTrackId, clipId, start)}
            height={heights[index]!}
            collapsed={collapsedTrackRows.has(track.id)}
            onHeightChange={(height) => onUpdateTrackHeight(track.id, height)}
            onToggleCollapse={() => onToggleTrackCollapse(track.id)}
            scrollLeftRef={timelineScrollLeftRef}
            onDragAutoScroll={onDragAutoScroll}
            selectedTrackGroups={editableSelectedTrackGroups}
            onReplaceTrackClipGroups={onReplaceTrackClipGroups}
            onPreviewClips={onPreviewClips}
            onPreviewRollingEdit={onRollingPreviewChange}
            onPreviewSlideEdit={onSlidePreviewChange}
            onStopTransport={onStopTransport}
            onPreviewDuration={(replacementClips) => onRatePreviewDurationChange(replacementClips === null
              ? null
              : timelineDurationWithTrack(document, track.track.id, replacementClips))}
            mediaDropPreview={mediaDropPreview?.trackId === track.track.id ? mediaDropPreview : null}
            selectedTrimModeEditKeys={selectedTrimModeEditKeys}
            trimModeActive={trimModeActive}
            onToggleTrimModeEdit={(leftClipId, rightClipId, editTime) => onToggleTrimModeEdit({
              trackId: track.track.id,
              leftClipId,
              rightClipId,
              editTime,
            })}
            onMediaDragOver={(event) => onPreviewMediaDrop(event, track)}
            onMediaDragLeave={(event) => {
              if (event.relatedTarget instanceof Node && event.currentTarget.contains(event.relatedTarget)) return;
              if (mediaDropPreview?.trackId === track.track.id) onClearMediaDropPreview();
              onSnapGuideChange(null);
            }}
            onMediaDrop={(event) => onCommitMediaDrop(event, track)}
          />
        ))}
        {document.markers.length === 0 ? null : <TimelineMarkerRow
          markers={document.markers}
          selectedMarkerId={selectedMarkerId}
          scale={scale}
          contentWidth={contentWidth}
          durationSeconds={document.duration_seconds}
          fps={document.fps}
          readOnly={readOnly}
          snapPoints={activeSnapPoints}
          snapThresholdSeconds={10 / scale.pixelsPerSecond}
          onSnapChange={onSnapGuideChange}
          onSeek={onSeek}
          onSelectMarker={(marker) => onSelectMarker(marker.id)}
          onEditMarker={onEditMarker}
          onMoveMarker={(markerId, time) => onReplaceMarkers(document.markers.map((marker) => (
            marker.id === markerId ? { ...marker, time } : marker
          )))}
        />}
        {combatMarkers.length > 0 ? <TimelineCombatRow
          playheadSeconds={playheadSeconds}
          fps={document.fps}
          markers={combatMarkers}
          scale={scale}
          contentWidth={contentWidth}
          onSelectClip={onSelectClip}
          onSeek={onSeek}
        /> : eventClips.length === 0 ? null : <TimelineEventRow
          pending={eventsPending}
          clips={eventClips}
          scale={scale}
          contentWidth={contentWidth}
          onSelectClip={onSelectClip}
          onSeek={onSeek}
        />}
        {marqueeBounds === null ? null : (
          <span
            className="pointer-events-none absolute z-50 border border-accent-500 bg-accent-100/45"
            style={marqueeBounds}
            aria-label={t`框选范围`}
          />
        )}
      </div>
      <div
        data-timeline-empty-drop-zone
        data-timeline-empty-drop-active={emptyAreaDropPreview !== null ? 'true' : undefined}
        aria-label={t`拖放素材新建轨道区域`}
        style={{ minWidth: `calc(var(--w-track-head) + ${contentWidth}px)` }}
        className={cn(
          'relative grid min-h-9 flex-1 grid-cols-[var(--w-track-head)_minmax(0,1fr)] transition-colors',
          emptyAreaDropPreview !== null && 'bg-accent-100/45',
        )}
        onDragOver={onPreviewEmptyAreaMediaDrop}
        onDragLeave={(event) => {
          if (event.relatedTarget instanceof Node && event.currentTarget.contains(event.relatedTarget)) return;
          if (emptyAreaDropPreview !== null) onClearMediaDropPreview();
          onSnapGuideChange(null);
        }}
        onDrop={onCommitEmptyAreaMediaDrop}
      >
        <div
          className={cn(
            'sticky left-0 z-30 flex items-center gap-1.5 border-r border-divider px-2 text-xs',
            emptyAreaDropPreview !== null
              ? 'bg-accent-100/80 font-medium text-accent-800'
              : 'bg-surface-chrome/40 text-neutral-400',
          )}
        >
          <Plus className="size-3.5 shrink-0" aria-hidden="true" />
          <span className="truncate">
            {emptyAreaDropPreview === null
              ? <Trans>拖放新建轨道</Trans>
              : emptyAreaDropPreview.kind === 'audio'
                ? <Trans>新建音频轨道</Trans>
                : <Trans>新建视频轨道</Trans>}
          </span>
        </div>
        <div className="relative min-h-9 overflow-hidden" style={{ width: contentWidth }}>
          {emptyAreaDropPreview === null ? (
            readOnly ? null : (
              <div className="pointer-events-none flex h-full min-h-9 items-center px-3">
                <span className="rounded-sm border border-dashed border-divider/80 px-2 py-0.5 text-xs text-neutral-400">
                  <Trans>将素材拖放到此处自动新建轨道</Trans>
                </span>
              </div>
            )
          ) : (
            <div
              className="pointer-events-none absolute inset-y-1 z-30 min-w-2 rounded-sm border-2 border-dashed border-accent-500 bg-accent-100/85"
              style={{
                left: timeToPx(scale, emptyAreaDropPreview.timeSeconds),
                width: Math.max(8, timeToPx(scale, emptyAreaDropPreview.durationSeconds)),
              }}
              aria-label={emptyAreaDropPreview.kind === 'audio' ? t`新建音频轨道落点` : t`新建视频轨道落点`}
            >
              <span className="absolute left-1 top-1 whitespace-nowrap rounded-sm bg-accent-600 px-1.5 py-0.5 text-xs text-bg">
                {emptyAreaDropPreview.kind === 'audio' ? t`新建音频轨道` : t`新建视频轨道`} · {formatMillisecondTimecode(emptyAreaDropPreview.durationSeconds)}
              </span>
            </div>
          )}
        </div>
      </div>
    </div>
  );
}
