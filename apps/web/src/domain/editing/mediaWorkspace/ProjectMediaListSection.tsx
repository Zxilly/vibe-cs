import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { useState } from 'react';
import { CircleDashed, Ellipsis, FileAudio2, FileVideo2, Gauge } from 'lucide-react';

import { mediaAssetThumbnailPath } from '../../../data/mediaAssets';
import { useNativeShell } from '../../../data/nativeShell';
import { Skeleton } from '../../../design/data';
import { Tooltip } from '../../../design/feedback';
import { OverflowMenu, type OverflowMenuItem } from '../../../design/layout';
import { Button, Surface, cn } from '../../../design/primitives';
import type { MediaAsset } from '../../../shared/desktop/dto';
import {
  clearProjectMediaDrag,
  isStillImageMediaAsset,
  projectMediaAssetKind,
  writeProjectMediaDrag,
} from '../mediaDrag';
import {
  compactMediaDisambiguator,
  formatDuration,
  mediaSourceDetail,
  mediaStateDotClass,
  stateLabel,
} from './mediaWorkspaceHelpers';
import { hoverScrubTime } from './mediaLibraryOrganize';
import type { ProjectMediaItem, ProjectMediaView } from './types';

export function ProjectMediaSkeleton({ view }: { readonly view: ProjectMediaView }) {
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

export function MediaItemSection({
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
        className={view === 'icon' ? 'grid grid-cols-1 gap-1 p-1.5 @min-[224px]:grid-cols-2 @min-[280px]:gap-2 @min-[280px]:p-2.5' : 'divide-y divide-divider/60'}
        data-project-media-view={view}
      >
        {items.map((item) => {
          const selected = item.key === selectedKey;
          const isRepeated = repeatedNames.has(item.name);
          const sourceDetail = isRepeated ? mediaSourceDetail(item) : null;
          const disambiguator = isRepeated ? compactMediaDisambiguator(item) : null;
          const description = sourceDetail === null ? stateLabel(item.state) : `${sourceDetail} · ${stateLabel(item.state)}`;
          const draggableAsset = item.sourceAsset?.metadata_status.status === 'ready'
            ? item.sourceAsset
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
                    ? 'block w-full rounded-none p-1 @min-[280px]:p-2'
                    : 'grid h-full min-w-0 flex-1 grid-cols-[auto_minmax(0,1fr)] @min-[290px]:grid-cols-[auto_minmax(0,1fr)_auto] items-center gap-x-2.5 rounded-none pl-2 pr-1.5 py-1.5',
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
                <MediaThumbnail item={item} view={view} />
                <span className={cn('min-w-0', view === 'list' && 'grid')}>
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
                        'block max-w-full truncate leading-4',
                      )}
                    >
                      {disambiguator}
                    </span>
                  )}
                </span>
                <span className={cn(
                  'flex min-w-0 items-center gap-1.5 text-xs',
                  selected ? 'text-accent-800' : 'text-neutral-500',
                  view === 'icon' ? 'mt-0.5 flex-wrap' : 'col-start-2 flex-wrap @min-[290px]:col-start-auto @min-[290px]:justify-end',
                )}>
                  {item.state !== 'stale' ? null : <span className="font-medium text-fail-text">{stateLabel(item.state)}</span>}
                  {item.sourceAsset?.metadata_status.status === 'unavailable' ? (
                    <span className="text-fail-text"><Trans>不可用</Trans></span>
                  ) : null}
                  {item.sourceAsset?.proxy_status.status === 'ready' ? <span className="text-ok-text"><Trans>代理就绪</Trans></span> : null}
                  {item.sourceAsset?.proxy_status.status === 'generating' ? <span className="text-warn-text"><Trans>代理生成中</Trans></span> : null}
                  {item.sourceAsset?.proxy_status.status === 'failed' ? <span className="text-fail-text"><Trans>代理失败</Trans></span> : null}
                  {view === 'icon' ? null : (
                    <span className="min-w-6 text-right font-mono tabular-nums" title={formatDuration(item.durationSeconds)}>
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

export function AssetProxyButton({ asset, generating, busy, compact = false, onGenerate }: {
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

// Keep pointer updates local to one thumbnail, even in a large project.
function MediaThumbnail({ item, view }: { readonly item: ProjectMediaItem; readonly view: ProjectMediaView }) {
  const shell = useNativeShell();
  const [scrub, setScrub] = useState<number | null>(null);
  const grid = view === 'icon';
  const Icon = item.state === 'planned' || item.state === 'stale' ? CircleDashed
    : item.kind === 'audio' ? FileAudio2 : FileVideo2;
  const start = item.timelineClip?.placement.source_in ?? 0;
  const end = item.timelineClip?.placement.source_out ?? item.durationSeconds ?? 0;
  const thumbnail = item.kind === 'video' && item.previewAssetId !== null
    ? shell.mediaSrc(mediaAssetThumbnailPath(item.previewAssetId, scrub ?? start))
    : null;
  const scrubbable = thumbnail !== null && !item.isStillImage && end > start;
  return (
    <span
      className={cn('relative grid place-items-center overflow-hidden bg-media text-on-media-muted',
        grid ? 'mb-1.5 aspect-video w-full rounded-sm' : 'row-span-2 h-9 w-16 flex-none rounded-md @min-[290px]:row-span-1')}
      data-media-hover-scrub={scrubbable ? '' : undefined}
      onPointerMove={(event) => {
        if (!scrubbable || event.buttons || event.pointerType === 'touch') return;
        const bounds = event.currentTarget.getBoundingClientRect();
        if (bounds.width > 0) setScrub(hoverScrubTime({ start, end }, (event.clientX - bounds.left) / bounds.width));
      }}
      onPointerLeave={() => setScrub(null)}
      onPointerDown={() => setScrub(null)}
    >
      <Icon className={cn(grid ? 'size-6' : 'size-4', thumbnail !== null && 'absolute')} aria-hidden="true" />
      {thumbnail !== null && (
        <img className="relative size-full object-cover" src={thumbnail} alt="" loading="lazy" decoding="async"
          draggable={false} aria-hidden="true"
          onLoad={(event) => { event.currentTarget.style.visibility = 'visible'; }}
          onError={(event) => { event.currentTarget.style.visibility = 'hidden'; }}
        />
      )}
      <span data-media-state-dot={item.state} aria-hidden="true"
        className={cn('absolute left-1 top-1 size-1.5 rounded-full ring-1 ring-media/80', mediaStateDotClass(item.state))} />
      {grid && item.timelineClip !== null && (
        <span data-media-usage-badge className="absolute bottom-1 left-1 rounded-sm bg-accent-600/90 px-1 py-0.5 text-xs font-medium leading-none text-on-media">
          <Trans>已用</Trans>
        </span>
      )}
      {grid && (
        <span className="absolute bottom-1 right-1 rounded-sm bg-media/85 px-1 py-0.5 font-mono text-xs leading-none tabular-nums text-on-media">
          {formatDuration(scrub ?? item.durationSeconds).split('.')[0]}
        </span>
      )}
      {scrubbable && scrub !== null && (
        <span data-media-scrub-progress aria-hidden="true" className="absolute inset-x-0 bottom-0 h-0.5 origin-left bg-accent-500"
          style={{ transform: `scaleX(${Math.max(0.04, (scrub - start) / (end - start))})` }} />
      )}
    </span>
  );
}
