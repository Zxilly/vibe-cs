import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';

import { Button, Slider } from '../../../../design/primitives';
import { formatMillisecondTimecode } from '../../../../design/timeline';
import type { ReplaySlice } from '../../../../domain/map/replayModel';
import type { HighlightCandidate } from '../../../../domain/match';
import { Transport } from '../../../../domain/media/Transport';
import { DEFAULT_PLAYBACK_RATES } from '../../../../domain/media/transportModel';
import type { MatchVideoAction } from '../viewContract';
import { highlightSelection } from './highlightModel';
import { buildMarkedClipSelection } from './replayRangeContext';

export interface ReplayTransportBarProps {
  readonly slice: ReplaySlice | null;
  readonly status: 'loading' | 'empty' | 'ready';
  readonly effectiveTick: number | null;
  readonly totalTicks: number;
  readonly currentTickOffset: number;
  readonly currentSeconds: number;
  readonly durationSeconds: number;
  readonly playing: boolean;
  readonly rate: number;
  readonly loadingReason: string | undefined;
  readonly markDisabledReason: string | undefined;
  readonly createClipDisabledReason: string | undefined;
  readonly clipInTick: number | null;
  readonly clipOutTick: number | null;
  readonly clipInPercent: number | null;
  readonly clipOutPercent: number | null;
  readonly clipInSeconds: number | undefined;
  readonly clipOutSeconds: number | undefined;
  readonly clipRange: { readonly startTick: number; readonly endTick: number } | null;
  readonly round: number | null;
  readonly effectivePlayerId: string | null;
  readonly effectivePlayerName: string | null;
  readonly highlight: HighlightCandidate | null;
  readonly addToVideo: MatchVideoAction;
  readonly onScrubChange: (offset: number) => void;
  readonly onScrubCommit: (offset: number) => void;
  readonly onTogglePlay: () => void;
  readonly onSeekSeconds: (seconds: number) => void;
  readonly onRateChange: (rate: number) => void;
  readonly onSetClipIn: (tick: number | null) => void;
  readonly onSetClipOut: (tick: number | null) => void;
}

