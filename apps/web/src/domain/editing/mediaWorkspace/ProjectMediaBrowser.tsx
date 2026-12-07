import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import {
  Ellipsis,
  FileVideo2,
  FolderInput,
  Grid2X2,
  List,
  MonitorPlay,
  Search,
} from 'lucide-react';

import { Empty } from '../../../design/data';
import { OverflowMenu, type OverflowMenuItem } from '../../../design/layout';
import { Button, Input, NativeSelect, Seg } from '../../../design/primitives';
import type { MediaAsset } from '../../../shared/desktop/dto';
import {
  isStillImageMediaAsset,
  mediaAssetEditDuration,
  projectMediaAssetKind,
} from '../mediaDrag';
import { MediaItemSection, ProjectMediaSkeleton } from './ProjectMediaListSection';
import type {
  MediaStateFilter,
  ProjectMediaItem,
  ProjectMediaView,
  ProjectSourcePatch,
  ProjectSourceRange,
} from './types';

export function ProjectMediaBrowser({
  query,
  normalizedQuery,
  stateFilter,
  view,
  pending,
  readOnly,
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
  plannedItems,
  recordedItems,
  importedItems,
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
  onRequestRecording,
  onImport,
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
  readonly readOnly: boolean;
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
  readonly plannedItems: readonly ProjectMediaItem[];
  readonly recordedItems: readonly ProjectMediaItem[];
  readonly importedItems: readonly ProjectMediaItem[];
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
  readonly onRequestRecording: (clipId: string) => void;
  readonly onImport: () => void;
  readonly onInsert: (asset: MediaAsset, sourceRange: ProjectSourceRange, sourcePatch: ProjectSourcePatch) => void;
  readonly onOverwrite: (asset: MediaAsset, sourceRange: ProjectSourceRange, sourcePatch: ProjectSourcePatch) => void;
  readonly onRelink: (asset: MediaAsset) => void;
  readonly onOpenDeleteDialog: (asset: MediaAsset) => void;
  readonly onGenerateProxy: (asset: MediaAsset) => void;
  readonly onToggleProxies: () => void;
  readonly onCleanupProxies: () => void;
  readonly onOpenAutomate: () => void;
  readonly onOpenMulticam: () => void;
}) {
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
          onSelect: () => onOpenDeleteDialog(asset),
        },
      );
    }
    return itemsList;
  };

  return (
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
                onSelect: onOpenAutomate,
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
                onSelect: onOpenMulticam,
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
            onChange={(event) => onQueryChange(event.currentTarget.value)}
          />
        </label>
        <NativeSelect
          size="sm"
          value={stateFilter}
          aria-label={t`筛选素材状态`}
          onChange={(event) => onStateFilterChange(event.currentTarget.value as MediaStateFilter)}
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
                onSelectKey(item.key);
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
                onSelectKey(item.key);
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
              onSelect={(item) => onSelectKey(item.key)}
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
                  onQueryChange('');
                  onStateFilterChange('all');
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
}
