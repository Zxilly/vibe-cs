import { t } from '@lingui/core/macro';

import { ReviewPanel } from '../../design/review/ReviewPanel';
import { cn } from '../../design/primitives';
import { timeToPx } from '../../design/timeline/timeScale';
import { projectRenderPreviewSegments } from './renderPreview';
import { TimelineToolStrip } from './TimelineToolStrip';
import { handleTimelineKeyDown } from './timeline/handleTimelineKeyDown';
import { TimelineDialogsAndMenus } from './timeline/TimelineDialogsAndMenus';
import { TimelineReviewLane } from './timeline/TimelineReviewOverlays';
import {
  TimelineViewControls,
  TimelinePlayheadOverlay,
  TimelineRulerBar,
} from './timeline/TimelineRulerAndOverlay';
import { TimelineStatusReadout } from './timeline/TimelineStatusReadout';
import { TimelineToolbar } from './timeline/TimelineToolbar';
import { TimelineTrackGrid } from './timeline/TimelineTrackGrid';
import {
  EMPTY_DELIVERY_STATES,
  EMPTY_NESTED_SEQUENCE_MEDIA,
  EMPTY_SOURCE_MARKERS,
  NO_RENDER_PREVIEWS,
  type ProjectTimelineProps,
} from './timeline/types';
import { useProjectTimelineState } from './timeline/useProjectTimelineState';
import { useTimelineEditCommands } from './timeline/useTimelineEditCommands';
import { useTimelineMarqueeAndDrop } from './timeline/useTimelineMarqueeAndDrop';
import { useTimelineTrackAndMarkerCommands } from './timeline/useTimelineTrackAndMarkerCommands';
import { useTimelineViewport } from './timeline/useTimelineViewport';

export type { ProjectTimelineProps } from './timeline/types';

/**
 * Deep Timeline Module over the canonical Editing Document.
 *
 * It owns one time geometry for ruler, Timeline Placement, markers, events,
 * and playhead. It never creates a second editable timeline model.
 */