export function ReplayTransportBar({
  slice,
  status,
  effectiveTick,
  totalTicks,
  currentTickOffset,
  currentSeconds,
  durationSeconds,
  playing,
  rate,
  loadingReason,
  markDisabledReason,
  createClipDisabledReason,
  clipInTick,
  clipOutTick,
  clipInPercent,
  clipOutPercent,
  clipInSeconds,
  clipOutSeconds,
  clipRange,
  round,
  effectivePlayerId,
  effectivePlayerName,
  highlight,
  addToVideo,
  onScrubChange,
  onScrubCommit,
  onTogglePlay,
  onSeekSeconds,
  onRateChange,
  onSetClipIn,
  onSetClipOut,
}: ReplayTransportBarProps) {
  return (
    <div
      data-replay-transport=""
      className="flex flex-none flex-col gap-1.5 border-t border-divider bg-surface-chrome px-3 py-1.5 lg:px-4"
    >
      <div data-replay-scrubber="" className="relative flex items-center py-0.5">
        {clipInPercent !== null && clipOutPercent !== null ? (
          <span
            aria-hidden="true"
            data-replay-range-band=""
            className="pointer-events-none absolute top-1/2 h-2 -translate-y-1/2 rounded-full bg-accent-200"
            style={{
              left: `${String(Math.min(clipInPercent, clipOutPercent))}%`,
              width: `${String(Math.abs(clipOutPercent - clipInPercent))}%`,
            }}
          />
        ) : null}
        {clipInPercent === null ? null : (
          <span
            aria-hidden="true"
            data-replay-in-mark=""
            className="pointer-events-none absolute top-1/2 z-10 h-3 w-0.5 -translate-y-1/2 bg-accent-700"
            style={{ left: `${String(clipInPercent)}%` }}
          />
        )}
        {clipOutPercent === null ? null : (
          <span
            aria-hidden="true"
            data-replay-out-mark=""
            className="pointer-events-none absolute top-1/2 z-10 h-3 w-0.5 -translate-y-1/2 bg-accent-700"
            style={{ left: `${String(clipOutPercent)}%` }}
          />
        )}
        <Slider
          min={0}
          max={Math.max(1, totalTicks)}
          step={1}
          value={currentTickOffset}
          disabled={status !== 'ready' || totalTicks <= 0}
          aria-label={t`回放进度`}
          valueText={formatMillisecondTimecode(currentSeconds)}
          onChange={onScrubChange}
          onCommit={onScrubCommit}
        />
      </div>
      <div className="flex flex-wrap items-center justify-between gap-x-3 gap-y-1.5">
        <Transport
          className="flex-wrap gap-2"
          currentTime={currentSeconds}
          durationSeconds={durationSeconds}
          playing={playing}
          disabled={status !== 'ready'}
          {...(loadingReason === undefined ? {} : { disabledReason: loadingReason })}
          {...(clipInSeconds === undefined ? {} : { inPoint: clipInSeconds })}
          {...(clipOutSeconds === undefined ? {} : { outPoint: clipOutSeconds })}
          timecode="clock"
          fps={slice?.tickRate ?? 64}
          rate={rate}
          rates={DEFAULT_PLAYBACK_RATES}
          onTogglePlay={onTogglePlay}
          onSeek={onSeekSeconds}
          onRateChange={onRateChange}
        />
        <div
          className="flex min-w-0 flex-wrap items-center gap-1.5"
          data-replay-clip-range=""
          data-replay-tick={effectiveTick ?? ''}
        >
          {clipInTick === null && clipOutTick === null ? null : (
            <span className="whitespace-nowrap font-mono text-xs tabular-nums text-neutral-600">
              <Trans>选段</Trans>{' '}
              {clipInTick === null ? '—' : formatMillisecondTimecode(clipInTick / (slice?.tickRate ?? 64))}
              {' – '}
              {clipOutTick === null ? '—' : formatMillisecondTimecode(clipOutTick / (slice?.tickRate ?? 64))}
            </span>
          )}
          <Button
            size="sm"
            variant="secondary"
            title={t`快捷键 I`}
            disabled={status !== 'ready' || effectiveTick === null}
            {...(markDisabledReason === undefined ? {} : { disabledReason: markDisabledReason })}
            onClick={() => onSetClipIn(effectiveTick === null ? null : Math.round(effectiveTick))}
          >
            <Trans>设入点</Trans>
          </Button>
          <Button
            size="sm"
            variant="secondary"
            title={t`快捷键 O`}
            disabled={status !== 'ready' || effectiveTick === null}
            {...(markDisabledReason === undefined ? {} : { disabledReason: markDisabledReason })}
            onClick={() => onSetClipOut(effectiveTick === null ? null : Math.round(effectiveTick))}
          >
            <Trans>设出点</Trans>
          </Button>
          {clipInTick === null && clipOutTick === null ? null : (
            <Button
              size="sm"
              variant="ghost"
              onClick={() => {
                onSetClipIn(null);
                onSetClipOut(null);
              }}
            >
              <Trans>清除选段</Trans>
            </Button>
          )}
          <Button
            size="sm"
            variant={createClipDisabledReason === undefined ? 'primary' : 'secondary'}
            disabled={createClipDisabledReason !== undefined}
            {...(createClipDisabledReason === undefined ? {} : { disabledReason: createClipDisabledReason })}
            onClick={() => {
              if (clipRange === null || effectivePlayerId === null || slice === null) return;
              addToVideo.onAdd?.(buildMarkedClipSelection({
                round,
                playerId: effectivePlayerId,
                playerName: effectivePlayerName,
                range: clipRange,
                tickRate: slice.tickRate,
              }));
            }}
          >
            <Trans>把选段加入作品</Trans>
          </Button>
          {highlight === null ? null : (
            <Button
              size="sm"
              variant="secondary"
              disabled={addToVideo.disabled}
              {...(addToVideo.disabledReason === undefined ? {} : { disabledReason: addToVideo.disabledReason })}
              onClick={() => addToVideo.onAdd?.(highlightSelection(highlight))}
            >
              <Trans>加入当前高光</Trans>
            </Button>
          )}
        </div>
      </div>
    </div>
  );
}
