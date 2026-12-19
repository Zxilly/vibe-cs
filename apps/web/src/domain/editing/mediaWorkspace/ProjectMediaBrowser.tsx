import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { useEffect, useMemo, useRef, useState } from 'react';
import type { DragEvent as ReactDragEvent } from 'react';
import {
  Ellipsis,
  FileVideo2,
  FolderInput,
  Grid2X2,
  List,
  MonitorPlay,
  Search,
  SlidersHorizontal,
} from 'lucide-react';

import { Empty } from '../../../design/data';
import { toast } from '../../../design/feedback';
import { OverflowMenu, type OverflowMenuItem } from '../../../design/layout';
import { Button, Input, NativeSelect, Seg, cn } from '../../../design/primitives';
import { subscribeLocalFileDragDrop } from '../../../shared/desktop/dialog';
import type { MediaAsset } from '../../../shared/desktop/dto';
import {
  hasProjectMediaDrag,
  isStillImageMediaAsset,
  mediaAssetEditDuration,
  projectMediaAssetKind,
} from '../mediaDrag';
import { MediaItemSection, ProjectMediaSkeleton } from './ProjectMediaListSection';
import { isDemoClipItem, previewsInProgram } from './mediaWorkspaceHelpers';
import {
  MEDIA_KIND_FILTERS,
  groupMediaItemsByKind,
  mediaKindCounts,
  organizeMediaItems,
  type MediaGroupBy,
  type MediaKindFilter,
  type MediaSortKey,
} from './mediaLibraryOrganize';
import type {
  MediaStateFilter,
  ProjectMediaItem,
  ProjectMediaView,
  ProjectSourcePatch,
  ProjectSourceRange,
} from './types';

function mediaKindLabel(kind: MediaKindFilter): string {
  switch (kind) {
    case 'all':
      return t`全部`;
    case 'video':
      return t`视频`;
    case 'audio':
      return t`音频`;
    case 'image':
      return t`图片`;
  }
}

function isExternalFileDrag(transfer: DataTransfer | null): boolean {
  if (transfer === null || hasProjectMediaDrag(transfer)) return false;
  return Array.from(transfer.types).includes('Files');
}

function decodeFileUriToPath(uri: string): string | null {
  const trimmed = uri.trim();
  if (!trimmed.toLocaleLowerCase().startsWith('file://')) return null;
  try {
    const parsed = new URL(trimmed);
    const decoded = decodeURIComponent(parsed.pathname);
    // Windows file URIs look like file:///C:/path/clip.mp4 -> C:/path/clip.mp4.
    const normalized = /^\/[A-Za-z]:\//u.test(decoded) ? decoded.slice(1) : decoded;
    return normalized.trim() === '' ? null : normalized;
  } catch {
    return null;
  }
}

function extractDroppedFilePaths(transfer: DataTransfer): string[] {
  const seen = new Set<string>();
  const paths: string[] = [];
  const push = (candidate: string | null) => {
    if (candidate === null) return;
    const trimmed = candidate.trim();
    if (trimmed === '' || seen.has(trimmed)) return;
    seen.add(trimmed);
    paths.push(trimmed);
  };
  for (const file of Array.from(transfer.files)) {
    const maybePath = (file as File & { readonly path?: unknown }).path;
    if (typeof maybePath === 'string') push(maybePath);
  }
  const uriList = transfer.getData('text/uri-list');
  if (uriList !== '') {
    for (const line of uriList.split(/\r?\n/u)) {
      if (line.trim() === '' || line.startsWith('#')) continue;
      push(decodeFileUriToPath(line));
    }
  }
  return paths;
}

function pointInsideElement(element: HTMLElement | null, position: { readonly x: number; readonly y: number }): boolean {
  if (element === null) return false;
  const rect = element.getBoundingClientRect();
  if (rect.width <= 0 || rect.height <= 0) return false;
  const dpr = window.devicePixelRatio || 1;
  const x = position.x / dpr;
  const y = position.y / dpr;
  return x >= rect.left && x <= rect.right && y >= rect.top && y <= rect.bottom;
}

