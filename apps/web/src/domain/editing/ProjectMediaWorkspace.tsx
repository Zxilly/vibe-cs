import { t } from '@lingui/core/macro';
import { useEffect, useMemo, useState } from 'react';

import type { MediaAsset, MulticamSyncMethod, TimelineClip } from '../../shared/desktop/dto';
import { mediaAssetEditDuration, projectMediaAssetKind } from './mediaDrag';
import {
  isManagedRecordingTakeAsset,
  isTextEditingTarget,
  mediaSourceDetail,
  projectMediaItems,
} from './mediaWorkspace/mediaWorkspaceHelpers';
import { ProjectMediaBrowser } from './mediaWorkspace/ProjectMediaBrowser';
import {
  AutomateSequenceDialog,
  CreateMulticamDialog,
  DeleteMediaAssetDialog,
} from './mediaWorkspace/ProjectMediaDialogs';
import { SourceActionBar } from './mediaWorkspace/SourceActionBar';
import { SourceMonitor } from './mediaWorkspace/SourceMonitor';
import {
  EMPTY_DELIVERY_STATES,
  type AutomateToSequenceRequest,
  type CreateMulticamRequest,
  type MediaStateFilter,
  type ProjectMediaView,
  type ProjectMediaWorkspaceProps,
  type ProjectSourcePatch,
  type ProjectSourcePatchTargets,
  type ProjectSourceRange,
} from './mediaWorkspace/types';

export type {
  AutomateToSequenceRequest,
  CreateMulticamRequest,
  ProjectMediaWorkspaceProps,
  ProjectSourcePatch,
  ProjectSourcePatchTargets,
  ProjectSourceRange,
};