export function ProjectTimeline({
  docked = false,
  simpleMode = false,
  agentCursor = null,
  project: { id: projectId, revision: projectRevision, document, readOnly },
  evidence: {
    deliveryStateByClipId = EMPTY_DELIVERY_STATES,
    sourceMarkersByAssetId = EMPTY_SOURCE_MARKERS,
    renderPreviews = NO_RENDER_PREVIEWS,
    renderPreviewPending = false,
    nestedSequenceMediaByClipId = EMPTY_NESTED_SEQUENCE_MEDIA,
    nestedSequencePending = false,
    reviewGroup,
  },
  selection: {
    selectedClipId, selectedClipIds, targetTrackId, targetTrackIds, syncLockedTrackIds, linkedSelectionEnabled,
    onSelectClip, onSelectClips, onPromoteClip, onTargetTrack, onToggleSyncLock, onToggleLinkedSelection, onInspectClip, onMatchFrame,
  },
  transport: {
    timelineTimeSeconds, timeDisplayMode, onTimeDisplayModeChange, rangeInSeconds, rangeOutSeconds,
    playing: transportPlaying, loopPlaybackEnabled, snapEnabled: controlledSnapEnabled,
    onSeek, onRangeChange, onTogglePlayback, onToggleLoopPlayback, onToggleSnap: controlledOnToggleSnap, onShuttle,
  },
  editing: {
    onReplaceClip, onReplaceTrack, onReplaceTrackClips, onReplaceTrackClipGroups, onApplyCrossTrackMove, onReplaceClips,
    onPreviewClips, onPreviewRollingEdit, onPreviewSlideEdit, onTrimPlaybackRangeChange,
    onInsertTrack, onRemoveTrack, onReorderTracks, onReplaceMarkers, onReplaceSettings, onDropMediaAsset,
  },
  services: {
    onRenderPreview, onClearRenderPreviews, onCreateNestedSequence, onOpenNestedSequence, onRefreshNestedSequence,
  },
  history: { canRevertReview, onRevertReview, canUndo, onUndo, canRedo, onRedo },
}: ProjectTimelineProps) {
  const state = useProjectTimelineState({
    projectId, document, readOnly, nestedSequenceMediaByClipId, nestedSequencePending,
    reviewGroup, selectedClipId, selectedClipIds, targetTrackIds, syncLockedTrackIds, timelineTimeSeconds,
    snapEnabled: controlledSnapEnabled, onToggleSnap: controlledOnToggleSnap,
    onSelectClip, onSeek, onPreviewClips, onPreviewRollingEdit, onPreviewSlideEdit,
  });
  const { selectionState } = state;

  const viewport = useTimelineViewport({
    document,
    selectedClips: selectionState.selectedClips,
    playheadSeconds: state.playheadSeconds,
    rollingPreviewTime: state.rollingPreviewTime,
    slidePreviewTime: state.slidePreviewTime,
    ratePreviewDuration: state.ratePreviewDuration,
    transportPlaying,
    smoothScrollEnabled: state.smoothScrollEnabled,
    playheadSnapTimes: state.playheadSnapTimes,
    onSeek,
  });

  const marqueeAndDrop = useTimelineMarqueeAndDrop({
    viewportRef: viewport.viewportRef,
    timelineScrollLeftRef: viewport.timelineScrollLeftRef,
    setScrollLeft: viewport.setScrollLeft,
    contentWidth: viewport.contentWidth,
    scale: viewport.scale,
    readOnly,
    editTool: state.editTool,
    selectedClipIds,
    snapEnabled: state.snapEnabled,
    snapPoints: state.snapPoints,
    effectiveZoomMultiplier: viewport.effectiveZoomMultiplier,
    setSnapGuideTime: state.setSnapGuideTime,
    timeAtClientX: viewport.timeAtClientX,
    seekFromPointer: viewport.seekFromPointer,
    setTimelineScroll: viewport.setTimelineScroll,
    changeZoomMultiplier: viewport.changeZoomMultiplier,
    onSelectClips,
    onDropMediaAsset,
  });

  const editCommands = useTimelineEditCommands({
    document, readOnly, scale: viewport.scale, snapEnabled: state.snapEnabled,
    activeSnapPoints: state.activeSnapPoints, editPlayheadSeconds: state.editPlayheadSeconds,
    rangeInSeconds, rangeOutSeconds, selectedClip: state.selectedClip, selectedTrack: state.selectedTrack,
    selectedClipIdSet: selectionState.selectedClipIdSet, selectedClips: selectionState.selectedClips,
    selectedTrackGroups: selectionState.selectedTrackGroups,
    editableSelectedTrackGroups: selectionState.editableSelectedTrackGroups,
    allTimelineClips: state.allTimelineClips, sharedLinkGroupId: selectionState.sharedLinkGroupId,
    canChangeLinks: selectionState.canChangeLinks, canGroup: selectionState.canGroup, canUngroup: selectionState.canUngroup,
    targetTrackIdSet: state.targetTrackIdSet, targetedTracks: state.targetedTracks,
    selectedTransition: state.selectedTransition, selectedTransitionTrack: state.selectedTransitionTrack,
    selectedCutTransition: state.selectedCutTransition, selectedGap: state.selectedGap,
    selectedGapTrack: state.selectedGapTrack, selectedEditPoint: state.selectedEditPoint,
    clipboard: state.clipboard, setClipboard: state.setClipboard,
    transitionClipboard: state.transitionClipboard, setTransitionClipboard: state.setTransitionClipboard,
    setSelectedGap: state.setSelectedGap, pasteAttributeSelection: state.pasteAttributeSelection,
    setPasteAttributesOpen: state.setPasteAttributesOpen,
    onSelectClip, onSelectClips, onMatchFrame, onRangeChange,
    onReplaceClip, onReplaceTrackClips, onReplaceTrackClipGroups, onReplaceClips,
  });

  const trackAndMarkerCommands = useTimelineTrackAndMarkerCommands({
    document, readOnly, playheadSeconds: state.playheadSeconds, editPlayheadSeconds: state.editPlayheadSeconds,
    targetTrackId, targetTrackIdSet: state.targetTrackIdSet, linkedSelectionEnabled,
    nonStoryTrackIds: state.nonStoryTrackIds, editableSelectedTrackGroups: selectionState.editableSelectedTrackGroups,
    selectedEditPoint: state.selectedEditPoint, trimModeEdit: state.trimModeEdit,
    activeTrimModeEdits: state.activeTrimModeEdits, setTrimModeEdit: state.setTrimModeEdit,
    setAdditionalTrimModeEdits: state.setAdditionalTrimModeEdits, setRollingPreviewTime: state.setRollingPreviewTime,
    setEditTool: state.setEditTool, setCrossTrackTargetId: state.setCrossTrackTargetId,
    textDraft: state.textDraft, setTextDraft: state.setTextDraft,
    selectedMarkerId: state.selectedMarkerId, setSelectedMarkerId: state.setSelectedMarkerId,
    setMarkerDraft: state.setMarkerDraft, setPendingDestructive: state.setPendingDestructive,
    onSelectClip, onSelectClips, onTargetTrack, onSeek, onShuttle,
    onReplaceTrackClips, onReplaceTrackClipGroups, onApplyCrossTrackMove, onPreviewRollingEdit,
    onTrimPlaybackRangeChange, onInsertTrack, onRemoveTrack, onReorderTracks, onReplaceMarkers, onUndo,
  });

  const renderPreviewSegments = projectRenderPreviewSegments(renderPreviews, projectRevision);
  const visiblePlayheadSeconds = state.rollingPreviewTime ?? state.slidePreviewTime ?? state.playheadSeconds;
  const playheadViewportPx = timeToPx(viewport.scale, visiblePlayheadSeconds) - viewport.scrollLeft;
  const resolvedAgentCursorTime = (() => {
    if (agentCursor === null) return null;
    if (agentCursor.timeSeconds !== null) return agentCursor.timeSeconds;
    if (agentCursor.clipId !== null) {
      for (const track of document.tracks) {
        const found = track.clips.find((clip) => clip.id === agentCursor.clipId);
        if (found !== undefined) return found.placement.start;
      }
    }
    return null;
  })();

  return (
    <div ref={viewport.timelinePanelRef} className="contents">
      <ReviewPanel
        className={cn('project-timeline relative flex min-h-0 select-none flex-col focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-inset focus-visible:ring-accent-500', docked && 'h-full')}
        aria-label={t`时间轴`}
        tabIndex={0}
        onPointerDownCapture={(event) => {
          const target = event.target;
          if (target instanceof HTMLInputElement
            || target instanceof HTMLTextAreaElement
            || target instanceof HTMLSelectElement
            || (target instanceof HTMLElement && target.isContentEditable)) return;
          event.currentTarget.focus({ preventScroll: true });
        }}
        onKeyDown={(event) => handleTimelineKeyDown(event, {
          document, readOnly, playheadSeconds: state.playheadSeconds, editPlayheadSeconds: state.editPlayheadSeconds,
          rangeInSeconds, rangeOutSeconds, transportPlaying,
          effectiveZoomMultiplier: viewport.effectiveZoomMultiplier, trimModeEdit: state.trimModeEdit,
          targetedTracks: state.targetedTracks, selectedClipIds, selectedGap: state.selectedGap,
          canRazorTool: state.canRazorTool, canRippleTool: state.canRippleTool, canSlipTool: state.canSlipTool,
          canRollTool: state.canRollTool, canRateTool: state.canRateTool, canSlideTool: state.canSlideTool,
          canAddEdit: editCommands.canAddEdit, canAddEditAll: editCommands.canAddEditAll,
          addEditUnavailableReason: editCommands.addEditUnavailableReason,
          addEditAllUnavailableReason: editCommands.addEditAllUnavailableReason,
          canPasteAttributes: editCommands.canPasteAttributes, canCopyTransition: editCommands.canCopyTransition,
          canPasteTransition: editCommands.canPasteTransition, canPaste: editCommands.canPaste,
          canLiftRange: editCommands.canLiftRange, canExtractRange: editCommands.canExtractRange,
          canCloseSelectedGap: editCommands.canCloseSelectedGap, canDelete: editCommands.canDelete,
          canUndo, canRedo, toggleTrimMode: trackAndMarkerCommands.toggleTrimMode,
          exitTrimMode: trackAndMarkerCommands.exitTrimMode, adjustTrimMode: trackAndMarkerCommands.adjustTrimMode,
          scrollTimelinePage: viewport.scrollTimelinePage, changeZoomMultiplier: viewport.changeZoomMultiplier,
          onSeek, onTogglePlayback, onShuttle, setEditTool: state.setEditTool,
          clearAllToolPreviews: state.clearAllToolPreviews,
          addEdit: editCommands.addEdit, addEditAll: editCommands.addEditAll,
          applyDefaultTransition: editCommands.applyDefaultTransition,
          applyDefaultTransitionsToSelection: editCommands.applyDefaultTransitionsToSelection,
          duplicateSelected: editCommands.duplicateSelected, openPasteAttributes: () => state.setPasteAttributesOpen(true),
          onRangeChange, copySelectedTransition: editCommands.copySelectedTransition,
          copySelected: editCommands.copySelected, cutSelected: editCommands.cutSelected, onSelectClips,
          toggleSelectedClipEnabled: editCommands.toggleSelectedClipEnabled,
          extendSelectedEditToPlayhead: editCommands.extendSelectedEditToPlayhead,
          matchFrame: editCommands.matchFrame, toggleSelectedClipLinks: editCommands.toggleSelectedClipLinks,
          groupSelectedClips: editCommands.groupSelectedClips, ungroupSelectedClips: editCommands.ungroupSelectedClips,
          pasteSelectedTransition: editCommands.pasteSelectedTransition, pasteClipboard: editCommands.pasteClipboard,
          toggleSnapEnabled: () => state.setSnapEnabled((enabled) => !enabled),
          clearMarkers: trackAndMarkerCommands.clearMarkers, deleteSelectedMarker: trackAndMarkerCommands.deleteSelectedMarker,
          navigateMarker: trackAndMarkerCommands.navigateMarker, addMarker: trackAndMarkerCommands.addMarker,
          rippleTrimToPlayhead: editCommands.rippleTrimToPlayhead,
          navigateEditPoint: trackAndMarkerCommands.navigateEditPoint,
          liftRange: editCommands.liftRange, extractRange: editCommands.extractRange,
          closeSelectedGap: editCommands.closeSelectedGap, deleteSelected: editCommands.deleteSelected,
          onRedo, onUndo,
        })}
      >
        <TimelineToolbar
          docked={docked} simpleMode={simpleMode} projectId={projectId} document={document} readOnly={readOnly}
          playheadSeconds={state.playheadSeconds}
          editPlayheadSeconds={state.editPlayheadSeconds} rangeInSeconds={rangeInSeconds}
          rangeOutSeconds={rangeOutSeconds} rangeStart={editCommands.rangeStart} rangeEnd={editCommands.rangeEnd}
          loopPlaybackEnabled={loopPlaybackEnabled} linkedSelectionEnabled={linkedSelectionEnabled}
          sharedLinkGroupId={selectionState.sharedLinkGroupId} canChangeLinks={selectionState.canChangeLinks}
          canAddEdit={editCommands.canAddEdit} addEditUnavailableReason={editCommands.addEditUnavailableReason}
          canLiftRange={editCommands.canLiftRange} canExtractRange={editCommands.canExtractRange}
          canRippleTrimToPlayhead={editCommands.canRippleTrimToPlayhead} matchFrameClip={editCommands.matchFrameClip}
          selectedClips={selectionState.selectedClips} selectedClipIds={selectedClipIds}
          canToggleClipEnabled={editCommands.canToggleClipEnabled} canGroup={selectionState.canGroup}
          canUngroup={selectionState.canUngroup} canCreateNestedSequence={state.canCreateNestedSequence}
          nestedSequencePending={nestedSequencePending} selectedNestedClip={selectionState.selectedNestedClip}
          selectedNestedMedia={state.selectedNestedMedia} selectedEditPoint={state.selectedEditPoint}
          canCopy={editCommands.canCopy} canDuplicate={editCommands.canDuplicate}
          canCopyTransition={editCommands.canCopyTransition} canDelete={editCommands.canDelete}
          canPaste={editCommands.canPaste} canPasteTransition={editCommands.canPasteTransition}
          canPasteAttributes={editCommands.canPasteAttributes} canCloseSelectedGap={editCommands.canCloseSelectedGap}
          canCloseAllGaps={editCommands.canCloseAllGaps} canUndo={canUndo} canRedo={canRedo}
          snapEnabled={state.snapEnabled} advancedOperationsOpen={state.advancedOperationsOpen}
          trimModeEdit={state.trimModeEdit} activeTrimModeEdits={state.activeTrimModeEdits}
          selectedCutTransition={state.selectedCutTransition} targetedTracks={state.targetedTracks}
          selectedMarker={trackAndMarkerCommands.selectedMarker} captions={trackAndMarkerCommands.captions}
          nativeShellAvailable={trackAndMarkerCommands.nativeShellAvailable} displaySettings={state.displaySettings}
          smoothScrollEnabled={state.smoothScrollEnabled} renderPreviewPending={renderPreviewPending}
          renderPreviews={renderPreviews} previewRangeStart={editCommands.rangeStart} previewRangeEnd={editCommands.rangeEnd}
          hasDefaultVideoTransition={editCommands.defaultTransitionUpdates('video', 'at_playhead').length > 0}
          hasDefaultAudioTransition={editCommands.defaultTransitionUpdates('audio', 'at_playhead').length > 0}
          reviewChangeCount={state.reviewChangeCount} changeFilter={state.changeFilter} selectedChange={state.selectedChange}
          onToggleSnap={() => { state.setSnapEnabled((enabled) => !enabled); state.setSnapGuideTime(null); }}
          onToggleAdvancedOperations={() => state.setAdvancedOperationsOpen((open) => !open)}
          onExitTrimMode={trackAndMarkerCommands.exitTrimMode}
          onAlignSelectedCutTransition={editCommands.alignSelectedCutTransition}
          onSelectAdjacentChange={state.selectAdjacentChange} onChangeFilterChange={state.setChangeFilter}
          onAddTrack={trackAndMarkerCommands.addTrack} onOpenTextClipDraft={trackAndMarkerCommands.openTextClipDraft}
          onNavigateCaption={trackAndMarkerCommands.navigateCaption} onExportCaptions={trackAndMarkerCommands.exportCaptions}
          onNavigateEditPoint={trackAndMarkerCommands.navigateEditPoint} onToggleLinkedSelection={onToggleLinkedSelection}
          onToggleSelectedClipLinks={editCommands.toggleSelectedClipLinks} onAddEdit={editCommands.addEdit}
          onApplyDefaultTransition={editCommands.applyDefaultTransition}
          onApplyDefaultTransitionsToSelection={editCommands.applyDefaultTransitionsToSelection}
          onLiftRange={editCommands.liftRange} onExtractRange={editCommands.extractRange}
          onRippleTrimToPlayhead={editCommands.rippleTrimToPlayhead} onMatchFrame={editCommands.matchFrame}
          onToggleSelectedClipEnabled={editCommands.toggleSelectedClipEnabled}
          onGroupSelectedClips={editCommands.groupSelectedClips} onUngroupSelectedClips={editCommands.ungroupSelectedClips}
          onRequestNestedSequence={state.setNestedSequenceName} onRefreshNestedSequence={onRefreshNestedSequence}
          onExtendSelectedEditToPlayhead={editCommands.extendSelectedEditToPlayhead}
          onCopySelected={editCommands.copySelected} onDuplicateSelected={editCommands.duplicateSelected}
          onCopySelectedTransition={editCommands.copySelectedTransition} onCutSelected={editCommands.cutSelected}
          onPasteClipboard={editCommands.pasteClipboard} onPasteSelectedTransition={editCommands.pasteSelectedTransition}
          onOpenPasteAttributes={() => state.setPasteAttributesOpen(true)} onDeleteSelected={editCommands.deleteSelected}
          onCloseSelectedGap={editCommands.closeSelectedGap} onCloseAllTargetGaps={editCommands.closeAllTargetGaps}
          onUndo={onUndo} onRedo={onRedo} onRangeChange={onRangeChange} onToggleLoopPlayback={onToggleLoopPlayback}
          onSeek={onSeek} onAddMarker={trackAndMarkerCommands.addMarker} onNavigateMarker={trackAndMarkerCommands.navigateMarker}
          onEditSelectedMarker={trackAndMarkerCommands.editSelectedMarker}
          onDeleteSelectedMarker={trackAndMarkerCommands.deleteSelectedMarker}
          onClearMarkers={trackAndMarkerCommands.clearMarkers} onReplaceSettings={onReplaceSettings}
          onZoomToSelection={viewport.zoomToSelection} onFitSequence={() => viewport.changeZoomMultiplier(1)}
          onChangeThumbnailMode={(mode) => state.setDisplaySettings((current) => ({ ...current, thumbnailMode: mode }))}
          onToggleDisplaySetting={state.toggleDisplaySetting}
          onToggleSmoothScroll={() => state.setSmoothScrollEnabled((enabled) => !enabled)}
          onRenderPreview={onRenderPreview} onRequestPendingDestructive={state.setPendingDestructive}
          tools={(
            <TimelineToolStrip
              editTool={state.editTool}
              canRazorTool={state.canRazorTool} canRippleTool={state.canRippleTool} canSlipTool={state.canSlipTool}
              canRollTool={state.canRollTool} canRateTool={state.canRateTool} canSlideTool={state.canSlideTool}
              onChangeTool={(tool) => {
                if (state.trimModeEdit !== null) trackAndMarkerCommands.exitTrimMode();
                if (tool === 'slip' || tool === 'rolling' || tool === 'rate' || tool === 'slide') onShuttle(0);
                state.setEditTool(tool);
                state.clearAllToolPreviews();
              }}
            />
          )}
          viewControls={(
            <>
            <TimelineStatusReadout
              selectedClip={state.selectedClip} selectedClips={selectionState.selectedClips}
              displayedDuration={viewport.displayedDuration} ratePreviewDuration={state.ratePreviewDuration}
              selectedChange={state.selectedChange} previousDuration={state.changeProjection.previousDuration}
              currentDuration={state.changeProjection.currentDuration} onInspectClip={onInspectClip}
              onZoomToSelection={viewport.zoomToSelection}
            />
            <TimelineViewControls
              effectiveZoomMultiplier={viewport.effectiveZoomMultiplier} maximumZoomMultiplier={viewport.maximumZoomMultiplier}
              pixelsPerSecond={viewport.scale.pixelsPerSecond} fps={document.fps} viewportWidth={viewport.viewportWidth}
              contentWidth={viewport.contentWidth} scrollLeft={viewport.scrollLeft}
              onZoom={viewport.changeZoomMultiplier}
              onScroll={viewport.setTimelineScroll}
            />
            </>
          )}
        />


        <TimelineRulerBar
          seconds={visiblePlayheadSeconds} durationSeconds={document.duration_seconds} fps={document.fps}
          timeDisplayMode={timeDisplayMode} onTimeDisplayModeChange={onTimeDisplayModeChange} onSeek={onSeek}
          contentWidth={viewport.contentWidth} scrollLeft={viewport.scrollLeft} ticks={viewport.ticks}
          renderPreviewSegments={renderPreviewSegments} scale={viewport.scale} scrubHandlers={viewport.scrubHandlers}
        />

        {state.reviewChangeCount === 0 ? null : (
          <TimelineReviewLane
            changes={state.displayedChanges} selectedChange={state.selectedChange} rippleChange={state.rippleChange}
            scale={viewport.scale} contentWidth={viewport.contentWidth} scrollLeft={viewport.scrollLeft}
            onSelectChange={(change) => {
              if (change.current === null) return;
              onSelectClip(change.current.id);
              onSeek(change.current.placement.start);
            }}
            onRevertReview={onRevertReview} canRevertReview={canRevertReview && !readOnly}
          />
        )}

        <TimelineTrackGrid
          simpleMode={simpleMode}
          document={document} readOnly={readOnly} viewportRef={viewport.viewportRef}
          timelineScrollLeftRef={viewport.timelineScrollLeftRef} setScrollLeft={viewport.setScrollLeft}
          viewportWidth={viewport.viewportWidth} contentWidth={viewport.contentWidth}
          thumbnailWindowStartPx={viewport.thumbnailWindowStartPx} thumbnailWindowEndPx={viewport.thumbnailWindowEndPx}
          scale={viewport.scale} compactRows={viewport.compactRows} editTool={state.editTool}
          renderedTracks={state.renderedTracks} eventsPending={state.eventsPending} combatMarkers={state.combatMarkers} eventClips={state.eventClips} selectedClipId={selectedClipId}
          selectedClipIdSet={selectionState.selectedClipIdSet} selectedTransition={state.selectedTransition}
          selectedGap={state.selectedGap} displaySettings={state.displaySettings} selectedEditPoint={state.selectedEditPoint}
          deliveryStateByClipId={deliveryStateByClipId} sourceMarkersByAssetId={sourceMarkersByAssetId}
          outOfSyncFramesByClipId={state.outOfSyncFramesByClipId} changeByClipId={state.changeByClipId}
          ghostChanges={state.ghostChanges} activeSnapPoints={state.activeSnapPoints}
          nonStoryTrackIds={state.nonStoryTrackIds} targetTrackIdSet={state.targetTrackIdSet}
          syncLockedTrackIdSet={state.syncLockedTrackIdSet} crossTrackTargetId={state.crossTrackTargetId}
          playheadSeconds={state.playheadSeconds} trackHeights={state.trackHeights}
          collapsedTrackRows={state.collapsedTrackRows} editableSelectedTrackGroups={selectionState.editableSelectedTrackGroups}
          mediaDropPreview={marqueeAndDrop.mediaDropPreview} selectedTrimModeEditKeys={state.selectedTrimModeEditKeys}
          trimModeActive={state.trimModeEdit !== null} selectedMarkerId={state.selectedMarkerId}
          marqueeBounds={marqueeAndDrop.marqueeBounds} gridPointerHandlers={marqueeAndDrop.gridPointerHandlers}
          onSeekFromPointer={viewport.seekFromPointer} onOpenClipContextMenu={state.setClipContextMenu}
          onSelectClip={onSelectClip} onSelectClips={onSelectClips} onSelectTransition={state.setSelectedTransition}
          onSelectGap={state.setSelectedGap} onSelectEditPoint={state.setSelectedEditPoint}
          onPromoteClip={onPromoteClip} onInspectClip={onInspectClip} onOpenNestedSequence={onOpenNestedSequence}
          onRestoreClipSync={editCommands.restoreClipSync} onSeek={onSeek} onSeekIntoClip={state.seekIntoClip}
          onAddEditAt={editCommands.addEditAt} onReplaceClip={onReplaceClip} onReplaceTrack={onReplaceTrack}
          onReplaceTrackClips={onReplaceTrackClips} onRequestRemoveTrack={trackAndMarkerCommands.requestRemoveTrack}
          onSnapGuideChange={state.setSnapGuideTime} onReorderTrack={trackAndMarkerCommands.reorderTrack}
          onTargetTrack={onTargetTrack} onToggleSyncLock={onToggleSyncLock}
          onPreviewCrossTrackTarget={trackAndMarkerCommands.previewCrossTrackTarget}
          onMoveSelectionAcrossTrack={trackAndMarkerCommands.moveSelectionAcrossTrack}
          onUpdateTrackHeight={state.updateTrackHeight} onToggleTrackCollapse={state.toggleTrackCollapse}
          onDragAutoScroll={viewport.updateDragAutoScroll} onReplaceTrackClipGroups={onReplaceTrackClipGroups}
          onPreviewClips={onPreviewClips}
          onRollingPreviewChange={(preview) => { state.setRollingPreviewTime(preview?.editTime ?? null); onPreviewRollingEdit(preview); }}
          onSlidePreviewChange={(preview) => { state.setSlidePreviewTime(preview?.startTime ?? null); onPreviewSlideEdit(preview); }}
          onStopTransport={() => onShuttle(0)} onRatePreviewDurationChange={state.setRatePreviewDuration}
          onToggleTrimModeEdit={trackAndMarkerCommands.toggleTrimModeEdit}
          onPreviewMediaDrop={marqueeAndDrop.previewMediaDrop}
          onClearMediaDropPreview={() => marqueeAndDrop.setMediaDropPreview(null)}
          onCommitMediaDrop={marqueeAndDrop.commitMediaDrop}
          onPreviewEmptyAreaMediaDrop={marqueeAndDrop.previewEmptyAreaMediaDrop}
          onCommitEmptyAreaMediaDrop={marqueeAndDrop.commitEmptyAreaMediaDrop}
          onSelectMarker={state.setSelectedMarkerId}
          onEditMarker={(marker) => { state.setSelectedMarkerId(marker.id); state.setMarkerDraft({ ...marker }); }}
          onReplaceMarkers={onReplaceMarkers}
        />


        <TimelinePlayheadOverlay
          timeDisplayMode={timeDisplayMode}
          durationSeconds={document.duration_seconds} fps={document.fps} playheadSeconds={state.playheadSeconds}
          visiblePlayheadSeconds={visiblePlayheadSeconds} playheadViewportPx={playheadViewportPx}
          snapGuideTime={state.snapGuideTime} rangeStart={editCommands.rangeStart} rangeEnd={editCommands.rangeEnd}
          agentCursorTimeSeconds={resolvedAgentCursorTime}
          agentCursorLabel={agentCursor?.label ?? null}
          scale={viewport.scale} scrollLeft={viewport.scrollLeft} onSeek={onSeek}
          scrubHandlers={viewport.scrubHandlers} onNavigateEditPoint={trackAndMarkerCommands.navigateEditPoint}
        />

        <TimelineDialogsAndMenus
          document={document} selectedClipIds={selectedClipIds} selectedClips={selectionState.selectedClips}
          editableSelectedTrackGroups={selectionState.editableSelectedTrackGroups}
          nestedSequenceName={state.nestedSequenceName} canCreateNestedSequence={state.canCreateNestedSequence}
          onNestedSequenceNameChange={state.setNestedSequenceName} onCreateNestedSequence={onCreateNestedSequence}
          pasteAttributesOpen={state.pasteAttributesOpen} canPasteAttributes={editCommands.canPasteAttributes}
          pasteAttributeSource={editCommands.pasteAttributeSource}
          pasteAttributeSelection={state.pasteAttributeSelection}
          onPasteAttributeSelectionChange={state.setPasteAttributeSelection}
          onApplyPasteAttributes={editCommands.applyPasteAttributes}
          onClosePasteAttributes={() => state.setPasteAttributesOpen(false)}
          textDraft={state.textDraft} onTextDraftChange={state.setTextDraft}
          onInsertTextClip={trackAndMarkerCommands.insertTextClip}
          clipContextMenu={state.clipContextMenu} onCloseClipContextMenu={() => state.setClipContextMenu(null)}
          canAddEdit={editCommands.canAddEdit} canCopy={editCommands.canCopy} canDuplicate={editCommands.canDuplicate}
          canToggleClipEnabled={editCommands.canToggleClipEnabled} canDelete={editCommands.canDelete}
          onInspectClip={onInspectClip} onAddEdit={editCommands.addEdit} onCopySelected={editCommands.copySelected}
          onDuplicateSelected={editCommands.duplicateSelected}
          onToggleSelectedClipEnabled={editCommands.toggleSelectedClipEnabled}
          onDeleteSelected={editCommands.deleteSelected} pendingDestructive={state.pendingDestructive}
          onClosePendingDestructive={() => state.setPendingDestructive(null)}
          onRemoveTrack={onRemoveTrack} onClearRenderPreviews={onClearRenderPreviews}
          markerDraft={state.markerDraft} onMarkerDraftChange={state.setMarkerDraft}
          onReplaceMarkers={onReplaceMarkers} onClearSelectedMarker={() => state.setSelectedMarkerId(null)}
        />
      </ReviewPanel>
    </div>
  );
}