export function ProjectMediaBrowser({
  simpleMode = false,
  query,
  normalizedQuery,
  stateFilter,
  view,
  pending,
  busy,
  importAvailable,
  importing,
  importDisabledReason,
  relinkAvailable,
  relinkDisabledReason,
  proxiesEnabled,
  generatingProxyAssetId,
  proxyCleanupBusy,
  selected,
  selectedKey,
  filtered,
  repeatedNames,
  automateAssets,
  sourcePatches,
  canEditAsset,
  onQueryChange,
  onStateFilterChange,
  onViewChange,
  onSelectKey,
  onShowSource,
  onCreateFromDemo,
  onSelectTimelineClip,
  onImport,
  onImportPaths,
  onInsert,
  onOverwrite,
  onRelink,
  onOpenDeleteDialog,
  onGenerateProxy,
  onToggleProxies,
  onCleanupProxies,
  onOpenAutomate,
  onOpenMulticam,
}: {
  readonly query: string;
  readonly normalizedQuery: string;
  readonly stateFilter: MediaStateFilter;
  readonly view: ProjectMediaView;
  readonly pending: boolean;
  readonly busy: boolean;
  readonly importAvailable: boolean;
  readonly importing: boolean;
  readonly importDisabledReason: string | undefined;
  readonly relinkAvailable: boolean;
  readonly relinkDisabledReason: string | undefined;
  readonly proxiesEnabled: boolean;
  readonly generatingProxyAssetId: string | null;
  readonly proxyCleanupBusy: boolean;
  readonly selected: ProjectMediaItem | null;
  readonly selectedKey: string | null;
  readonly filtered: readonly ProjectMediaItem[];
  readonly repeatedNames: ReadonlySet<string>;
  readonly automateAssets: readonly MediaAsset[];
  readonly sourcePatches: Readonly<Record<string, ProjectSourcePatch>>;
  readonly canEditAsset: (asset: MediaAsset, sourcePatch: ProjectSourcePatch) => boolean;
  readonly onQueryChange: (value: string) => void;
  readonly onStateFilterChange: (value: MediaStateFilter) => void;
  readonly onViewChange: (value: ProjectMediaView) => void;
  readonly onSelectKey: (key: string) => void;
  readonly onShowSource: () => void;
  readonly onCreateFromDemo: () => void;
  readonly onSelectTimelineClip: (clipId: string, startSeconds: number) => void;

  readonly onImport: () => void;
  readonly onImportPaths?: ((paths: readonly string[]) => void) | undefined;
  readonly onInsert: (asset: MediaAsset, sourceRange: ProjectSourceRange, sourcePatch: ProjectSourcePatch) => void;
  readonly onOverwrite: (asset: MediaAsset, sourceRange: ProjectSourceRange, sourcePatch: ProjectSourcePatch) => void;
  readonly onRelink: (asset: MediaAsset) => void;
  readonly onOpenDeleteDialog: (asset: MediaAsset) => void;
  readonly onGenerateProxy: (asset: MediaAsset) => void;
  readonly onToggleProxies: () => void;
  readonly onCleanupProxies: () => void;
  readonly onOpenAutomate: () => void;
  readonly onOpenMulticam: () => void;
  readonly simpleMode?: boolean | undefined;
}) {
  const [optionsOpen, setOptionsOpen] = useState(false);
  const [kindFilter, setKindFilter] = useState<MediaKindFilter>('all');
  const [sortKey, setSortKey] = useState<MediaSortKey>('project');
  const [groupBy, setGroupBy] = useState<MediaGroupBy>('state');
  const [osDropActive, setOsDropActive] = useState(false);
  const containerRef = useRef<HTMLElement | null>(null);
  const dragDepthRef = useRef(0);
  const onImportPathsRef = useRef(onImportPaths);
  // oxlint-disable-next-line react/refs -- latest callback ref for native WebView drag-drop listener
  onImportPathsRef.current = onImportPaths;

  useEffect(() => {
    if (!importAvailable || importing) return;
    let disposed = false;
    let unlisten: (() => void) | undefined;
    void subscribeLocalFileDragDrop((event) => {
      if (disposed) return;
      if (event.type === 'leave') {
        setOsDropActive(false);
        return;
      }
      const inside = pointInsideElement(containerRef.current, event.position);
      if (event.type === 'enter' || event.type === 'over') {
        setOsDropActive(inside);
        return;
      }
      setOsDropActive(false);
      if (inside && event.paths.length > 0) {
        onImportPathsRef.current?.(event.paths);
      }
    }).then((stop) => {
      if (disposed) stop();
      else unlisten = stop;
    }).catch(() => undefined);
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [importAvailable, importing]);

  const handleOsDragEnter = (event: ReactDragEvent<HTMLElement>) => {
    if (!isExternalFileDrag(event.dataTransfer)) return;
    event.preventDefault();
    dragDepthRef.current += 1;
    setOsDropActive(true);
  };

  const handleOsDragOver = (event: ReactDragEvent<HTMLElement>) => {
    if (!isExternalFileDrag(event.dataTransfer)) return;
    event.preventDefault();
    event.dataTransfer.dropEffect = importAvailable && !importing ? 'copy' : 'none';
    if (!osDropActive) setOsDropActive(true);
  };

  const handleOsDragLeave = (event: ReactDragEvent<HTMLElement>) => {
    if (!isExternalFileDrag(event.dataTransfer)) return;
    dragDepthRef.current = Math.max(0, dragDepthRef.current - 1);
    if (dragDepthRef.current === 0) setOsDropActive(false);
  };

  const handleOsDrop = (event: ReactDragEvent<HTMLElement>) => {
    if (!isExternalFileDrag(event.dataTransfer)) return;
    event.preventDefault();
    event.stopPropagation();
    dragDepthRef.current = 0;
    setOsDropActive(false);
    if (!importAvailable || importing) return;
    const paths = extractDroppedFilePaths(event.dataTransfer);
    if (paths.length > 0) {
      onImportPaths?.(paths);
      return;
    }
    toast.info(t`无法读取拖入文件的本地路径，请点击「导入」选择文件`);
  };
  const kindCounts = useMemo(() => mediaKindCounts(filtered), [filtered]);
  const organized = useMemo(() => organizeMediaItems(filtered, kindFilter, sortKey), [filtered, kindFilter, sortKey]);
  const groups = groupBy === 'kind'
    ? groupMediaItemsByKind(organized).map(({ kind, items }) => ({
        label: mediaKindLabel(kind), tone: kind === 'audio' ? 'ok' as const : 'accent' as const, items,
      }))
    : [
        { label: t`Demo 片段`, tone: 'warn', items: organized.filter(isDemoClipItem) },
        { label: t`时间线片段`, tone: 'ok', items: organized.filter((item) => item.timelineClip !== null && !isDemoClipItem(item)) },
        { label: t`导入素材`, tone: 'accent', items: organized.filter((item) => item.timelineClip === null) },
      ] as const;
  const noActiveFilters = normalizedQuery === '' && stateFilter === 'all' && kindFilter === 'all';
  const selectItem = (item: ProjectMediaItem) => {
    onSelectKey(item.key);
    if (item.timelineClip !== null) {
      onSelectTimelineClip(item.timelineClip.id, item.timelineClip.placement.start);
    }
  };

  const buildItemActions = (item: ProjectMediaItem): readonly OverflowMenuItem[] => {
    const asset = item.sourceAsset;
    const itemsList: OverflowMenuItem[] = [
      {
        id: 'inspect-source',
        label: t`检查源片段`,
        onSelect: () => {
          onSelectKey(item.key);
          if (item.timelineClip !== null) {
            onSelectTimelineClip(item.timelineClip.id, item.timelineClip.placement.start);
          }
          onShowSource();
        },
      },
    ];
    if (previewsInProgram(item) && item.timelineClip !== null) {
      const clip = item.timelineClip;
      itemsList.push({
        id: 'preview-program',
        label: t`在节目监视器预览`,
        onSelect: () => {
          onSelectKey(item.key);
          onSelectTimelineClip(clip.id, clip.placement.start);
        },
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
      const editBlocked = busy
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
          onSelect: () => onOpenDeleteDialog(asset),
        },
      );
    }
    return itemsList;
  };

  return (
    <section
      ref={containerRef}
      className="@container relative flex h-full min-h-0 min-w-0 flex-col overflow-hidden bg-bg"
      aria-label={t`项目素材`}
      data-os-file-drop-active={osDropActive ? 'true' : undefined}
      onDragEnter={handleOsDragEnter}
      onDragOver={handleOsDragOver}
      onDragLeave={handleOsDragLeave}
      onDrop={handleOsDrop}
    >
      {osDropActive ? (
        <div
          role="status"
          data-os-file-drop-overlay
          className={cn(
            'pointer-events-none absolute inset-1.5 z-40 flex flex-col items-center justify-center gap-1.5 rounded-md border-2 border-dashed px-4 text-center backdrop-blur-[1px]',
            importAvailable && !importing
              ? 'border-accent bg-accent-100/85 text-accent-900'
              : 'border-neutral-400 bg-surface-chrome/90 text-neutral-600',
          )}
        >
          <FolderInput className={cn('size-6', importAvailable && !importing ? 'text-accent' : 'text-neutral-500')} aria-hidden="true" />
          <p className="text-xs font-semibold">
            {!importAvailable
              ? <Trans>仅桌面端支持拖入本地素材</Trans>
              : importing
                ? <Trans>正在导入素材，请稍候…</Trans>
                : <Trans>释放以导入本地素材</Trans>}
          </p>
          {importAvailable && !importing ? (
            <p className="text-xs text-accent-800"><Trans>支持视频、音频与图片文件</Trans></p>
          ) : null}
        </div>
      ) : null}
      <header data-project-media-toolbar className="min-w-0 flex-none border-b border-divider bg-surface-chrome/40 px-3 py-2">
        <div className="flex min-w-0 items-center gap-1.5">
          <Button
            size="sm"
            variant="secondary"
            title={t`Demo 选材`}
            className="gap-1.5 @max-[380px]:size-[var(--h-ctl-sm)] @max-[380px]:px-0"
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
          {simpleMode ? null : (
            <>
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
                onChange={onViewChange}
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
                    disabled: busy,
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
                    disabled: busy || automateAssets.length === 0,
                    disabledReason: automateAssets.length === 0
                      ? t`需要至少 1 个就绪视频素材`
                      : undefined,
                    onSelect: onOpenAutomate,
                  },
                  {
                    id: 'multicam-sequence',
                    label: t`创建多机位序列`,
                    disabled: busy || automateAssets.length < 2,
                    disabledReason: automateAssets.length < 2
                      ? t`需要至少 2 个就绪视频素材`
                      : undefined,
                    onSelect: onOpenMulticam,
                  },
                ]}
              />
            </>
          )}
        </div>
      </header>

      <div
        data-project-media-filters
        className={cn(
          'grid min-w-0 flex-none grid-cols-1 gap-2 border-b border-divider bg-bg px-3 py-2',
          !simpleMode && '@min-[240px]:grid-cols-[minmax(0,1fr)_6.75rem]',
        )}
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
            placeholder={t`搜索素材`}
            onChange={(event) => onQueryChange(event.currentTarget.value)}
          />
        </label>
        {simpleMode ? null : (
          <NativeSelect
            size="sm"
            value={stateFilter}
            aria-label={t`筛选素材状态`}
            onChange={(event) => onStateFilterChange(event.currentTarget.value as MediaStateFilter)}
          >
            <option value="all">{t`全部状态`}</option>
            <option value="planned">{t`未录制`}</option>
            <option value="recorded">{t`已录制`}</option>
            <option value="used">{t`已用`}</option>
            <option value="imported">{t`未使用`}</option>
          </NativeSelect>
        )}
      </div>

      <div
        data-project-media-quick-filters
        className="flex min-w-0 flex-none flex-wrap items-center gap-1 border-b border-divider bg-bg px-2 py-1.5"
      >
        <div role="group" aria-label={t`按类型筛选素材`} className="flex min-w-0 flex-1 items-center gap-0.5">
          {MEDIA_KIND_FILTERS.map((kind) => (
            <Button
              key={kind}
              size="xs"
              variant="ghost"
              aria-pressed={kindFilter === kind}
              data-media-kind-filter={kind}
              className={cn(
                'min-w-0 flex-1 gap-0.5 whitespace-nowrap rounded-md border-0 px-1 text-xs font-medium',
                kindFilter === kind
                  ? 'bg-accent-100 text-accent-900 hover:not-disabled:bg-accent-100'
                  : 'border-divider text-neutral-600 hover:not-disabled:text-text',
              )}
              onClick={() => setKindFilter(kind)}
            >
              <span className="truncate">{mediaKindLabel(kind)}</span>
              <span className="hidden shrink-0 font-mono text-xs tabular-nums opacity-70 @min-[316px]:inline">{kindCounts[kind]}</span>
            </Button>
          ))}
        </div>
        {simpleMode ? null : (
          <Button variant="ghost" size="xs" icon aria-expanded={optionsOpen} aria-label={t`分组与排序`} title={t`分组与排序`}
            className={cn('size-6 shrink-0 rounded-sm', (optionsOpen || sortKey !== 'project' || groupBy !== 'state') && 'bg-accent-100 text-accent-700')}
            onClick={() => setOptionsOpen((open) => !open)}>
            <SlidersHorizontal className="size-3.5" aria-hidden="true" />
          </Button>
        )}
        {optionsOpen && <div className="grid w-full grid-cols-2 gap-1">
          <NativeSelect
            size="sm"
            value={groupBy}
            aria-label={t`素材分组方式`}
            onChange={(event) => setGroupBy(event.currentTarget.value as MediaGroupBy)}
          >
            <option value="state">{t`按状态分组`}</option>
            <option value="kind">{t`按类型分组`}</option>
          </NativeSelect>
          <NativeSelect
            size="sm"
            value={sortKey}
            aria-label={t`素材排序`}
            onChange={(event) => setSortKey(event.currentTarget.value as MediaSortKey)}
          >
            <option value="project">{t`项目顺序`}</option>
            <option value="name">{t`按名称`}</option>
            <option value="duration">{t`按时长`}</option>
            <option value="usage">{t`已用优先`}</option>
          </NativeSelect>
        </div>}
      </div>

      <div className="min-h-0 min-w-0 flex-1 overflow-y-auto" aria-live="polite" data-project-media-list>
        {pending ? <ProjectMediaSkeleton view={view} /> : organized.length > 0 ? (
          <div role="listbox" aria-label={t`项目素材列表`}>
            {groups.map((group) => (
              <MediaItemSection
                key={group.label}
                {...group}
                view={view}
                selectedKey={selectedKey}
                repeatedNames={repeatedNames}
                getItemActions={buildItemActions}
                onSelect={selectItem}
              />
            ))}
          </div>
        ) : (
          <Empty
            headingLevel={2}
            className="m-3 min-h-40 min-w-0 p-3"
            title={noActiveFilters ? <Trans>项目还没有素材</Trans> : <Trans>没有匹配的素材</Trans>}
            description={noActiveFilters
              ? <Trans>时间线上未录制的片段、已录制的片段和导入素材都会显示在这里。</Trans>
              : <Trans>调整搜索词或素材状态筛选。</Trans>}
            actions={!noActiveFilters ? (
              <Button
                size="sm"
                variant="secondary"
                onClick={() => {
                  onQueryChange('');
                  onStateFilterChange('all');
                  setKindFilter('all');
                }}
              >
                <Trans>清空筛选</Trans>
              </Button>
            ) : (
              <div className="flex flex-wrap items-center justify-center gap-1.5">
                <Button
                  size="sm"
                  variant="primary"
                  onClick={onCreateFromDemo}
                >
                  <Trans>从 Demo 选材</Trans>
                </Button>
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
              </div>
            )}
          />
        )}
      </div>
    </section>
  );
}
