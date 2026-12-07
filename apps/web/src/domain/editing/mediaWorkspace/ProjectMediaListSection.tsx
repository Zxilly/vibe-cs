import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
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
