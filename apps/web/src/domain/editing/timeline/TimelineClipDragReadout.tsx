import { t } from '@lingui/core/macro';

import { formatMillisecondTimecode, timeToPx, type TimeScale } from '../../../design/timeline/timeScale';
import type { TimelineClip } from '../../../shared/desktop/dto';
import { moveRippleClip, moveRippleClipGroup } from './editingCore';
import type { ClipDragFeedback, ClipDragFeedbackKind } from './clipDragFeedback';
import { formatSignedTimelineDelta } from './helpers';

function kindLabel(kind: ClipDragFeedbackKind): string {
  switch (kind) {
    case 'move': return t`移动`;
    case 'trim_start': return t`修剪入点`;
    case 'trim_end': return t`修剪出点`;
    case 'ripple_start': return t`波纹修剪入点`;
    case 'ripple_end': return t`波纹修剪出点`;
  }
}

// Keep the moving thumbnail under the pointer. Story drops land at a cut,
// so use the same reorder operation as the final edit to show the landing time.
export function TimelineClipDragReadout({ feedback, clip, storyClips, selectedClipIds, scale, left, width }: {
  readonly feedback: ClipDragFeedback;
  readonly clip: TimelineClip;
  readonly storyClips: readonly TimelineClip[] | null;
  readonly selectedClipIds: ReadonlySet<string>;
  readonly scale: TimeScale;
  readonly left: number;
  readonly width: number;
}) {
  let landing: number | null = null;
  if (feedback.kind === 'move' && feedback.targetTrackId === null && storyClips) {
    const reordered = selectedClipIds.has(clip.id) && selectedClipIds.size > 1
      ? moveRippleClipGroup(storyClips, selectedClipIds, clip.id, feedback.anchorTime)
      : moveRippleClip(storyClips, clip.id, feedback.anchorTime);
    landing = reordered.find((item) => item.id === clip.id)!.placement.start;
  }
  const label = kindLabel(feedback.kind);
  const time = formatMillisecondTimecode(landing ?? feedback.anchorTime);
  const delta = formatSignedTimelineDelta(landing === null ? feedback.delta : landing - clip.placement.start);
  const anchor = feedback.edge === 'end' ? left + width : left;
  const trimming = feedback.kind !== 'move';
  const duration = formatMillisecondTimecode(feedback.duration);
  const snapped = feedback.snapEdge !== null;
  const crossTrack = feedback.targetTrackId !== null;
  const summary = [
    `${label} ${time} ${delta}`,
    trimming ? t`时长 ${duration}` : null,
    snapped ? t`已吸附` : null,
    crossTrack ? t`移到其他轨道` : null,
  ].filter((part) => part !== null).join(' · ');
  return (
    <>
      {landing !== null && (
        <span data-timeline-drop-target aria-hidden="true" style={{ left: timeToPx(scale, landing) }}
          className="pointer-events-none absolute inset-y-0 z-50 w-0.5 bg-accent ring-1 ring-bg">
          <span className="absolute -left-1 top-1 size-2.5 rotate-45 border border-bg bg-accent" />
        </span>
      )}
      {feedback.snapEdge === null ? null : (
        <span
          aria-hidden="true"
          data-timeline-drag-snap-edge={feedback.snapEdge}
          className="pointer-events-none absolute inset-y-0 z-50 w-0.5 bg-accent-500"
          style={{ left: feedback.snapEdge === 'start' ? left : left + width }}
        />
      )}
      <span
        role="status"
        data-timeline-drag-readout={feedback.kind}
        aria-label={summary}
        style={{ left: `clamp(0px, ${anchor}px - 110px, 100% - ${trimming ? 315 : 230}px)` }}
        className="pointer-events-none absolute top-1/2 z-50 flex -translate-y-1/2 items-center gap-1.5 whitespace-nowrap rounded-md border border-media-divider bg-media/95 px-2 py-1 font-mono text-xs text-on-media shadow-sm"
      >
        <span className="font-sans">{label}</span>
        <span>{time}</span>
        <strong className="text-accent-200">{delta}</strong>
        {trimming ? <span className="truncate">{t`时长 ${duration}`}</span> : null}
        {snapped ? <span className="rounded-sm border border-accent-200 px-1 font-sans text-accent-200">{t`吸附`}</span> : null}
        {crossTrack ? <span className="rounded-sm border border-accent-200 px-1 font-sans text-accent-200">{t`换轨`}</span> : null}
      </span>
    </>
  );
}
