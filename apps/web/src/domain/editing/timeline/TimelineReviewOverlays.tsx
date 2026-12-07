import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { MoveRight } from 'lucide-react';

import { OverflowMenu } from '../../../design/layout';
import { Button, cn } from '../../../design/primitives';
import { clusterTimelinePins } from '../../../design/timeline/marker';
import { timeToPx, type TimeScale } from '../../../design/timeline/timeScale';
import type { TimelineClip } from '../../../shared/desktop/dto';
import { hasTimelineDelta, type TimelineClipChange } from '../timelineChangeProjection';
import { formatSeconds, formatSignedSeconds } from './helpers';

export function TimelineReviewLane({
  changes,
  selectedChange,
  rippleChange,
  scale,
  contentWidth,
  scrollLeft,
  onSelectChange,
  onRevertReview,
  canRevertReview,
}: {
  readonly changes: readonly TimelineClipChange[];
  readonly selectedChange: TimelineClipChange | null;
  readonly rippleChange: TimelineClipChange | null;
  readonly scale: TimeScale;
  readonly contentWidth: number;
  readonly scrollLeft: number;
  readonly onSelectChange: (change: TimelineClipChange) => void;
  readonly onRevertReview: () => void;
  readonly canRevertReview: boolean;
}) {
  const selectedStart = selectedChange?.current?.placement.start
    ?? selectedChange?.previous?.placement.start
    ?? 0;
  const popoverLeft = Math.max(4, Math.min(timeToPx(scale, selectedStart), contentWidth - 260));
  return (
    <div className={cn('grid flex-none grid-cols-[var(--w-track-head)_minmax(0,1fr)] border-b border-divider bg-surface-chrome', selectedChange === null ? 'h-9' : 'h-20')}>
      <div className="flex items-center gap-2 border-r border-divider py-2 pl-12 pr-3 text-xs font-medium text-neutral-600">
        <span className="font-mono text-neutral-500">Δ</span>
        <Trans>修改注释</Trans>
      </div>
      <div className="relative min-w-0 overflow-hidden">
        <div
          className="relative h-full"
          style={{ width: contentWidth, transform: `translateX(${-scrollLeft}px)` }}
        >
          {clusterTimelinePins(
            changes.filter((change) => !change.rippleOnly),
            (change) => change.current?.placement.start ?? change.previous?.placement.start ?? 0,
            scale,
          ).map((group) => {
            const change = group.items[0]!;
            const label = (item: TimelineClipChange) => `${item.number} · ${item.current?.name ?? item.previous?.name ?? ''}`;
            const pinClass = cn(
              'h-5 min-w-5 rounded-sm px-1 font-mono text-xs font-medium outline-none hover:bg-accent-100 focus-visible:ring-1 focus-visible:ring-accent-500',
              change.kind === 'removed' ? 'text-fail-text'
                : change.kind === 'added' ? 'text-ok-text' : 'text-accent-700',
            );
            return (
              <div key={change.clipId} className="absolute top-2" style={{ left: group.left }} data-review-pin>
                {group.items.length > 1 ? (
                  <OverflowMenu
                    align="start"
                    label={t`查看此处 ${group.items.length} 项修改`}
                    triggerLabel={group.items.length}
                    triggerClassName="h-5 min-w-6 gap-0.5 rounded-sm bg-neutral-200 px-1 font-mono text-xs text-neutral-700 hover:bg-accent-100"
                    items={group.items.map((item) => ({
                      id: item.clipId,
                      label: label(item),
                      current: item === selectedChange,
                      onSelect: () => onSelectChange(item),
                    }))}
                  />
                ) : (
                  <Button
                    variant="ghost"
                    size="xs"
                    className={pinClass}
                    aria-label={t`查看修改 ${change.number}`}
                    title={label(change)}
                    onClick={() => onSelectChange(change)}
                  >
                    {change.kind === 'removed' ? '−' : change.kind === 'added' ? '+' : 'Δ'}{change.number}
                  </Button>
                )}
              </div>
            );
          })}
          {rippleChange === null ? null : <TimelineRippleIndicator change={rippleChange} scale={scale} />}
          {selectedChange === null ? null : (
            <TimelineChangePopover
              change={selectedChange}
              left={popoverLeft}
              onRevertReview={onRevertReview}
              canRevertReview={canRevertReview}
            />
          )}
        </div>
      </div>
    </div>
  );
}

