import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { ChevronLeft, ChevronRight, ChevronsLeft, ChevronsRight, Pause, Play } from 'lucide-react';

import { Button, cn } from '../../../design/primitives';
import { formatTimelinePosition, type TimelineTimeDisplayMode } from '../../../design/timeline';
import type { TimelineClip, TimelineClipMaterializationState } from '../../../shared/desktop/dto';
import { resolveTimelineMaterial } from '../timelineMaterial';
import type { ProgramSourceStatusKind } from './types';

function ProgramSourceStatusPill({ status }: { readonly status: ProgramSourceStatusKind }) {
  const toneClass = status === 'recorded'
    ? 'border-ok-border bg-ok-surface text-ok-text'
    : status === 'rendered-preview'
      ? 'border-accent-300 bg-accent-100 text-accent-700'
      : status === 'stale'
        ? 'border-fail-border bg-fail-surface text-fail-text'
        : status === 'planned-preview'
          ? 'border-warn-border bg-warn-surface text-warn-text'
          : 'border-divider bg-bg text-neutral-700';
  const dotClass = status === 'recorded'
    ? 'bg-ok'
    : status === 'rendered-preview'
      ? 'bg-accent'
      : status === 'stale'
        ? 'bg-fail'
        : status === 'planned-preview'
          ? 'bg-warn'
          : 'bg-neutral-400';
  return (
    <span
      data-program-source-status={status}
      className={cn(
        'inline-flex flex-none items-center gap-1.5 whitespace-nowrap rounded-sm border px-2 py-0.5 text-xs font-medium leading-4',
        toneClass,
      )}
    >
      <span className={cn('size-1.5 flex-none rounded-full', dotClass)} aria-hidden="true" />
      {status === 'planned-preview'
        ? <Trans>待录制 · 3D 预演</Trans>
        : status === 'planned'
          ? <Trans>待录制</Trans>
          : status === 'stale'
            ? <Trans>需要重录</Trans>
            : status === 'rendered-preview'
              ? <Trans>已渲染预览</Trans>
              : <Trans>已录制</Trans>}
    </span>
  );
}

export function ProgramTransportBar({
  title,
  sourceStatus,
  playing,
  playbackRate,
  fps,
  timeDisplayMode,
  timeSeconds,
  onTogglePlayback,
  onShuttle,
  onStepFrame,
}: {
  readonly title: string | undefined;
  readonly sourceStatus: ProgramSourceStatusKind | null;
  readonly playing: boolean;
  readonly fps: number;
  readonly timeDisplayMode: TimelineTimeDisplayMode;
  readonly playbackRate: number;
  readonly timeSeconds: number;
  readonly onTogglePlayback: () => void;
  readonly onShuttle: (direction: -1 | 0 | 1) => void;
  readonly onStepFrame: (direction: -1 | 1) => void;
}) {
  return (
    <div
      data-program-transport
      className="flex min-h-[var(--h-bar)] flex-none flex-wrap items-center justify-between gap-x-2 gap-y-1 border-t border-divider bg-surface-chrome/60 px-3 py-1.5 text-xs text-text @min-[460px]/program:grid @min-[460px]/program:grid-cols-[minmax(0,1fr)_auto_minmax(0,1fr)] @min-[460px]/program:items-center @min-[460px]/program:gap-x-3 @min-[460px]/program:py-1"
    >
      <div className="flex min-w-0 items-center gap-2 @min-[460px]/program:justify-self-start">
        <span
          data-program-timecode
          className="flex-none whitespace-nowrap rounded-sm border border-divider/80 bg-bg px-2 py-0.5 font-mono text-xs font-medium tracking-tight tabular-nums text-text"
        >
          {formatTimelinePosition(timeSeconds, fps, timeDisplayMode)}
        </span>
        {title === undefined || title === '' ? null : (
          <span
            className="hidden min-w-0 truncate font-medium text-neutral-600 @min-[520px]/program:block"
            title={title}
          >
            {title}
          </span>
        )}
      </div>
      <div
        data-program-transport-controls
        className="flex flex-none items-center justify-center gap-0.5 @min-[460px]/program:justify-self-center"
      >
        <Button
          variant="ghost"
          size="xs"
          icon
          className="rounded-sm"
          aria-label={t`上一帧`}
          onClick={() => onStepFrame(-1)}
        >
          <ChevronLeft className="size-4" aria-hidden="true" />
        </Button>
        <Button
          variant="ghost"
          size="xs"
          icon
          className="hidden rounded-sm @min-[380px]/program:inline-flex"
          aria-label={t`J 反向播放`}
          onClick={() => onShuttle(-1)}
        >
          <ChevronsLeft className="size-4" aria-hidden="true" />
        </Button>
        <Button
          variant={playing ? 'primary' : 'secondary'}
          size="sm"
          icon
          className={cn(
            'mx-0.5 rounded-md shadow-[var(--shadow-sm)]',
            !playing && 'border-divider bg-bg text-text hover:not-disabled:bg-neutral-100',
          )}
          aria-label={playing ? t`K 暂停时间轴` : t`播放时间轴`}
          onClick={playing ? () => onShuttle(0) : onTogglePlayback}
        >
          {playing ? <Pause className="size-4" aria-hidden="true" /> : <Play className="size-4 translate-x-[0.5px]" aria-hidden="true" />}
        </Button>
        <Button
          variant="ghost"
          size="xs"
          icon
          className="hidden rounded-sm @min-[380px]/program:inline-flex"
          aria-label={t`L 正向播放`}
          onClick={() => onShuttle(1)}
        >
          <ChevronsRight className="size-4" aria-hidden="true" />
        </Button>
        <Button
          variant="ghost"
          size="xs"
          icon
          className="rounded-sm"
          aria-label={t`下一帧`}
          onClick={() => onStepFrame(1)}
        >
          <ChevronRight className="size-4" aria-hidden="true" />
        </Button>
      </div>
      <div className="flex min-w-0 items-center justify-end gap-2 @min-[460px]/program:justify-self-end">
        <span
          className={
            playing
              ? 'flex-none whitespace-nowrap font-mono font-medium tabular-nums text-accent-700'
              : 'hidden flex-none whitespace-nowrap tabular-nums text-neutral-500 @min-[540px]/program:inline'
          }
        >
          {playing ? `${playbackRate.toFixed(1)}x` : <Trans>暂停</Trans>}
        </span>
        {sourceStatus === null ? null : <ProgramSourceStatusPill status={sourceStatus} />}
      </div>
    </div>
  );
}

export function materialLabel(clip: TimelineClip, deliveryState?: TimelineClipMaterializationState) {
  if (deliveryState === 'stale') return <Trans>需要重录</Trans>;
  if (deliveryState === 'unbound' || deliveryState === 'unrecorded') return <Trans>未录制</Trans>;
  const state = resolveTimelineMaterial(clip.material, clip.placement).state;
  if (state === 'stale') return <Trans>需要重录</Trans>;
  return state === 'planned' ? <Trans>未录制</Trans> : <Trans>已录制</Trans>;
}
