import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { Focus, Info } from 'lucide-react';

import { Button } from '../../../design/primitives';
import { formatMillisecondTimecode } from '../../../design/timeline/timeScale';
import type { TimelineClip } from '../../../shared/desktop/dto';
import { hasTimelineDelta, type TimelineClipChange } from '../timelineChangeProjection';

/* Compact sequence/selection readout that lives inside the single timeline toolbar,
   right before the zoom controls. It replaces the old footer strip. */
export function TimelineStatusReadout({
  selectedClip,
  selectedClips,
  displayedDuration,
  ratePreviewDuration,
  selectedChange,
  previousDuration,
  currentDuration,
  onInspectClip,
  onZoomToSelection,
}: {
  readonly selectedClip: TimelineClip | null;
  readonly selectedClips: readonly TimelineClip[];
  readonly displayedDuration: number;
  readonly ratePreviewDuration: number | null;
  readonly selectedChange: TimelineClipChange | null;
  readonly previousDuration: number | null;
  readonly currentDuration: number;
  readonly onInspectClip: (clipId: string) => void;
  readonly onZoomToSelection: () => void;
}) {
  if (selectedClip === null) {
    return (
      <span data-timeline-status className="ml-auto flex min-w-0 flex-none items-center gap-2 whitespace-nowrap pl-3 text-xs tabular-nums text-neutral-500">
        <span className="flex items-center gap-1"><span className="@max-[1100px]/timeline-toolbar:sr-only"><Trans>序列时长：</Trans></span><strong className="rounded-sm bg-neutral-100 px-1.5 font-mono font-medium leading-5 tabular-nums text-text">{formatMillisecondTimecode(displayedDuration)}</strong></span>
      </span>
    );
  }
  return (
    <div
      role="status"
      aria-label={t`所选片段信息`}
      data-timeline-status
      className="ml-auto flex min-w-0 max-w-[26rem] flex-initial items-center gap-1.5 whitespace-nowrap pl-3 text-xs tabular-nums text-neutral-600"
    >
      <span className="size-2 flex-none rounded-full bg-accent-500" aria-hidden="true" />
      <strong className="min-w-0 truncate font-medium text-text" title={selectedClip.name}>{selectedClip.name}</strong>
      {selectedClips.length > 1 ? <span className="flex-none rounded-sm bg-neutral-100 px-1.5 text-neutral-700"><Trans>已选 {selectedClips.length} 个</Trans></span> : null}
      {ratePreviewDuration === null ? null : (
        <span className="flex-none @max-[760px]/timeline-toolbar:hidden"><Trans>序列时长：</Trans><span className="font-mono">{formatMillisecondTimecode(displayedDuration)}</span></span>
      )}
      {selectedChange !== null && previousDuration !== null && previousDuration > 0 && hasTimelineDelta(currentDuration - previousDuration) ? (
        <span className="flex-none text-neutral-500 @max-[760px]/timeline-toolbar:hidden"><span className="font-mono">{formatMillisecondTimecode(displayedDuration)}</span> · <Trans>原序列</Trans> <span className="font-mono">{formatMillisecondTimecode(previousDuration)}</span></span>
      ) : null}
      <span aria-hidden="true" className="mx-0.5 h-4 w-px flex-none bg-divider" />
      <Button
        variant="ghost"
        size="sm"
        icon
        className="flex-none rounded-sm text-neutral-600 hover:not-disabled:text-text"
        aria-label={t`查看片段详情 ${selectedClip.name}`}
        title={t`片段详情`}
        onClick={() => onInspectClip(selectedClip.id)}
      >
        <Info className="size-4" aria-hidden="true" />
      </Button>
      <Button
        variant="ghost"
        size="sm"
        icon
        className="flex-none rounded-sm text-neutral-600 hover:not-disabled:text-text"
        aria-label={t`缩放至所选片段`}
        title={t`缩放至所选片段`}
        onClick={onZoomToSelection}
      >
        <Focus className="size-4" aria-hidden="true" />
      </Button>
    </div>
  );
}