export function TimelineChangeGhosts({
  changes,
  scale,
  audio,
}: {
  readonly changes: readonly TimelineClipChange[];
  readonly scale: TimeScale;
  readonly audio: boolean;
}) {
  return <>{changes.map((change) => {
    const previous = change.previous;
    if (previous === null) return null;
    const current = change.current;
    const shortened = current !== null
      && !hasTimelineDelta(change.startDelta)
      && change.durationDelta < 0;
    const start = shortened
      ? current.placement.start + current.placement.duration
      : previous.placement.start;
    const duration = shortened
      ? -change.durationDelta
      : previous.placement.duration;
    if (duration <= 0) return null;
    return (
      <span
        key={`ghost:${change.clipId}`}
        className={cn(
          'pointer-events-none absolute inset-y-1 z-0 overflow-hidden border border-dashed border-fail-border bg-fail-surface/75 text-xs text-fail-text',
          audio && 'inset-y-0 bg-fail-surface/60',
        )}
        style={{ left: timeToPx(scale, start), width: Math.max(2, timeToPx(scale, duration)) }}
        aria-label={t`原位置 ${previous.name}`}
      >
        {audio ? null : <span className="absolute left-1 top-1 whitespace-nowrap"><Trans>原位置</Trans></span>}
      </span>
    );
  })}</>;
}

function TimelineRippleIndicator({
  change,
  scale,
}: {
  readonly change: TimelineClipChange;
  readonly scale: TimeScale;
}) {
  if (change.current === null || !hasTimelineDelta(change.startDelta)) return null;
  return (
    <span
      className="pointer-events-none absolute top-1 z-30 flex h-5 items-center gap-1 rounded-sm border border-accent-200 bg-accent-100 px-1.5 text-xs font-medium text-accent-700"
      style={{ left: timeToPx(scale, change.current.placement.start) }}
      aria-label={t`后续片段移动 ${formatSignedSeconds(change.startDelta)}`}
    >
      <MoveRight className="size-3" aria-hidden="true" />
      <Trans>后续片段 {formatSignedSeconds(change.startDelta)}</Trans>
    </span>
  );
}

export function TimelineClipChangeOverlay({
  change,
  clip,
  scale,
  compact = false,
}: {
  readonly change: TimelineClipChange;
  readonly clip: TimelineClip;
  readonly scale: TimeScale;
  readonly compact?: boolean | undefined;
}) {
  const originalOut = change.originalOut;
  const extensionStart = originalOut === null ? null : originalOut - clip.placement.start;
  const showsExtension = change.kind === 'modified'
    && change.durationDelta > 0
    && extensionStart !== null
    && extensionStart >= 0
    && extensionStart < clip.placement.duration;
  return (
    <span className="pointer-events-none absolute inset-0 z-20" aria-hidden="true">
      {showsExtension ? (
        <span
          className="absolute inset-y-0 border-l border-dashed border-fail-border bg-ok-surface/80"
          style={{ left: timeToPx(scale, extensionStart), right: 0 }}
        >
          {compact ? null : (
            <>
              <span className="absolute -left-px top-0 whitespace-nowrap px-1 text-xs text-fail-text"><Trans>原出点</Trans></span>
              <span className="absolute bottom-4 right-1 font-mono text-xs font-medium text-ok-text">{formatSignedSeconds(change.durationDelta)}</span>
            </>
          )}
        </span>
      ) : null}
    </span>
  );
}

function TimelineChangePopover({
  change,
  left,
  onRevertReview,
  canRevertReview,
}: {
  readonly change: TimelineClipChange;
  readonly left: number;
  readonly onRevertReview: () => void;
  readonly canRevertReview: boolean;
}) {
  const current = change.current;
  if (current === null) return null;
  return (
    <aside
      className="absolute inset-y-1 z-40 flex w-64 flex-col justify-center rounded-sm border border-divider bg-bg px-2 text-xs shadow-sm"
      style={{ left }}
      aria-label={t`时间轴修改 ${change.number}`}
    >
      <div className="flex items-center gap-2 font-semibold leading-4">
        <span className="rounded-sm bg-accent-100 px-1.5 py-0.5 font-mono text-xs text-accent-700">Δ{change.number}</span>
        <span className="truncate">{current.name}</span>
      </div>
      {change.previous === null ? (
        <p className="text-xs text-neutral-600"><Trans>Agent 新增片段 · {formatSeconds(current.placement.duration)}</Trans></p>
      ) : (
        <p className="flex items-center gap-1.5 text-xs text-neutral-600">
          <span className="font-mono">{formatSeconds(change.previous.placement.duration)}</span>
          <span aria-hidden="true">→</span>
          <span className="font-mono">{formatSeconds(current.placement.duration)}</span>
          {hasTimelineDelta(change.durationDelta) ? <span className="rounded-sm bg-ok-surface px-1 text-ok-text"><Trans>波纹 {formatSignedSeconds(change.durationDelta)}</Trans></span> : null}
        </p>
      )}
      <div className="mt-1 flex items-center gap-2 border-t border-divider pt-1">
        <span className="text-xs text-ok-text"><Trans>已应用到时间线</Trans></span>
        <Button variant="secondary" size="xs" className="ml-auto rounded-sm border-divider" disabled={!canRevertReview} onClick={onRevertReview}><Trans>撤销这组修改</Trans></Button>
      </div>
    </aside>
  );
}