export function ProjectMediaWorkspace({
  assets,
  timelineTracks,
  deliveryStateByClipId = EMPTY_DELIVERY_STATES,
  projectFps,
  selectedTimelineClipId,
  matchedSourceFrame,
  previewEpoch = 0,
  simpleMode = false,
  pending,
  busy,
  canEditAsset,
  sourcePatchTargets,
  importAvailable,
  relinkAvailable,
  importing,
  sourceActive,
  onShowSource,
  children,
  onCreateFromDemo,
  onSelectTimelineClip,
  onImport,
  onImportPaths,
  onInsert,
  onOverwrite,
  canReplace,
  onReplace,
  onRelink,
  onDelete,
  onReplaceAssetMarkers,
  proxiesEnabled,
  generatingProxyAssetId,
  proxyCleanupBusy,
  sequenceMarkerCount,
  onGenerateProxy,
  onToggleProxies,
  onCleanupProxies,
  onAutomateToSequence,
  onCreateMulticam,
}: ProjectMediaWorkspaceProps) {
  const [query, setQuery] = useState('');
  const [stateFilter, setStateFilter] = useState<MediaStateFilter>('all');
  const [view, setView] = useState<ProjectMediaView>('list');
  const [selectedKey, setSelectedKey] = useState<string | null>(null);
  const [sourceTimes, setSourceTimes] = useState<Readonly<Record<string, number>>>({});
  const [sourceRanges, setSourceRanges] = useState<Readonly<Record<string, ProjectSourceRange>>>({});
  const [sourcePatches, setSourcePatches] = useState<Readonly<Record<string, ProjectSourcePatch>>>({});
  const [deleteCandidate, setDeleteCandidate] = useState<MediaAsset | null>(null);
  const [deleteSubmitting, setDeleteSubmitting] = useState(false);
  const [deleteError, setDeleteError] = useState<string | null>(null);
  const [automateOpen, setAutomateOpen] = useState(false);
  const [automateSelection, setAutomateSelection] = useState<readonly string[]>([]);
  const [automateOrdering, setAutomateOrdering] = useState<'project' | 'selection'>('project');
  const [automatePlacement, setAutomatePlacement] = useState<'sequential' | 'markers'>('sequential');
  const [automateMethod, setAutomateMethod] = useState<'insert' | 'overwrite'>('insert');
  const [automateTransitions, setAutomateTransitions] = useState(false);
  const [multicamOpen, setMulticamOpen] = useState(false);
  const [multicamSelection, setMulticamSelection] = useState<readonly string[]>([]);
  const [multicamSyncMethod, setMulticamSyncMethod] = useState<MulticamSyncMethod>('audio');
  const [multicamMarkerLabel, setMulticamMarkerLabel] = useState('');
  const [multicamSwitchAudio, setMulticamSwitchAudio] = useState(false);

  const items = useMemo(
    () => projectMediaItems(timelineTracks, assets, deliveryStateByClipId),
    [assets, deliveryStateByClipId, timelineTracks],
  );
  const repeatedNames = useMemo(() => {
    const names = new Set<string>();
    const repeated = new Set<string>();
    for (const item of items) {
      if (names.has(item.name)) repeated.add(item.name);
      names.add(item.name);
    }
    return repeated;
  }, [items]);

  useEffect(() => {
    // oxlint-disable-next-line react/set-state-in-effect -- follows the timeline's selected clip into the media list
    if (selectedTimelineClipId !== null) setSelectedKey(`clip:${selectedTimelineClipId}`);
  }, [selectedTimelineClipId]);
  useEffect(() => {
    if (matchedSourceFrame === null) return;
    onShowSource();
    const key = `clip:${matchedSourceFrame.clipId}`;
    // oxlint-disable-next-line react/set-state-in-effect -- selects the clip a match-frame request names and seeks it to that frame
    setSelectedKey(key);
    setSourceTimes((current) => ({ ...current, [key]: matchedSourceFrame.sourceTime }));
  }, [matchedSourceFrame, onShowSource]);
  useEffect(() => {
    // oxlint-disable-next-line react/set-state-in-effect -- drops a selection whose item left the list
    if (selectedKey !== null && !items.some((item) => item.key === selectedKey)) setSelectedKey(null);
  }, [items, selectedKey]);

  const selected = items.find((item) => item.key === selectedKey) ?? null;
  const normalizedQuery = query.trim().toLocaleLowerCase();
  const filtered = useMemo(() => items.filter((item) => (
    (stateFilter === 'all' || (stateFilter === 'used' && item.timelineClip !== null) || item.state === stateFilter || (stateFilter === 'planned' && item.state === 'stale'))
    && (normalizedQuery === '' || item.name.toLocaleLowerCase().includes(normalizedQuery))
  )), [items, normalizedQuery, stateFilter]);
  const selectedSourceAsset = selected?.sourceAsset ?? null;
  const selectedSourceDetail = selected === null ? null
    : selected.timelineClip?.capture_intent != null ? mediaSourceDetail(selected)
      : selectedSourceAsset?.path ?? selected.name;
  const automateAssets = assets.filter((asset) => !isManagedRecordingTakeAsset(asset)
    && projectMediaAssetKind(asset) === 'video'
    && asset.metadata_status.status === 'ready'
    && mediaAssetEditDuration(asset) !== null);
  const selectedDuration = selected?.durationSeconds ?? 0;
  const defaultSourceRange = useMemo<ProjectSourceRange>(
    () => selected?.timelineClip === null || selected?.timelineClip === undefined
      ? { sourceIn: 0, sourceOut: selectedDuration }
      : {
          sourceIn: selected.timelineClip.placement.source_in,
          sourceOut: selected.timelineClip.placement.source_out,
        },
    [selected?.timelineClip, selectedDuration],
  );
  const selectedSourceRange = selected === null ? defaultSourceRange : sourceRanges[selected.key] ?? defaultSourceRange;
  const selectedSourceTime = selected === null
    ? 0
    : sourceTimes[selected.key] ?? selectedSourceRange.sourceIn;
  const setSelectedSourceTime = (time: number) => {
    if (selected === null) return;
    setSourceTimes((current) => ({
      ...current,
      [selected.key]: Math.min(selectedDuration, Math.max(0, time)),
    }));
  };
  const setSelectedSourceRange = (range: ProjectSourceRange) => {
    if (selected === null) return;
    setSourceRanges((current) => ({ ...current, [selected.key]: range }));
  };
  const defaultSourcePatch: ProjectSourcePatch = {
    video: selected?.kind === 'video',
    audio: selectedSourceAsset?.has_audio === true,
  };
  const selectedSourcePatch = selected === null
    ? defaultSourcePatch
    : sourcePatches[selected.key] ?? defaultSourcePatch;
  const selectedSourcePatchTargets = selectedSourceAsset === null
    ? { video: null, audio: null }
    : sourcePatchTargets(selectedSourceAsset, selectedSourcePatch);
  const setSelectedSourcePatch = (sourcePatch: ProjectSourcePatch) => {
    if (selected === null) return;
    setSourcePatches((current) => ({ ...current, [selected.key]: sourcePatch }));
  };
  const sourceEditDisabledReason = busy
    ? t`上一个操作还在进行，请稍候`
    : selectedSourceAsset === null
      ? t`请选择可用素材`
      : selectedSourceAsset.metadata_status.status !== 'ready' || mediaAssetEditDuration(selectedSourceAsset) === null
        ? t`素材尚未就绪`
        : !selectedSourcePatch.video && !selectedSourcePatch.audio
          ? t`请至少启用 V 或 A 源声道`
          : !canEditAsset(selectedSourceAsset, selectedSourcePatch)
            ? t`没有可用的未锁定目标轨道`
            : undefined;
  const canEditSource = sourceEditDisabledReason === undefined;
  const importDisabledReason = !importAvailable
    ? t`仅桌面端支持导入本地素材`
    : importing
      ? t`正在导入素材…`
      : undefined;
  const relinkDisabledReason = !relinkAvailable
    ? t`仅桌面端支持重新定位源文件`
    : busy
      ? t`上一个操作还在进行，请稍候`
      : undefined;
  const canReplaceSource = selectedSourceAsset !== null
    && selectedSourceAsset.metadata_status.status === 'ready'
    && !busy
    && canReplace(selectedSourceAsset, selectedSourceRange);

  // Unrecorded Demo clips have no source media; the Program Monitor renders their 3D rehearsal at the clip's timeline position.
  const previewInProgram = (clip: TimelineClip) => onSelectTimelineClip(clip.id, clip.placement.start);

  const openDeleteDialog = (asset: MediaAsset) => {
    setDeleteError(null);
    setDeleteCandidate(asset);
  };
  const closeDeleteDialog = () => {
    if (deleteSubmitting || busy) return;
    setDeleteError(null);
    setDeleteCandidate(null);
  };
  const confirmDeleteAsset = () => {
    if (deleteCandidate === null || deleteSubmitting || busy) return;
    const candidate = deleteCandidate;
    setDeleteError(null);
    const result = onDelete(candidate);
    if (result !== null && typeof result === 'object' && 'then' in result && typeof result.then === 'function') {
      setDeleteSubmitting(true);
      void result.then(
        () => {
          setDeleteSubmitting(false);
          setDeleteCandidate(null);
        },
        (cause: unknown) => {
          setDeleteSubmitting(false);
          setDeleteError(cause instanceof Error && cause.message.trim() !== ''
            ? cause.message
            : t`没能移除素材，请重试。`);
        },
      );
      return;
    }
    setDeleteCandidate(null);
  };

  useEffect(() => {
    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.ctrlKey || event.metaKey || event.altKey) return;
      if (!canEditSource || selectedSourceAsset === null || isTextEditingTarget(event.target)) return;
      if (globalThis.document.querySelector('[data-overlay="dialog-backdrop"], [data-overlay="drawer"]') !== null) return;
      if (event.key === ',') {
        event.preventDefault();
        onInsert(selectedSourceAsset, selectedSourceRange, selectedSourcePatch);
      } else if (event.key === '.') {
        event.preventDefault();
        onOverwrite(selectedSourceAsset, selectedSourceRange, selectedSourcePatch);
      }
    };
    globalThis.addEventListener('keydown', handleKeyDown);
    return () => globalThis.removeEventListener('keydown', handleKeyDown);
  }, [canEditSource, onInsert, onOverwrite, selectedSourceAsset, selectedSourcePatch, selectedSourceRange]);

  const project = (
    <ProjectMediaBrowser
      simpleMode={simpleMode}
      query={query}
      normalizedQuery={normalizedQuery}
      stateFilter={stateFilter}
      view={view}
      pending={pending}
      busy={busy}
      importAvailable={importAvailable}
      importing={importing}
      importDisabledReason={importDisabledReason}
      relinkAvailable={relinkAvailable}
      relinkDisabledReason={relinkDisabledReason}
      proxiesEnabled={proxiesEnabled}
      generatingProxyAssetId={generatingProxyAssetId}
      proxyCleanupBusy={proxyCleanupBusy}
      selected={selected}
      selectedKey={selectedKey}
      filtered={filtered}
      repeatedNames={repeatedNames}
      automateAssets={automateAssets}
      sourcePatches={sourcePatches}
      canEditAsset={canEditAsset}
      onQueryChange={setQuery}
      onStateFilterChange={setStateFilter}
      onViewChange={setView}
      onSelectKey={setSelectedKey}
      onShowSource={onShowSource}
      onCreateFromDemo={onCreateFromDemo}
      onSelectTimelineClip={onSelectTimelineClip}
      onImport={onImport}
      onImportPaths={onImportPaths}
      onInsert={onInsert}
      onOverwrite={onOverwrite}
      onRelink={onRelink}
      onOpenDeleteDialog={openDeleteDialog}
      onGenerateProxy={onGenerateProxy}
      onToggleProxies={onToggleProxies}
      onCleanupProxies={onCleanupProxies}
      onOpenAutomate={() => {
        setAutomateSelection(automateAssets.map((asset) => asset.id));
        setAutomateOpen(true);
      }}
      onOpenMulticam={() => {
        setMulticamSelection(automateAssets.map((asset) => asset.id));
        setMulticamOpen(true);
      }}
    />
  );

  const source = (
    <section aria-label={t`源预览`} className="grid h-full min-h-0 min-w-0 grid-cols-[minmax(0,1fr)] grid-rows-[minmax(0,1fr)_auto] overflow-hidden bg-bg">
      <SourceMonitor
        key={previewEpoch}
        active={sourceActive}
        item={selected}
        fps={projectFps}
        sourceTime={selectedSourceTime}
        sourceRange={selectedSourceRange}
        onSourceTimeChange={setSelectedSourceTime}
        onSourceRangeChange={setSelectedSourceRange}
        busy={busy}
        onReplaceAssetMarkers={onReplaceAssetMarkers}
        onPreviewInProgram={previewInProgram}
      />
      <SourceActionBar
        selected={selected}
        selectedSourceAsset={selectedSourceAsset}
        selectedSourceDetail={selectedSourceDetail}
        selectedSourceRange={selectedSourceRange}
        selectedSourcePatch={selectedSourcePatch}
        selectedSourcePatchTargets={selectedSourcePatchTargets}
        busy={busy}
        relinkAvailable={relinkAvailable}
        relinkDisabledReason={relinkDisabledReason}
        canEditSource={canEditSource}
        sourceEditDisabledReason={sourceEditDisabledReason}
        canReplaceSource={canReplaceSource}
        generatingProxyAssetId={generatingProxyAssetId}
        onSetSourcePatch={setSelectedSourcePatch}
        onPreviewInProgram={previewInProgram}
        onRelink={onRelink}
        onOpenDeleteDialog={openDeleteDialog}
        onGenerateProxy={onGenerateProxy}
        onInsert={onInsert}
        onOverwrite={onOverwrite}
        onReplace={onReplace}
      />
    </section>
  );

  return (
    <>
      {children({ project, source })}
      <AutomateSequenceDialog
        open={automateOpen}
        automateAssets={automateAssets}
        selection={automateSelection}
        ordering={automateOrdering}
        placement={automatePlacement}
        method={automateMethod}
        transitions={automateTransitions}
        sequenceMarkerCount={sequenceMarkerCount}
        onSelectionChange={setAutomateSelection}
        onOrderingChange={setAutomateOrdering}
        onPlacementChange={setAutomatePlacement}
        onMethodChange={setAutomateMethod}
        onTransitionsChange={setAutomateTransitions}
        onConfirm={onAutomateToSequence}
        onClose={() => setAutomateOpen(false)}
      />
      <CreateMulticamDialog
        open={multicamOpen}
        automateAssets={automateAssets}
        selection={multicamSelection}
        syncMethod={multicamSyncMethod}
        markerLabel={multicamMarkerLabel}
        switchAudio={multicamSwitchAudio}
        onSelectionChange={setMulticamSelection}
        onSyncMethodChange={setMulticamSyncMethod}
        onMarkerLabelChange={setMulticamMarkerLabel}
        onSwitchAudioChange={setMulticamSwitchAudio}
        onConfirm={onCreateMulticam}
        onClose={() => setMulticamOpen(false)}
      />
      <DeleteMediaAssetDialog
        open={deleteCandidate !== null}
        busy={busy}
        submitting={deleteSubmitting}
        error={deleteError}
        onConfirm={confirmDeleteAsset}
        onClose={closeDeleteDialog}
      />
    </>
  );
}
