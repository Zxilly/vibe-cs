import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import {
  ChevronLeft,
  ChevronRight,
  CircleDashed,
  Ellipsis,
  FileAudio2,
  FileVideo2,
  FolderInput,
  Grid2X2,
  Gauge,
  Link2,
  List,
  MonitorPlay,
  Pause,
  Play,
  BookmarkPlus,
  Search,
  Trash2,
} from 'lucide-react';
import { useEffect, useMemo, useRef, useState, type ReactNode } from 'react';

import { mediaAssetStreamPath, mediaAssetThumbnailPath } from '../../data/mediaAssets';
import { useNativeShell } from '../../data/nativeShell';
import { Empty, Skeleton } from '../../design/data';
import { OverflowMenu, type OverflowMenuItem } from '../../design/layout';
import { Alert, Dialog, Drawer, Tooltip } from '../../design/feedback';
import { Button, Checkbox, Input, NativeSelect, Seg, Surface, cn } from '../../design/primitives';
import type { EditorMarker, MediaAsset, MulticamSyncMethod, TimelineClip, TimelineClipMaterializationState, TimelineTrack } from '../../shared/desktop/dto';
import { DEFAULT_TIMELINE_MARKER_COLOR, formatTimecode } from '../../design/timeline';
import {
  clearProjectMediaDrag,
  isStillImageMediaAsset,
  mediaAssetEditDuration,
  projectMediaAssetKind,
  writeProjectMediaDrag,
} from './mediaDrag';
import { resolveTimelineMaterial } from './timelineMaterial';
import type { SourceMediaPatch } from './sourceMediaEditing';
import { MarkerEditorFields, normalizeEditorMarker } from './MarkerEditorFields';

export interface ProjectMediaWorkspaceProps {
  /** Relinking replaces decoded source media without discarding panel view state. */
  readonly previewEpoch?: number;
  readonly assets: readonly MediaAsset[];
  readonly timelineTracks: readonly TimelineTrack[];
  readonly deliveryStateByClipId?: ReadonlyMap<string, TimelineClipMaterializationState>;
  readonly projectFps: number;
  readonly selectedTimelineClipId: string | null;
  readonly matchedSourceFrame: { readonly clipId: string; readonly sourceTime: number } | null;
  readonly pending: boolean;
  readonly readOnly: boolean;
  readonly busy: boolean;
  readonly canEditAsset: (asset: MediaAsset, sourcePatch: ProjectSourcePatch) => boolean;
  readonly sourcePatchTargets: (asset: MediaAsset, sourcePatch: ProjectSourcePatch) => ProjectSourcePatchTargets;
  readonly importAvailable: boolean;
  readonly relinkAvailable: boolean;
  readonly importing: boolean;
  readonly sourceActive: boolean;
  readonly onShowSource: () => void;
  readonly children: (panels: { readonly project: ReactNode; readonly source: ReactNode }) => ReactNode;
  readonly onCreateFromDemo: () => void;
  readonly onSelectTimelineClip: (clipId: string, startSeconds: number) => void;
  readonly onRequestRecording: (clipId: string) => void;
  readonly onImport: () => void;
  readonly onInsert: (asset: MediaAsset, sourceRange: ProjectSourceRange, sourcePatch: ProjectSourcePatch) => void;
  readonly onOverwrite: (asset: MediaAsset, sourceRange: ProjectSourceRange, sourcePatch: ProjectSourcePatch) => void;
  readonly canReplace: (asset: MediaAsset, sourceRange: ProjectSourceRange) => boolean;
  readonly onReplace: (asset: MediaAsset, sourceRange: ProjectSourceRange) => void;
  readonly onRelink: (asset: MediaAsset) => void;
  readonly onDelete: (asset: MediaAsset) => void | Promise<unknown>;
  readonly onReplaceAssetMarkers: (asset: MediaAsset, markers: readonly EditorMarker[]) => void;
  readonly proxiesEnabled: boolean;
  readonly generatingProxyAssetId: string | null;
  readonly proxyCleanupBusy: boolean;
  readonly sequenceMarkerCount: number;
  readonly onGenerateProxy: (asset: MediaAsset) => void;
  readonly onToggleProxies: () => void;
  readonly onCleanupProxies: () => void;
  readonly onAutomateToSequence: (request: AutomateToSequenceRequest) => void;
  readonly onCreateMulticam: (request: CreateMulticamRequest) => void;
}

export interface AutomateToSequenceRequest {
  readonly assets: readonly MediaAsset[];
  readonly placement: 'sequential' | 'markers';
  readonly method: 'insert' | 'overwrite';
  readonly applyDefaultTransitions: boolean;
}

export interface CreateMulticamRequest {
  readonly assets: readonly MediaAsset[];
  readonly syncMethod: MulticamSyncMethod;
  readonly markerLabel: string | null;
  readonly switchAudio: boolean;
}

export interface ProjectSourceRange {
  readonly sourceIn: number;
  readonly sourceOut: number;
}

export type ProjectSourcePatch = SourceMediaPatch;

export interface ProjectSourcePatchTargets {
  readonly video: string | null;
  readonly audio: string | null;
}

type MediaStateFilter = 'all' | 'planned' | 'recorded' | 'imported';
type ProjectMediaView = 'list' | 'icon';
const EMPTY_DELIVERY_STATES = new Map<string, TimelineClipMaterializationState>();

type ProjectMediaItem = {
  readonly key: string;
  readonly name: string;
  readonly durationSeconds: number | null;
  readonly kind: 'video' | 'audio';
  readonly state: 'planned' | 'recorded' | 'stale' | 'imported';
  readonly previewAssetId: string | null;
  readonly isStillImage: boolean;
  readonly timelineClip: TimelineClip | null;
  readonly sourceAsset: MediaAsset | null;
};

