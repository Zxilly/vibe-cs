import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';

import { cn } from '../../../design/primitives';
import { formatMillisecondTimecode, timeToPx, type TimeScale } from '../../../design/timeline/timeScale';
import type { ProjectMediaDragPayload } from '../mediaDrag';
import type { TimelineClipChange } from '../timelineChangeProjection';
import { timelineGaps, type TimelineGap } from '../timelineGaps';
import { TimelineChangeGhosts } from './TimelineReviewOverlays';
import type { RenderedTrack, SelectedTimelineGap, TimelineDisplaySettings } from './types';

export function TimelineTrackLaneOverlays({
  track,
  storyTrackId,
  scale,
  ghostChanges,
  selectedGap,
  displaySettings,
  throughEditCuts,
  mediaDropPreview,
  onSelectGap,
}: {
  readonly track: RenderedTrack;
  readonly storyTrackId: string;
  readonly scale: TimeScale;
  readonly ghostChanges: readonly TimelineClipChange[];
  readonly selectedGap: SelectedTimelineGap | null;
  readonly displaySettings: TimelineDisplaySettings;
  readonly throughEditCuts: readonly number[];
  readonly mediaDropPreview: (ProjectMediaDragPayload & {
    readonly timeSeconds: number;
    readonly mode: 'insert' | 'overwrite';
  }) | null;
  readonly onSelectGap: (gap: TimelineGap) => void;
}) {
  return (
    <>
      {mediaDropPreview === null ? null : (
        <div
          className="pointer-events-none absolute inset-y-1 z-30 min-w-2 border-2 border-dashed border-accent-500 bg-accent-100/80"
          style={{
            left: timeToPx(scale, mediaDropPreview.timeSeconds),
            width: Math.max(8, timeToPx(scale, mediaDropPreview.durationSeconds)),
          }}
          aria-label={t`素材落点 ${track.label}`}
        >
          <span className="absolute left-1 top-1 whitespace-nowrap rounded-sm bg-accent-600 px-1 py-0.5 text-xs text-bg">
            {mediaDropPreview.mode === 'insert' ? t`插入` : t`覆盖`} · {mediaDropPreview.kind === 'audio' ? t`音频` : t`视频`} · {formatMillisecondTimecode(mediaDropPreview.durationSeconds)}
          </span>
        </div>
      )}
      {track.track.id === storyTrackId ? (
        <TimelineChangeGhosts
          changes={ghostChanges}
          scale={scale}
          audio={track.kind === 'audio'}
        />
      ) : null}
      {track.track.id === storyTrackId ? null : timelineGaps(track.track.clips).map((gap) => {
        const active = selectedGap?.trackId === track.track.id
          && Math.abs(selectedGap.start - gap.start) <= 1e-6
          && Math.abs(selectedGap.end - gap.end) <= 1e-6;
        return <button
          key={`gap:${gap.start}:${gap.end}`}
          type="button"
          className={cn(
            'absolute inset-y-1 z-10 min-w-1 border border-dashed border-neutral-300 bg-neutral-100/45 text-xs text-neutral-500 outline-none hover:border-accent-400 hover:bg-accent-100/50 focus-visible:ring-2 focus-visible:ring-accent-500',
            active && 'border-accent-600 bg-accent-100 ring-2 ring-inset ring-accent-600',
          )}
          style={{ left: timeToPx(scale, gap.start), width: Math.max(2, timeToPx(scale, gap.duration)) }}
          aria-label={t`间隙 ${track.label} ${formatMillisecondTimecode(gap.start)} 到 ${formatMillisecondTimecode(gap.end)}`}
          aria-pressed={active}
          onPointerDown={(event) => {
            event.preventDefault();
            event.stopPropagation();
          }}
          onClick={(event) => {
            event.preventDefault();
            event.stopPropagation();
            onSelectGap(gap);
          }}
        >{timeToPx(scale, gap.duration) >= 56 ? <Trans>间隙</Trans> : null}</button>;
      })}
      {displaySettings.throughEdits ? throughEditCuts.map((cut) => (
        <span
          key={`through:${cut}`}
          className="pointer-events-none absolute inset-y-1 z-50 w-2 -translate-x-1/2 border-x border-warn bg-warn-surface/75"
          style={{ left: timeToPx(scale, cut) }}
          aria-label={t`Through Edit ${formatMillisecondTimecode(cut)}`}
          role="img"
        />
      )) : null}
    </>
  );
}