export function ProjectMediaWorkspace({
  assets,
  timelineTracks,
  deliveryStateByClipId = EMPTY_DELIVERY_STATES,
  projectFps,
  selectedTimelineClipId,
  matchedSourceFrame,
  previewEpoch = 0,
  pending,
  readOnly,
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
  onRequestRecording,
  onImport,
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
    (stateFilter === 'all' || item.state === stateFilter || (stateFilter === 'planned' && item.state === 'stale'))
    && (normalizedQuery === '' || item.name.toLocaleLowerCase().includes(normalizedQuery))
  )), [items, normalizedQuery, stateFilter]);
  const plannedItems = filtered.filter((item) => item.state === 'planned' || item.state === 'stale');
  const recordedItems = filtered.filter((item) => item.state === 'recorded');
  const importedItems = filtered.filter((item) => item.timelineClip === null);
  const selectedSourceAsset = selected?.sourceAsset ?? null;
  const selectedSourceDetail = selected === null ? null
    : selected.timelineClip?.capture_intent != null ? mediaSourceDetail(selected)
      : selectedSourceAsset?.path ?? selected.name;
  const automateAssets = assets.filter((asset) => projectMediaAssetKind(asset) === 'video'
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
  const sourceEditDisabledReason = readOnly
    ? t`Agent 正在编辑，完成后才能插入或覆盖`
    : busy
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
    && !readOnly
    && !busy
    && canReplace(selectedSourceAsset, selectedSourceRange);
  const multicamMissingAudio = multicamSyncMethod === 'audio'
    && multicamSelection.some((id) => automateAssets.find((asset) => asset.id === id)?.has_audio !== true);
  const multicamDisabledReason = multicamSelection.length < 2
    ? t`请至少选择 2 个摄像机角度`
    : multicamSyncMethod === 'marker' && multicamMarkerLabel.trim() === ''
      ? t`请输入用于同步的标记名称`
      : multicamMissingAudio
        ? t`所选素材中包含无音轨视频，请改用时间码或标记同步`
        : undefined;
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
  const buildItemActions = (item: ProjectMediaItem): readonly OverflowMenuItem[] => {
    const asset = item.sourceAsset;
    const itemsList: OverflowMenuItem[] = [
      {
        id: 'inspect-source',
        label: t`检查源片段`,
        onSelect: () => {
          setSelectedKey(item.key);
          if (item.timelineClip !== null) {
            onSelectTimelineClip(item.timelineClip.id, item.timelineClip.placement.start);
          }
          onShowSource();
        },
      },
    ];
    if ((item.state === 'planned' || item.state === 'stale') && item.timelineClip !== null) {
      const clipId = item.timelineClip.id;
      itemsList.push({
        id: 'record',
        label: t`录制此片段`,
        disabled: readOnly || busy,
        disabledReason: readOnly ? t`Agent 正在编辑` : busy ? t`请稍候` : undefined,
        onSelect: () => onRequestRecording(clipId),
      });
    }
    if (asset !== null) {
      const itemDuration = item.durationSeconds ?? 0;
      const range = item.timelineClip === null
        ? { sourceIn: 0, sourceOut: itemDuration }
        : { sourceIn: item.timelineClip.placement.source_in, sourceOut: item.timelineClip.placement.source_out };
      const patch: ProjectSourcePatch = sourcePatches[item.key] ?? {
        video: item.kind === 'video',
        audio: asset.has_audio,
      };
      const editBlocked = readOnly
        ? t`Agent 正在编辑`
        : busy
          ? t`请稍候`
          : asset.metadata_status.status !== 'ready' || mediaAssetEditDuration(asset) === null
            ? t`素材尚未就绪`
            : !canEditAsset(asset, patch)
              ? t`无可用目标轨道`
              : undefined;
      const proxySupported = projectMediaAssetKind(asset) === 'video' && !isStillImageMediaAsset(asset);
      const proxyGenerating = generatingProxyAssetId === asset.id || asset.proxy_status.status === 'generating';
      itemsList.push(
        {
          id: 'insert',
          label: t`在播放头插入`,
          disabled: editBlocked !== undefined,
          disabledReason: editBlocked,
          onSelect: () => onInsert(asset, range, patch),
        },
        {
          id: 'overwrite',
          label: t`在播放头覆盖`,
          disabled: editBlocked !== undefined,
          disabledReason: editBlocked,
          onSelect: () => onOverwrite(asset, range, patch),
        },
        {
          id: 'relink',
          label: t`重新定位源文件…`,
          disabled: !relinkAvailable || busy,
          disabledReason: relinkDisabledReason,
          onSelect: () => onRelink(asset),
        },
        {
          id: 'proxy',
          label: asset.proxy_status.status === 'ready' ? t`重新生成代理` : t`生成代理`,
          disabled: !proxySupported || busy || proxyGenerating,
          disabledReason: !proxySupported
            ? t`仅视频素材支持`
            : proxyGenerating
              ? t`正在生成代理`
              : busy
                ? t`请稍候`
                : undefined,
          onSelect: () => onGenerateProxy(asset),
        },
        {
          id: 'delete',
          label: t`从项目移除`,
          tone: 'destructive',
          separatorBefore: true,
          disabled: item.timelineClip !== null || busy,
          disabledReason: item.timelineClip !== null
            ? t`时间线上正在使用`
            : busy
              ? t`请稍候`
              : undefined,
          onSelect: () => openDeleteDialog(asset),
        },
      );
    }
    return itemsList;
  };

  useEffect(() => {
    const handleKeyDown = (event: KeyboardEvent) => {
      if (!canEditSource || selectedSourceAsset === null || isTextEditingTarget(event.target)) return;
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
    <section
      className="@container flex h-full min-h-0 min-w-0 flex-col overflow-hidden bg-bg"
      aria-label={t`项目素材`}
    >
      <header data-project-media-toolbar className="min-w-0 flex-none border-b border-divider bg-surface-chrome/40 px-3 py-2">
        <div className="flex min-w-0 items-center gap-1.5">
          <Button
            size="sm"
            variant="secondary"
            title={t`Demo 选材`}
            className="gap-1.5 @max-[380px]:size-[var(--h-ctl-sm)] @max-[380px]:px-0"
            disabled={readOnly}
            {...(readOnly ? { disabledReason: t`Agent 操作期间项目素材为只读` } : {})}
            onClick={onCreateFromDemo}
          >
            <FileVideo2 className="size-3.5 shrink-0" aria-hidden="true" />
            <span className="@max-[380px]:sr-only"><Trans>Demo 选材</Trans></span>
          </Button>
          <Button
            size="sm"
            variant="secondary"
            title={t`导入项目素材`}
            className="gap-1.5 @max-[380px]:size-[var(--h-ctl-sm)] @max-[380px]:px-0"
            disabled={!importAvailable || importing}
            disabledReason={importDisabledReason}
            aria-busy={importing}
            aria-label={t`导入项目素材`}
            onClick={onImport}
          >
            <FolderInput className="size-3.5 shrink-0" aria-hidden="true" />
            <span className="@max-[380px]:sr-only">{importing ? <Trans>正在导入…</Trans> : <Trans>导入</Trans>}</span>
          </Button>
          <Button
            size="sm"
            variant="ghost"
            className="gap-1.5 @max-[480px]:size-[var(--h-ctl-sm)] @max-[480px]:px-0"
            aria-label={t`检查源片段`}
            title={t`检查源片段`}
            disabled={selected === null}
            {...(selected === null ? { disabledReason: t`选择素材后可检查源片段` } : {})}
            onClick={onShowSource}
          >
            <MonitorPlay className="size-3.5 shrink-0" aria-hidden="true" />
            <span className="@max-[480px]:sr-only"><Trans>检查源片段</Trans></span>
          </Button>
          <Seg<ProjectMediaView>
            className="project-media-view-toggle ml-auto flex-none gap-1 overflow-visible border-0 [&_[role=radio]]:w-[var(--h-ctl-sm)] [&_[role=radio]]:justify-center [&_[role=radio]]:rounded-md [&_[role=radio]]:border [&_[role=radio]]:border-divider [&_[role=radio]]:px-0 [&_[role=radio][data-state=checked]]:border-accent"
            name="project-media-view"
            aria-label={t`项目素材视图`}
            value={view}
            options={[
              {
                value: 'list',
                label: <><List className="size-4 shrink-0" aria-hidden="true" /><span className="sr-only"><Trans>列表视图</Trans></span></>,
              },
              {
                value: 'icon',
                label: <><Grid2X2 className="size-4 shrink-0" aria-hidden="true" /><span className="sr-only"><Trans>图标视图</Trans></span></>,
              },
            ]}
            onChange={setView}
          />
          <OverflowMenu
            label={t`更多素材操作`}
            triggerLabel={<Ellipsis className="size-4" aria-hidden="true" />}
            iconOnly
            align="end"
            items={[
              {
                id: 'toggle-proxies',
                label: proxiesEnabled ? t`停用代理预览` : t`启用代理预览`,
                disabled: readOnly || busy,
                onSelect: onToggleProxies,
              },
              {
                id: 'cleanup-proxies',
                label: t`清理代理媒体`,
                disabled: proxyCleanupBusy || busy,
                onSelect: onCleanupProxies,
              },
              {
                id: 'automate-sequence',
                label: t`批量组接到序列`,
                disabled: readOnly || busy || automateAssets.length === 0,
                disabledReason: readOnly
                  ? t`Agent 正在编辑`
                  : automateAssets.length === 0
                    ? t`需要至少 1 个就绪视频素材`
                    : undefined,
                onSelect: () => {
                  setAutomateSelection(automateAssets.map((asset) => asset.id));
                  setAutomateOpen(true);
                },
              },
              {
                id: 'multicam-sequence',
                label: t`创建多机位序列`,
                disabled: readOnly || busy || automateAssets.length < 2,
                disabledReason: readOnly
                  ? t`Agent 正在编辑`
                  : automateAssets.length < 2
                    ? t`需要至少 2 个就绪视频素材`
                    : undefined,
                onSelect: () => {
                  setMulticamSelection(automateAssets.map((asset) => asset.id));
                  setMulticamOpen(true);
                },
              },
            ]}
          />
        </div>
      </header>

      <div
        data-project-media-filters
        className="grid min-w-0 flex-none grid-cols-1 gap-2 border-b border-divider bg-bg px-3 py-2 @min-[240px]:grid-cols-[minmax(0,1fr)_6.75rem]"
      >
        <label className="relative min-w-0">
          <Search className="pointer-events-none absolute left-2.5 top-1/2 size-3.5 -translate-y-1/2 text-neutral-500" aria-hidden="true" />
          <Input
            className="pl-8"
            size="sm"
            type="search"
            ground="bg"
            value={query}
            aria-label={t`搜索项目素材`}
            placeholder={t`搜索`}
            onChange={(event) => setQuery(event.currentTarget.value)}
          />
        </label>
        <NativeSelect
          size="sm"
          value={stateFilter}
          aria-label={t`筛选素材状态`}
          onChange={(event) => setStateFilter(event.currentTarget.value as MediaStateFilter)}
        >
          <option value="all">{t`全部状态`}</option>
          <option value="planned">{t`未录制`}</option>
          <option value="recorded">{t`已录制`}</option>
          <option value="imported">{t`导入素材`}</option>
        </NativeSelect>
      </div>

      <div className="min-h-0 min-w-0 flex-1 overflow-y-auto" aria-live="polite" data-project-media-list>
        {pending ? <ProjectMediaSkeleton view={view} /> : filtered.length > 0 ? (
          <div role="listbox" aria-label={t`项目素材列表`}>
            <MediaItemSection
              label={t`未录制`}
              tone="warn"
              items={plannedItems}
              view={view}
              selectedKey={selectedKey}
              repeatedNames={repeatedNames}
              getItemActions={buildItemActions}
              onSelect={(item) => {
                setSelectedKey(item.key);
                if (item.timelineClip !== null) {
                  onSelectTimelineClip(item.timelineClip.id, item.timelineClip.placement.start);
                }
              }}
            />
            <MediaItemSection
              label={t`已录制`}
              tone="ok"
              items={recordedItems}
              view={view}
              selectedKey={selectedKey}
              repeatedNames={repeatedNames}
              getItemActions={buildItemActions}
              onSelect={(item) => {
                setSelectedKey(item.key);
                if (item.timelineClip !== null) {
                  onSelectTimelineClip(item.timelineClip.id, item.timelineClip.placement.start);
                }
              }}
            />
            <MediaItemSection
              label={t`导入素材`}
              tone="accent"
              items={importedItems}
              view={view}
              selectedKey={selectedKey}
              repeatedNames={repeatedNames}
              getItemActions={buildItemActions}
              onSelect={(item) => setSelectedKey(item.key)}
            />
          </div>
        ) : (
          <Empty
            headingLevel={2}
            className="m-3 min-h-40 min-w-0 p-3"
            title={normalizedQuery === '' && stateFilter === 'all' ? <Trans>项目还没有素材</Trans> : <Trans>没有匹配的素材</Trans>}
            description={normalizedQuery === '' && stateFilter === 'all'
              ? <Trans>时间线上未录制的片段、已录制的片段和导入素材都会显示在这里。</Trans>
              : <Trans>调整搜索词或素材状态筛选。</Trans>}
            actions={normalizedQuery !== '' || stateFilter !== 'all' ? (
              <Button
                size="sm"
                variant="secondary"
                onClick={() => {
                  setQuery('');
                  setStateFilter('all');
                }}
              >
                <Trans>清空筛选</Trans>
              </Button>
            ) : (
              <Button
                size="sm"
                variant="secondary"
                disabled={!importAvailable || importing}
                disabledReason={importDisabledReason}
                aria-busy={importing}
                onClick={onImport}
              >
                {importing ? <Trans>正在导入…</Trans> : <Trans>导入文件</Trans>}
              </Button>
            )}
          />
        )}
      </div>

    </section>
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
        readOnly={readOnly}
        busy={busy}
        onReplaceAssetMarkers={onReplaceAssetMarkers}
      />
      <div className="border-t border-divider bg-bg p-1">
        {selected === null ? null : (
          <div className="mb-1 flex min-w-0 flex-wrap items-center gap-x-3 gap-y-0.5 px-1 font-mono text-xs text-neutral-600">
            <span className="min-w-0 flex-1 truncate" title={selectedSourceDetail ?? undefined}>{selectedSourceDetail}</span>
            <span className="whitespace-nowrap"><Trans>入点 {formatSourceTime(selectedSourceRange.sourceIn)} · 出点 {formatSourceTime(selectedSourceRange.sourceOut)}</Trans></span>
          </div>
        )}
        {(selected?.state === 'planned' || selected?.state === 'stale') && selected.timelineClip !== null ? (
          <Button
            className="w-full"
            size="sm"
            variant="secondary"
            disabled={readOnly || busy}
            aria-label={t`录制片段 ${selected.name}`}
            onClick={() => {
              if (selected.timelineClip !== null) onRequestRecording(selected.timelineClip.id);
            }}
          >
            <Trans>录制此片段</Trans>
          </Button>
        ) : selectedSourceAsset === null ? (
          <p className="truncate px-0.5 py-2 text-xs text-neutral-500">
            {selected?.state === 'recorded' ? t`该片段缺少可解析的素材记录。` : t`选择导入素材可插入或覆盖。`}
          </p>
        ) : selected?.timelineClip != null && selectedSourceAsset.metadata_status.status === 'unavailable' ? (
          <div className="flex h-full items-center gap-1">
            <p className="min-w-0 flex-1 truncate text-xs text-fail-text">
              <Trans>源文件不可用，请重新定位。</Trans>
            </p>
            <Button
              size="sm"
              variant="secondary"
              disabled={!relinkAvailable || busy}
              aria-label={t`重新定位素材 ${selectedSourceAsset.name}`}
              onClick={() => onRelink(selectedSourceAsset)}
            >
              <Link2 className="size-3.5" aria-hidden="true" />
              <Trans>重新定位</Trans>
            </Button>
            <AssetProxyButton
              asset={selectedSourceAsset}
              generating={generatingProxyAssetId === selectedSourceAsset.id}
              busy={busy}
              onGenerate={onGenerateProxy}
            />
          </div>
        ) : (
          <div>
            <div className="mb-0.5 flex min-w-0 items-center gap-0.5">
              {selected?.kind === 'video' ? (
                <Button
                  size="xs"
                  variant="secondary"
                  className={cn(
                    'min-w-6 rounded-sm px-1 font-mono font-semibold',
                    selectedSourcePatch.video
                      ? 'border-accent-500 bg-accent-100 text-accent-700 hover:not-disabled:bg-accent-100'
                      : 'border-divider text-neutral-600',
                  )}
                  aria-label={t`包含源视频`}
                  aria-pressed={selectedSourcePatch.video}
                  onClick={() => setSelectedSourcePatch({ ...selectedSourcePatch, video: !selectedSourcePatch.video })}
                >V</Button>
              ) : null}
              {selectedSourceAsset.has_audio ? (
                <Button
                  size="xs"
                  variant="secondary"
                  className={cn(
                    'min-w-6 rounded-sm px-1 font-mono font-semibold',
                    selectedSourcePatch.audio
                      ? 'border-accent-500 bg-accent-100 text-accent-700 hover:not-disabled:bg-accent-100'
                      : 'border-divider text-neutral-600',
                  )}
                  aria-label={t`包含源音频`}
                  aria-pressed={selectedSourcePatch.audio}
                  onClick={() => setSelectedSourcePatch({ ...selectedSourcePatch, audio: !selectedSourcePatch.audio })}
                >A</Button>
              ) : null}
              <p className="min-w-0 flex-1 truncate text-xs text-neutral-500">
                {selectedSourcePatch.video ? `V → ${selectedSourcePatchTargets.video ?? t`无视频目标`}` : null}
                {selectedSourcePatch.video && selectedSourcePatch.audio ? ' · ' : null}
                {selectedSourcePatch.audio ? `A → ${selectedSourcePatchTargets.audio ?? t`无音频目标`}` : null}
                {!selectedSourcePatch.video && !selectedSourcePatch.audio ? t`未启用源声道` : null}
              </p>
              <Tooltip content={relinkDisabledReason ?? t`重新定位源文件`} side="top" wrap wrapFocusable={!relinkAvailable || busy}>
                <Button
                  size="sm"
                  icon
                  variant="ghost"
                  disabled={!relinkAvailable || busy}
                  aria-label={t`重新定位素材 ${selectedSourceAsset.name}`}
                  onClick={() => onRelink(selectedSourceAsset)}
                >
                  <Link2 className="size-3.5" aria-hidden="true" />
                </Button>
              </Tooltip>
              {selected?.timelineClip !== null ? null : (
                <Tooltip content={busy ? t`上一个操作还在进行，请稍候` : t`从项目移除素材`} side="top" wrap wrapFocusable={busy}>
                  <Button
                    className="text-fail-text"
                    size="sm"
                    icon
                    variant="ghost"
                    disabled={busy}
                    aria-label={t`从项目移除素材 ${selectedSourceAsset.name}`}
                    onClick={() => openDeleteDialog(selectedSourceAsset)}
                  >
                    <Trash2 className="size-3.5" aria-hidden="true" />
                  </Button>
                </Tooltip>
              )}
              <AssetProxyButton
                asset={selectedSourceAsset}
                generating={generatingProxyAssetId === selectedSourceAsset.id}
                busy={busy}
                compact
                onGenerate={onGenerateProxy}
              />
            </div>
            <div className="flex items-center gap-1.5">
              <Button
                className="flex-1"
                grow
                size="sm"
                variant="secondary"
                disabled={!canEditSource}
                disabledReason={sourceEditDisabledReason}
                aria-label={t`在播放头插入 ${selectedSourceAsset.name}`}
                onClick={() => onInsert(selectedSourceAsset, selectedSourceRange, selectedSourcePatch)}
              >
                <Trans>插入</Trans>
                <span className="text-xs text-neutral-500">,</span>
              </Button>
              <Button
                className="flex-1"
                grow
                size="sm"
                variant="secondary"
                disabled={!canEditSource}
                disabledReason={sourceEditDisabledReason}
                aria-label={t`在播放头覆盖 ${selectedSourceAsset.name}`}
                onClick={() => onOverwrite(selectedSourceAsset, selectedSourceRange, selectedSourcePatch)}
              >
                <Trans>覆盖</Trans>
                <span className="text-xs text-neutral-500">.</span>
              </Button>
              <Tooltip content={canReplaceSource
                ? t`保留所选片段的时间位置、时长、效果和关键帧，只替换源素材`
                : t`需要先选择兼容片段，并确保源入点之后有足够素材`} side="top">
                <span className="flex-1">
                  <Button
                    className="w-full"
                    size="sm"
                    variant="secondary"
                    disabled={!canReplaceSource}
                    aria-label={t`用 ${selectedSourceAsset.name} 替换所选片段`}
                    onClick={() => onReplace(selectedSourceAsset, selectedSourceRange)}
                  >
                    <Trans>替换</Trans>
                  </Button>
                </span>
              </Tooltip>
            </div>
          </div>
        )}
      </div>
    </section>
  );

  return (
    <>
      {children({project, source})}
      <Dialog
        open={automateOpen}
        title={<Trans>批量组接到序列</Trans>}
        confirmLabel={<Trans>组接</Trans>}
        confirmDisabled={automateSelection.length === 0 || (automatePlacement === 'markers' && sequenceMarkerCount < automateSelection.length)}
        onConfirm={() => {
          const selectedIds = new Set(automateSelection);
          const ordered = automateOrdering === 'selection'
            ? automateSelection.flatMap((id) => automateAssets.find((asset) => asset.id === id) ?? [])
            : automateAssets.filter((asset) => selectedIds.has(asset.id));
          onAutomateToSequence({
            assets: ordered,
            placement: automatePlacement,
            method: automateMethod,
            applyDefaultTransitions: automatePlacement === 'sequential' && automateTransitions,
          });
          setAutomateOpen(false);
        }}
        onClose={() => setAutomateOpen(false)}
      >
        <div className="space-y-3 text-sm">
          <fieldset className="space-y-1.5">
            <legend className="text-xs font-semibold"><Trans>素材</Trans></legend>
            {automateAssets.map((asset) => {
              const index = automateSelection.indexOf(asset.id);
              return <div key={asset.id} className="flex items-center gap-2">
                <Checkbox
                  size="sm"
                  className="min-w-0 flex-1 text-sm"
                  checked={index >= 0}
                  onChange={(checked) => {
                    setAutomateSelection((current) => checked
                      ? [...current, asset.id]
                      : current.filter((id) => id !== asset.id));
                  }}
                >
                  <span className="block truncate">{asset.name}</span>
                </Checkbox>
                {index < 0 ? null : <span className="font-mono text-xs tabular-nums text-neutral-500">#{index + 1}</span>}
              </div>;
            })}
          </fieldset>
          <label className="flex flex-col gap-1 text-xs">
            <Trans>排序</Trans>
            <NativeSelect size="sm" value={automateOrdering} onChange={(event) => setAutomateOrdering(event.currentTarget.value as typeof automateOrdering)}>
              <option value="project"><Trans>项目素材顺序</Trans></option>
              <option value="selection"><Trans>选择顺序</Trans></option>
            </NativeSelect>
          </label>
          <label className="flex flex-col gap-1 text-xs">
            <Trans>放置</Trans>
            <NativeSelect size="sm" value={automatePlacement} onChange={(event) => setAutomatePlacement(event.currentTarget.value as typeof automatePlacement)}>
              <option value="sequential"><Trans>连续放置</Trans></option>
              <option value="markers" disabled={sequenceMarkerCount === 0}><Trans>序列标记位置</Trans></option>
            </NativeSelect>
          </label>
          <label className="flex flex-col gap-1 text-xs">
            <Trans>方法</Trans>
            <NativeSelect size="sm" value={automateMethod} onChange={(event) => setAutomateMethod(event.currentTarget.value as typeof automateMethod)}>
              <option value="insert"><Trans>插入编辑</Trans></option>
              <option value="overwrite"><Trans>覆盖编辑</Trans></option>
            </NativeSelect>
          </label>
          <Checkbox
            size="sm"
            className="text-sm"
            checked={automateTransitions}
            disabled={automatePlacement !== 'sequential'}
            onChange={setAutomateTransitions}
          >
            <Trans>应用默认视频转场（重叠 0.5 秒）</Trans>
          </Checkbox>
          {automatePlacement !== 'markers' || sequenceMarkerCount >= automateSelection.length ? null : (
            <p className="text-fail-text"><Trans>需要至少 {automateSelection.length} 个序列标记；当前只有 {sequenceMarkerCount} 个。</Trans></p>
          )}
        </div>
      </Dialog>

      <Dialog
        open={multicamOpen}
        title={<Trans>创建多机位源序列</Trans>}
        confirmLabel={<Trans>同步并创建</Trans>}
        confirmDisabled={multicamDisabledReason !== undefined}
        confirmDisabledReason={multicamDisabledReason}
        onConfirm={() => {
          const selected = multicamSelection.flatMap((id) => automateAssets.find((asset) => asset.id === id) ?? []);
          onCreateMulticam({
            assets: selected,
            syncMethod: multicamSyncMethod,
            markerLabel: multicamSyncMethod === 'marker' ? multicamMarkerLabel.trim() : null,
            switchAudio: multicamSwitchAudio,
          });
          setMulticamOpen(false);
        }}
        onClose={() => setMulticamOpen(false)}
      >
        <div className="space-y-3 text-sm">
          <fieldset className="space-y-1.5">
            <legend className="text-xs font-semibold"><Trans>摄像机角度（2–9）</Trans></legend>
            {automateAssets.map((asset) => {
              const index = multicamSelection.indexOf(asset.id);
              return <div key={asset.id} className="flex items-center gap-2">
                <Checkbox
                  size="sm"
                  className="min-w-0 flex-1 text-sm"
                  checked={index >= 0}
                  disabled={index < 0 && multicamSelection.length >= 9}
                  onChange={(checked) => setMulticamSelection((current) => checked
                    ? [...current, asset.id]
                    : current.filter((id) => id !== asset.id))}
                >
                  <span className="block truncate">{asset.name}</span>
                </Checkbox>
                {index < 0 ? null : <span className="font-mono text-xs tabular-nums text-neutral-500"><Trans>角度 {index + 1}</Trans></span>}
              </div>;
            })}
          </fieldset>
          <label className="flex flex-col gap-1 text-xs">
            <Trans>同步点</Trans>
            <NativeSelect size="sm" value={multicamSyncMethod} onChange={(event) => setMulticamSyncMethod(event.currentTarget.value as MulticamSyncMethod)}>
              <option value="timecode"><Trans>嵌入源时间码</Trans></option>
              <option value="audio"><Trans>音频波形</Trans></option>
              <option value="marker"><Trans>同名片段标记</Trans></option>
            </NativeSelect>
          </label>
          {multicamSyncMethod !== 'marker' ? null : (
            <label className="flex flex-col gap-1 text-xs">
              <Trans>标记名称</Trans>
              <Input size="sm" ground="bg" value={multicamMarkerLabel} onChange={(event) => setMulticamMarkerLabel(event.currentTarget.value)} />
            </label>
          )}
          <Checkbox
            size="sm"
            className="text-sm"
            checked={multicamSwitchAudio}
            onChange={setMulticamSwitchAudio}
          >
            <Trans>音频随摄像机切换；关闭时固定使用角度 1 音频</Trans>
          </Checkbox>
          {multicamMissingAudio ? (
            <p className="text-fail-text">
              <Trans>所选素材中包含无音轨的视频，无法按音频波形同步；请改用「嵌入源时间码」或「同名片段标记」。</Trans>
            </p>
          ) : null}
          <p className="text-warn-text"><Trans>创建后，同步好的多机位轨道会替换当前时间轴。整个操作可以一次撤销。</Trans></p>
        </div>
      </Dialog>

      <Dialog
        open={deleteCandidate !== null}
        title={<Trans>从项目移除素材？</Trans>}
        confirmLabel={<Trans>移除素材</Trans>}
        tone="destructive"
        busy={deleteSubmitting || busy}
        confirmDisabled={deleteCandidate === null}
        onConfirm={confirmDeleteAsset}
        onClose={closeDeleteDialog}
      >
        <div className="flex flex-col gap-3">
          <p><Trans>仅移除项目中的素材记录，保留源文件。</Trans></p>
          {deleteError === null ? null : (
            <Alert
              variant="danger"
              action={{ label: <Trans>重试</Trans>, onAction: confirmDeleteAsset, disabled: deleteSubmitting || busy }}
            >
              {deleteError}
            </Alert>
          )}
        </div>
      </Dialog>
    </>
  );
}

function ProjectMediaSkeleton({ view }: { readonly view: ProjectMediaView }) {
  return (
    <div
      role="status"
      aria-busy="true"
      aria-label={t`加载中`}
      data-project-media-skeleton={view}
    >
      {view === 'icon' ? (
        <div className="grid grid-cols-1 gap-2 p-2 @min-[220px]:grid-cols-2">
          {[0, 1, 2, 3].map((index) => (
            <Surface key={index} aria-hidden="true" className="overflow-hidden rounded-md p-1.5">
              <Skeleton className="mb-1.5 aspect-video h-auto w-full rounded-sm" />
              <Skeleton width={index % 2 === 0 ? '78%' : '62%'} className="h-3.5" />
              <Skeleton width="42%" className="mt-1 h-3" />
            </Surface>
          ))}
        </div>
      ) : (
        <div className="divide-y divide-divider">
          {[0, 1, 2, 3].map((index) => (
            <div
              key={index}
              aria-hidden="true"
              className="grid h-[var(--h-row-compact)] w-full grid-cols-[16px_minmax(0,1fr)_auto] items-center gap-x-2 px-3"
            >
              <Skeleton className="size-3.5 rounded-sm" />
              <Skeleton width={index % 2 === 0 ? '74%' : '58%'} className="h-3.5" />
              <Skeleton width="2.25rem" className="h-3" />
            </div>
          ))}
        </div>
      )}
    </div>
  );
}

function mediaStateDotClass(state: ProjectMediaItem['state']): string {
  if (state === 'stale') return 'bg-fail';
  if (state === 'planned') return 'bg-warn';
  if (state === 'recorded') return 'bg-ok';
  return 'bg-accent-500';
}

function MediaItemSection({
  label,
  tone,
  items,
  view,
  selectedKey,
  repeatedNames,
  getItemActions,
  onSelect,
}: {
  readonly label: string;
  readonly tone: 'warn' | 'ok' | 'accent';
  readonly items: readonly ProjectMediaItem[];
  readonly view: ProjectMediaView;
  readonly selectedKey: string | null;
  readonly repeatedNames: ReadonlySet<string>;
  readonly getItemActions: (item: ProjectMediaItem) => readonly OverflowMenuItem[];
  readonly onSelect: (item: ProjectMediaItem) => void;
}) {
  const shell = useNativeShell();
  if (items.length === 0) return null;
  const headerDotClass = tone === 'ok' ? 'bg-ok' : tone === 'accent' ? 'bg-accent-500' : 'bg-warn';
  return (
    <div role="group" aria-label={label}>
      <header
        role="presentation"
        aria-hidden="true"
        className="sticky top-0 z-20 flex h-8 items-center gap-2 border-b border-divider bg-surface-chrome px-3 text-xs font-medium text-neutral-600"
      >
        <span className={cn('size-1.5 flex-none rounded-full', headerDotClass)} aria-hidden="true" />
        <span>{label}</span>
        <span className="ml-auto rounded-sm bg-neutral-200/80 px-1.5 py-0.5 font-mono text-[11px] leading-none tabular-nums text-neutral-600">
          {items.length}
        </span>
      </header>
      <div
        role="presentation"
        className={view === 'icon' ? 'grid grid-cols-1 gap-2 p-2.5 @min-[240px]:grid-cols-2' : 'divide-y divide-divider/60'}
        data-project-media-view={view}
      >
        {items.map((item) => {
          const selected = item.key === selectedKey;
          const isRepeated = repeatedNames.has(item.name);
          const sourceDetail = isRepeated ? mediaSourceDetail(item) : null;
          const disambiguator = isRepeated ? compactMediaDisambiguator(item) : null;
          const description = sourceDetail === null ? stateLabel(item.state) : `${sourceDetail} · ${stateLabel(item.state)}`;
          const Icon = view === 'icon' && (item.state === 'planned' || item.state === 'stale')
            ? CircleDashed
            : item.kind === 'audio' ? FileAudio2 : FileVideo2;
          const draggableAsset = item.sourceAsset?.metadata_status.status === 'ready'
            ? item.sourceAsset
            : null;
          const sourceTime = item.timelineClip?.placement.source_in ?? 0;
          const thumbnail = item.kind === 'video' && item.previewAssetId !== null
            ? shell.mediaSrc(mediaAssetThumbnailPath(item.previewAssetId, sourceTime))
            : null;
          const actions = getItemActions(item);
          const mediaRow = (
            <>
              <Button
                variant="ghost"
                size="xs"
                role="option"
                aria-selected={selected}
                aria-label={t`选择素材 ${item.name}`}
                aria-description={description}
                title={sourceDetail === null ? item.name : `${item.name} · ${sourceDetail}`}
                className={cn(
                  'h-auto min-w-0 justify-start border-0 text-left font-normal text-inherit hover:not-disabled:bg-transparent active:not-disabled:bg-transparent outline-none focus-visible:ring-1 focus-visible:ring-inset focus-visible:ring-accent-500',
                  view === 'icon'
                    ? 'block w-full rounded-none p-2'
                    : 'grid h-full min-w-0 flex-1 grid-cols-[auto_minmax(0,1fr)_auto] items-center gap-x-2 rounded-none pl-2.5 pr-1.5 py-1',
                  draggableAsset !== null && item.durationSeconds !== null && item.durationSeconds > 0
                    ? 'cursor-grab active:cursor-grabbing'
                    : 'cursor-default',
                )}
                draggable={draggableAsset !== null && item.durationSeconds !== null && item.durationSeconds > 0}
                onClick={() => onSelect(item)}
                onDragStart={(event) => {
                  if (draggableAsset === null || writeProjectMediaDrag(event.dataTransfer, draggableAsset) === null) {
                    event.preventDefault();
                    return;
                  }
                  onSelect(item);
                }}
                onDragEnd={clearProjectMediaDrag}
              >
                {view === 'icon' ? (
                  <span className="relative mb-1.5 grid aspect-video w-full place-items-center overflow-hidden rounded-sm bg-media text-on-media-muted">
                    {thumbnail === null ? (
                      <Icon className="size-6" aria-hidden="true" />
                    ) : (
                      <>
                        <Icon className="absolute size-6" aria-hidden="true" />
                        <img
                          className="relative size-full object-cover"
                          src={thumbnail}
                          alt=""
                          loading="lazy"
                          decoding="async"
                          draggable={false}
                          aria-hidden="true"
                          onLoad={(event) => { event.currentTarget.style.visibility = 'visible'; }}
                          onError={(event) => { event.currentTarget.style.visibility = 'hidden'; }}
                        />
                      </>
                    )}
                    <span className={cn('absolute left-1.5 top-1.5 size-2 rounded-full ring-2 ring-media/80', mediaStateDotClass(item.state))} aria-hidden="true" />
                    <span className="absolute bottom-1 right-1 rounded-sm bg-media/85 px-1.5 py-0.5 font-mono text-[11px] leading-none tabular-nums text-on-media">
                      {formatDuration(item.durationSeconds)}
                    </span>
                  </span>
                ) : (
                  <span className="flex flex-none items-center gap-1.5">
                    <span
                      data-media-state-dot={item.state}
                      className={cn('size-1.5 flex-none rounded-full', mediaStateDotClass(item.state))}
                      aria-hidden="true"
                    />
                    <span className={cn('grid size-4 place-items-center', selected ? 'text-accent-700' : 'text-neutral-500')}>
                      <Icon className="size-3.5" aria-hidden="true" />
                    </span>
                  </span>
                )}
                <span className={cn('min-w-0', view === 'list' && 'flex items-baseline gap-1.5')}>
                  <span
                    className={cn(
                      'block truncate text-sm leading-5',
                      selected ? 'font-semibold text-accent-900' : 'font-medium text-text',
                    )}
                    title={item.name}
                  >
                    {item.name}
                  </span>
                  {disambiguator === null ? null : (
                    <span
                      data-media-disambiguator
                      className={cn(
                        'font-mono text-xs tabular-nums text-neutral-500',
                        view === 'list' ? 'shrink-0' : 'block truncate',
                      )}
                    >
                      {disambiguator}
                    </span>
                  )}
                </span>
                <span className={cn(
                  'flex min-w-0 items-center gap-1.5 text-xs',
                  selected ? 'text-accent-800' : 'text-neutral-500',
                  view === 'icon' ? 'mt-0.5 flex-wrap' : 'justify-end whitespace-nowrap',
                )}>
                  {item.state !== 'stale' ? null : <span className="font-medium text-fail-text">{stateLabel(item.state)}</span>}
                  {item.sourceAsset?.metadata_status.status === 'unavailable' ? (
                    <span className="text-fail-text"><Trans>不可用</Trans></span>
                  ) : null}
                  {item.sourceAsset?.proxy_status.status === 'ready' ? <span className="text-ok-text"><Trans>代理就绪</Trans></span> : null}
                  {item.sourceAsset?.proxy_status.status === 'generating' ? <span className="text-warn-text"><Trans>代理生成中</Trans></span> : null}
                  {item.sourceAsset?.proxy_status.status === 'failed' ? <span className="text-fail-text"><Trans>代理失败</Trans></span> : null}
                  {view === 'icon' ? null : (
                    <span className="min-w-[2.75rem] text-right font-mono tabular-nums" title={formatDuration(item.durationSeconds)}>
                      {item.durationSeconds === null ? '—' : `${Number(item.durationSeconds.toFixed(1))}s`}
                    </span>
                  )}
                </span>
              </Button>
              <div className={cn(
                'flex-none',
                view === 'icon' ? 'absolute right-2 top-2 z-[1]' : 'ml-0.5',
              )}>
                <OverflowMenu
                  label={t`${item.name} 的更多操作`}
                  triggerLabel={<Ellipsis className="size-3.5" aria-hidden="true" />}
                  iconOnly
                  align="end"
                  triggerClassName={cn(
                    'size-6 rounded-sm p-0 transition-opacity',
                    view === 'icon'
                      ? 'bg-media/75 text-on-media hover:bg-media hover:text-on-media'
                      : cn(
                          'text-neutral-500 hover:bg-neutral-200/80 hover:text-text',
                          selected ? 'opacity-100' : 'opacity-60 group-hover/media-row:opacity-100 group-focus-within/media-row:opacity-100',
                        ),
                  )}
                  items={actions}
                />
              </div>
            </>
          );
          if (view === 'icon') {
            return (
              <Surface
                key={item.key}
                interactive
                selected={selected}
                className={cn(
                  'group/media-row relative min-w-0 overflow-hidden rounded-md',
                  selected && 'ring-1 ring-inset ring-accent-300',
                )}
              >
                {mediaRow}
              </Surface>
            );
          }
          return (
            <div
              key={item.key}
              className={cn(
                'group/media-row relative flex min-h-[var(--h-row-compact)] min-w-0 items-center border-l-2 pr-1.5 transition-colors',
                selected ? 'border-l-accent bg-accent-100/90 hover:bg-accent-100' : 'border-l-transparent hover:bg-neutral-100',
              )}
            >
              {mediaRow}
            </div>
          );
        })}
      </div>
    </div>
  );
}

function compactMediaDisambiguator(item: ProjectMediaItem): string | null {
  const clip = item.timelineClip;
  if (clip !== null) {
    if (clip.capture_intent !== null) {
      return `${formatTimecode(clip.placement.start)}–${formatTimecode(clip.placement.start + clip.placement.duration)}`;
    }
    return `${formatTimecode(clip.placement.source_in)}–${formatTimecode(clip.placement.source_out)}`;
  }
  const rawPath = item.sourceAsset?.path;
  if (!rawPath) return null;
  const segments = rawPath.split(/[\\/]/u).filter(Boolean);
  return segments.length >= 2 ? segments[segments.length - 2]! : null;
}

function mediaSourceDetail(item: ProjectMediaItem): string | null {
  const clip = item.timelineClip;
  if (clip === null) return item.sourceAsset?.path ?? null;
  if (clip.capture_intent !== null) {
    const from = formatSourceTime(clip.placement.start);
    const to = formatSourceTime(clip.placement.start + clip.placement.duration);
    return t`时间线 ${from}–${to}`;
  }
  const sourceIn = formatSourceTime(clip.placement.source_in);
  const sourceOut = formatSourceTime(clip.placement.source_out);
  return t`源 ${sourceIn}–${sourceOut}`;
}

function AssetProxyButton({ asset, generating, busy, compact = false, onGenerate }: {
  readonly asset: MediaAsset;
  readonly generating: boolean;
  readonly busy: boolean;
  readonly compact?: boolean;
  readonly onGenerate: (asset: MediaAsset) => void;
}) {
  const supported = projectMediaAssetKind(asset) === 'video' && !isStillImageMediaAsset(asset);
  const label = asset.proxy_status.status === 'ready' ? t`重新生成代理 ${asset.name}` : t`生成代理 ${asset.name}`;
  const detail = asset.proxy_status.status === 'ready'
    ? t`代理已就绪；重新生成会替换现有代理文件`
    : asset.proxy_status.status === 'failed'
      ? t`上次代理生成失败，可以重新生成`
      : asset.proxy_status.status === 'generating' || generating
        ? t`正在生成可拖动预览使用的低分辨率代理`
        : supported ? t`生成低分辨率代理；导出仍使用原始素材` : t`只有视频素材可生成代理`;
  return (
    <Tooltip content={detail} side="top">
      <span>
        <Button
          size="sm"
          icon={compact}
          variant="ghost"
          aria-label={label}
          disabled={!supported || busy || generating || asset.proxy_status.status === 'generating'}
          onClick={() => onGenerate(asset)}
        >
          <Gauge className="size-3.5" aria-hidden="true" />
          {compact ? null : asset.proxy_status.status === 'ready' ? <Trans>代理就绪</Trans> : <Trans>生成代理</Trans>}
        </Button>
      </span>
    </Tooltip>
  );
}

function SourceMonitor({ active, item, fps, sourceTime, sourceRange, readOnly, busy, onSourceTimeChange, onSourceRangeChange, onReplaceAssetMarkers }: {
  readonly active: boolean;
  readonly item: ProjectMediaItem | null;
  readonly fps: number;
  readonly sourceTime: number;
  readonly sourceRange: ProjectSourceRange;
  readonly readOnly: boolean;
  readonly busy: boolean;
  readonly onSourceTimeChange: (seconds: number) => void;
  readonly onSourceRangeChange: (range: ProjectSourceRange) => void;
  readonly onReplaceAssetMarkers: (asset: MediaAsset, markers: readonly EditorMarker[]) => void;
}) {
  const shell = useNativeShell();
  const [mountedAssets, setMountedAssets] = useState<readonly {
    readonly id: string;
    readonly kind: 'video' | 'audio' | 'image';
  }[]>([]);
  const [displayedAssetId, setDisplayedAssetId] = useState<string | null>(null);
  const [playing, setPlaying] = useState(false);
  const [markerDraft, setMarkerDraft] = useState<EditorMarker | null>(null);
  const mediaRefs = useRef(new Map<string, HTMLMediaElement>());
  const previewAssetId = item?.previewAssetId ?? null;
  const playbackTargetRef = useRef({active, assetId: previewAssetId});
  // oxlint-disable-next-line react/refs -- latest-value ref for handlers and effects; render does not read it
  playbackTargetRef.current = {active, assetId: previewAssetId};
  useEffect(() => {
    if (active) return;
    for (const media of mediaRefs.current.values()) media.pause();
    // oxlint-disable-next-line react/set-state-in-effect -- stops playback when the workspace goes inactive, alongside pausing the media elements
    setPlaying(false);
  }, [active]);
  const duration = Math.max(0, item?.durationSeconds ?? 0);
  const frame = 1 / Math.max(1, fps);

  useEffect(() => {
    if (item !== null) return;
    for (const media of mediaRefs.current.values()) {
      if (!media.paused) media.pause();
    }
    // oxlint-disable-next-line react/set-state-in-effect -- keeps the asset-keyed preview pool in step with the previewed asset
    setMountedAssets([]);
    setDisplayedAssetId(null);
    setPlaying(false);
  }, [item]);

  useEffect(() => {
    if (previewAssetId === null) return;
    // oxlint-disable-next-line react/set-state-in-effect -- keeps the asset-keyed preview pool in step with the previewed asset
    setMountedAssets((current) => current.some((asset) => asset.id === previewAssetId)
      ? current
      : [
          ...current.filter((asset) => asset.id !== displayedAssetId).slice(-1),
          ...current.filter((asset) => asset.id === displayedAssetId),
          {
            id: previewAssetId,
            kind: item?.isStillImage === true ? 'image' : item?.kind === 'audio' ? 'audio' : 'video',
          },
        ]);
  }, [displayedAssetId, item?.isStillImage, item?.kind, previewAssetId]);

  useEffect(() => {
    for (const [assetId, media] of mediaRefs.current) {
      if (assetId !== previewAssetId) media.pause();
    }
    // oxlint-disable-next-line react/set-state-in-effect -- stops playback when the previewed asset changes, alongside pausing the other media elements
    setPlaying(false);
  }, [previewAssetId]);

  const seekLatest = () => {
    if (previewAssetId === null) return;
    const media = mediaRefs.current.get(previewAssetId);
    if (media === undefined || media.seeking || Math.abs(media.currentTime - sourceTime) <= 0.5 * frame) return;
    try {
      media.currentTime = sourceTime;
    } catch {
      // Metadata readiness events retry the same authoritative source playhead.
    }
  };
  useEffect(seekLatest, [frame, previewAssetId, sourceTime]);

  const togglePlayback = () => {
    if (!active || previewAssetId === null) return;
    const media = mediaRefs.current.get(previewAssetId);
    if (media === undefined) return;
    if (!media.paused) {
      media.pause();
      setPlaying(false);
      return;
    }
    if (media.currentTime < sourceRange.sourceIn || media.currentTime >= sourceRange.sourceOut - 0.5 * frame) {
      media.currentTime = sourceRange.sourceIn;
      onSourceTimeChange(sourceRange.sourceIn);
    }
    void media.play().then(() => {
      if (!playbackTargetRef.current.active || playbackTargetRef.current.assetId !== previewAssetId) {
        media.pause();
        return;
      }
      setPlaying(true);
    }).catch(() => setPlaying(false));
  };
  const stepFrame = (direction: -1 | 1) => {
    const next = Math.min(duration, Math.max(0, sourceTime + direction * frame));
    onSourceTimeChange(next);
  };
  const canMarkSourceRange = item !== null && duration >= frame;
  const sourceAsset = item?.sourceAsset ?? null;
  const sourceMarkers = sourceAsset?.markers ?? [];
  const editSourceMarker = () => {
    if (sourceAsset === null || readOnly || busy) return;
    const existing = sourceMarkers.find((marker) => Math.abs(marker.time - sourceTime) <= 0.5 * frame);
    setMarkerDraft(existing === undefined ? {
      id: globalThis.crypto.randomUUID(),
      time: sourceTime,
      duration: 0,
      label: t`片段标记 ${sourceMarkers.length + 1}`,
      color: DEFAULT_TIMELINE_MARKER_COLOR,
      kind: 'comment',
      comment: '',
    } : { ...existing });
  };
  const markSourceIn = () => {
    const sourceIn = Math.min(duration - frame, Math.max(0, sourceTime));
    onSourceRangeChange({
      sourceIn,
      sourceOut: Math.min(duration, Math.max(sourceIn + frame, sourceRange.sourceOut)),
    });
  };
  const markSourceOut = () => {
    const sourceOut = Math.min(duration, Math.max(frame, sourceTime + frame));
    onSourceRangeChange({
      sourceIn: Math.max(0, Math.min(sourceRange.sourceIn, sourceOut - frame)),
      sourceOut,
    });
  };

  const selectedPreviewReady = previewAssetId !== null && displayedAssetId === previewAssetId;
  const playDisabledReason = item === null
    ? t`选择素材后才能播放`
    : item.sourceAsset?.metadata_status.status === 'unavailable'
      ? t`源文件不可用，重新定位后才能播放`
      : item.state === 'planned'
        ? t`未录制，暂不能播放`
        : item.isStillImage
          ? t`静态图片没有可播放的画面`
          : previewAssetId === null
            ? t`这个素材还没有可预览的媒体`
            : undefined;
  return (
    <>
    <div
      className="grid min-h-0 min-w-0 grid-cols-[minmax(0,1fr)] grid-rows-[minmax(0,1fr)_auto] bg-media"
      role="group"
      aria-label={t`源素材预览`}
      onKeyDown={(event) => {
        if (event.key.toLowerCase() === 'i') {
          event.preventDefault();
          if (canMarkSourceRange) markSourceIn();
        } else if (event.key.toLowerCase() === 'o') {
          event.preventDefault();
          if (canMarkSourceRange) markSourceOut();
        } else if (event.key === ' ') {
          event.preventDefault();
          togglePlayback();
        }
      }}
    >
      <div className="relative min-h-0 overflow-hidden">
        {mountedAssets.map(({ id: assetId, kind }) => {
          const source = shell.mediaSrc(mediaAssetStreamPath(assetId));
          if (source === null) return null;
          const className = cn(
            'pointer-events-none absolute inset-0 size-full bg-media object-contain transition-opacity',
            displayedAssetId === assetId ? 'opacity-100' : 'opacity-0',
          );
          if (kind === 'image') {
            return (
              <img
                key={assetId}
                className={className}
                src={source}
                alt=""
                draggable={false}
                aria-hidden="true"
                data-source-preview-asset-id={assetId}
                data-source-preview-visible={displayedAssetId === assetId ? 'true' : 'false'}
                onLoad={(event) => {
                  event.currentTarget.style.visibility = 'visible';
                  if (previewAssetId === assetId) setDisplayedAssetId(assetId);
                }}
                onError={(event) => { event.currentTarget.style.visibility = 'hidden'; }}
              />
            );
          }
          const MediaElement = kind === 'audio' ? 'audio' : 'video';
          return (
            <MediaElement
              key={assetId}
              ref={(element) => {
                if (element === null) mediaRefs.current.delete(assetId);
                else mediaRefs.current.set(assetId, element);
              }}
              className={kind === 'audio' ? 'hidden' : className}
              src={source}
              preload="auto"
              playsInline
              tabIndex={-1}
              aria-hidden="true"
              data-source-preview-asset-id={assetId}
              data-source-preview-visible={displayedAssetId === assetId ? 'true' : 'false'}
              onLoadedMetadata={seekLatest}
              onLoadedData={() => {
                if (previewAssetId === assetId) {
                  setDisplayedAssetId(assetId);
                  seekLatest();
                }
              }}
              onSeeked={seekLatest}
              onTimeUpdate={(event) => {
                if (previewAssetId !== assetId) return;
                const current = event.currentTarget.currentTime;
                if (current >= sourceRange.sourceOut - 0.5 * frame) {
                  event.currentTarget.pause();
                  setPlaying(false);
                  onSourceTimeChange(sourceRange.sourceOut);
                  return;
                }
                onSourceTimeChange(current);
              }}
              onPause={() => {
                if (previewAssetId === assetId) setPlaying(false);
              }}
            />
          );
        })}
        {item === null ? (
          <div className="absolute inset-0 grid place-items-center bg-media px-4 text-center text-base text-on-media-muted">
            <Trans>选择素材以预览源画面</Trans>
          </div>
        ) : item.sourceAsset?.metadata_status.status === 'unavailable' ? (
          <div className="absolute inset-0 grid place-items-center bg-fail-surface px-4 text-center text-base text-fail-text">
            <span>
              <Link2 className="mx-auto mb-2 size-8" strokeWidth={1.2} aria-hidden="true" />
              <span className="block"><Trans>源文件不可用</Trans></span>
              <span className="mt-1 block text-base text-fail-text"><Trans>重新定位后可继续预览和编辑。</Trans></span>
            </span>
          </div>
        ) : item.state === 'planned' ? (
          <div className="absolute inset-0 flex flex-col items-center justify-center gap-1 bg-media px-2 pt-6 text-center text-xs text-on-media-muted">
            <span className="inline-flex items-center gap-1.5"><CircleDashed className="size-4" strokeWidth={1.2} aria-hidden="true" /><Trans>未录制</Trans></span>
          </div>
        ) : item.kind === 'audio' ? (
          <div className="pointer-events-none absolute inset-0 grid place-items-center bg-media text-on-media-muted">
            <FileAudio2 className="size-10" strokeWidth={1.2} aria-hidden="true" />
          </div>
        ) : selectedPreviewReady ? null : (
          <div className="absolute inset-0 grid place-items-center bg-media/45 px-4 text-center text-xs text-on-media-muted">
            <Trans>正在准备 {item.name}</Trans>
          </div>
        )}
        {item === null ? null : (
          <div className="absolute inset-x-0 top-0 flex items-center justify-between gap-2 bg-media/70 px-2 py-1 text-xs text-on-media">
            <span className="truncate">{item.name}</span>
            <span className="flex-none tabular-nums">{formatDuration(item.durationSeconds)}</span>
          </div>
        )}
      </div>
      <div className="border-t border-media-divider bg-media text-on-media">
        <div className="flex min-h-7 flex-wrap items-center justify-center gap-1">
          <Button variant="media" size="xs" icon className="border-transparent bg-transparent" aria-label={t`源素材上一帧`} disabled={item === null} onClick={() => stepFrame(-1)}><ChevronLeft className="size-3.5" aria-hidden="true" /></Button>
          <Tooltip content={playDisabledReason} wrap wrapFocusable={playDisabledReason !== undefined} wrapClassName="flex-none">
            <Button variant="media" size="xs" icon className="border-transparent bg-transparent" aria-label={playing ? t`暂停源素材` : t`播放源素材`} disabled={playDisabledReason !== undefined} onClick={togglePlayback}>{playing ? <Pause className="size-3.5" aria-hidden="true" /> : <Play className="size-3.5" aria-hidden="true" />}</Button>
          </Tooltip>
          <Button variant="media" size="xs" icon className="border-transparent bg-transparent" aria-label={t`源素材下一帧`} disabled={item === null} onClick={() => stepFrame(1)}><ChevronRight className="size-3.5" aria-hidden="true" /></Button>
          <span className="ml-1 whitespace-nowrap font-mono text-xs">{formatSourceTime(sourceTime)}</span>
          <Button variant="media" size="xs" icon className="ml-auto border-transparent bg-transparent" aria-label={t`在源播放头添加或编辑片段标记`} disabled={sourceAsset === null || readOnly || busy || duration <= 0} onClick={editSourceMarker}><BookmarkPlus className="size-3.5" aria-hidden="true" /></Button>
          <Button variant="media" size="xs" className="border-transparent bg-transparent px-1.5 font-mono" aria-label={t`标记源入点`} disabled={!canMarkSourceRange} onClick={markSourceIn}>I</Button>
          <Button variant="media" size="xs" className="border-transparent bg-transparent px-1.5 font-mono" aria-label={t`标记源出点`} disabled={!canMarkSourceRange} onClick={markSourceOut}>O</Button>
          <Button variant="media" size="xs" className="mr-1 border-transparent bg-transparent px-1.5" aria-label={t`清除源入出点`} disabled={item === null} onClick={() => onSourceRangeChange({ sourceIn: 0, sourceOut: duration })}>×</Button>
        </div>
        <div className="relative h-6">
          <div className="pointer-events-none absolute inset-x-2 top-2 h-2 overflow-visible bg-neutral-700">
            <span
              className="absolute inset-y-0 bg-accent-500/75"
              style={{
                left: `${duration <= 0 ? 0 : sourceRange.sourceIn / duration * 100}%`,
                width: `${duration <= 0 ? 0 : (sourceRange.sourceOut - sourceRange.sourceIn) / duration * 100}%`,
              }}
            />
            <span
              className="absolute -bottom-1 -top-1 w-px bg-neutral-50"
              style={{ left: `${duration <= 0 ? 0 : sourceTime / duration * 100}%` }}
            />
          </div>
          {sourceMarkers.map((marker) => (
            <Button
              key={marker.id}
              variant="media"
              size="xs"
              className="absolute top-0 z-20 h-3 min-w-0 rounded-none border border-neutral-950/60 p-0"
              style={{
                left: `${duration <= 0 ? 0 : marker.time / duration * 100}%`,
                width: marker.duration > 0
                  ? `${duration <= 0 ? 0 : marker.duration / duration * 100}%`
                  : 2,
                backgroundColor: marker.color,
              }}
              aria-label={t`片段标记 ${marker.label} ${formatSourceTime(marker.time)}`}
              title={[
                marker.label,
                formatSourceTime(marker.time),
                ...(marker.duration > 0 ? [t`持续 ${formatSourceTime(marker.duration)}`] : []),
                ...(marker.comment.trim() === '' ? [] : [marker.comment.trim()]),
              ].join(' · ')}
              onClick={() => onSourceTimeChange(marker.time)}
              onDoubleClick={() => {
                if (!readOnly && !busy) setMarkerDraft({ ...marker });
              }}
            />
          ))}
          <input
            type="range"
            className="absolute inset-0 z-10 size-full cursor-ew-resize opacity-0 disabled:cursor-default"
            min={0}
            max={Math.max(frame, duration)}
            step={frame}
            value={sourceTime}
            disabled={item === null}
            aria-label={t`源素材播放头`}
            aria-valuetext={formatSourceTime(sourceTime)}
            onChange={(event) => onSourceTimeChange(event.currentTarget.valueAsNumber)}
          />
        </div>
      </div>
    </div>
    <Drawer
      open={markerDraft !== null}
      title={<Trans>编辑片段标记</Trans>}
      description={markerDraft === null ? undefined : formatSourceTime(markerDraft.time)}
      width="standard"
      onClose={() => setMarkerDraft(null)}
      footer={markerDraft === null || sourceAsset === null ? undefined : (
        <>
          <Button
            size="sm"
            variant="danger"
            onClick={() => {
              onReplaceAssetMarkers(sourceAsset, sourceMarkers.filter((marker) => marker.id !== markerDraft.id));
              setMarkerDraft(null);
            }}
          >
            <Trans>删除片段标记</Trans>
          </Button>
          <Button
            size="sm"
            variant="primary"
            disabled={markerDraft.label.trim() === ''}
            onClick={() => {
              const marker = normalizeEditorMarker(markerDraft, duration, fps);
              onReplaceAssetMarkers(sourceAsset, sourceMarkers.some((candidate) => candidate.id === marker.id)
                ? sourceMarkers.map((candidate) => candidate.id === marker.id ? marker : candidate)
                : [...sourceMarkers, marker]);
              setMarkerDraft(null);
            }}
          >
            <Trans>保存片段标记</Trans>
          </Button>
        </>
      )}
    >
      {markerDraft === null ? <span /> : (
        <MarkerEditorFields marker={markerDraft} durationSeconds={duration} fps={fps} onChange={setMarkerDraft} />
      )}
    </Drawer>
    </>
  );
}

function projectMediaItems(
  tracks: readonly TimelineTrack[],
  assets: readonly MediaAsset[],
  deliveryStateByClipId: ReadonlyMap<string, TimelineClipMaterializationState>,
): ProjectMediaItem[] {
  const referencedAssetIds = new Set<string>();
  const assetsById = new Map(assets.map((asset) => [asset.id, asset]));
  const timelineItems = tracks
    .filter((track) => track.kind !== 'text' && track.kind !== 'caption')
    .flatMap((track) => track.clips.map((clip): ProjectMediaItem => {
      const material = resolveTimelineMaterial(clip.material, clip.placement);
      const deliveryState = deliveryStateByClipId.get(clip.id);
      if (material.streamAssetId !== null) referencedAssetIds.add(material.streamAssetId);
      const sourceAsset = material.streamAssetId === null ? null : assetsById.get(material.streamAssetId) ?? null;
      return {
        key: `clip:${clip.id}`,
        name: clip.name,
        durationSeconds: sourceAsset === null
          ? clip.material.kind === 'planned' ? clip.placement.duration : clip.material.media_duration_seconds
          : mediaAssetEditDuration(sourceAsset),
        kind: track.kind === 'audio' ? 'audio' : 'video',
        state: deliveryState === 'stale'
          ? 'stale'
          : deliveryState === 'unbound' || deliveryState === 'unrecorded'
            ? 'planned'
            : material.state,
        previewAssetId: sourceAsset?.metadata_status.status === 'unavailable' ? null : material.streamAssetId,
        isStillImage: sourceAsset === null
          ? typeof clip.metadata === 'object' && clip.metadata !== null && !Array.isArray(clip.metadata)
            && typeof clip.metadata.media_kind === 'string' && clip.metadata.media_kind.toLowerCase().startsWith('image')
          : isStillImageMediaAsset(sourceAsset),
        timelineClip: clip,
        sourceAsset,
      };
    }));
  const importedItems = assets
    .filter((asset) => !referencedAssetIds.has(asset.id))
    .map((asset): ProjectMediaItem => ({
      key: `asset:${asset.id}`,
      name: asset.name,
      durationSeconds: mediaAssetEditDuration(asset),
      kind: projectMediaAssetKind(asset),
      state: 'imported',
      previewAssetId: asset.metadata_status.status === 'ready' ? asset.id : null,
      isStillImage: isStillImageMediaAsset(asset),
      timelineClip: null,
      sourceAsset: asset,
    }));
  return [...timelineItems, ...importedItems];
}

function formatDuration(seconds: number | null): string {
  if (seconds === null) return t`时长未知`;
  const minutes = Math.floor(seconds / 60);
  const remainder = Math.max(0, seconds - minutes * 60);
  return `${String(minutes).padStart(2, '0')}:${remainder.toFixed(3).padStart(6, '0')}`;
}

function formatSourceTime(seconds: number): string {
  const minutes = Math.floor(Math.max(0, seconds) / 60);
  const remainder = Math.max(0, seconds - minutes * 60);
  return `${String(minutes).padStart(2, '0')}:${remainder.toFixed(3).padStart(6, '0')}`;
}

function stateLabel(state: ProjectMediaItem['state']): string {
  if (state === 'planned') return t`未录制`;
  if (state === 'stale') return t`需要重录`;
  if (state === 'recorded') return t`已录制`;
  return t`导入`;
}

function isTextEditingTarget(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  return target.isContentEditable || target.matches('input, textarea, select, [role="textbox"]');
}
