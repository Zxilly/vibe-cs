import { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react';

import { clampTick, type ReplaySlice } from '../../../../domain/map/replayModel';
import type { MatchViewProps } from '../viewContract';
import { usePlaybackClock } from './usePlaybackClock';

/**
 * One address write a second while playing.
 *
 * The lower bound is what a person notices: a link copied mid-playback is
 * within one second of what they are looking at, which is under the length of
 * the shortest thing anyone clips. The upper bound is the router: each write is
 * a full workspace re-render, and at the 15 Hz step rate anything under ~500 ms
 * would put the address on the critical path of the animation.
 */
export const TICK_URL_THROTTLE_MS = 1_000;

export interface UseReplayPlayheadOptions {
  readonly demoId: string;
  readonly round: number | null;
  readonly contextTick: number | null;
  readonly slice: ReplaySlice | null;
  readonly updateContext: MatchViewProps['updateContext'];
  readonly onResetRound: () => void;
}

export function useReplayPlayhead({
  demoId,
  round,
  contextTick,
  slice,
  updateContext,
  onResetRound,
}: UseReplayPlayheadOptions) {
  const [playing, setPlaying] = useState(false);
  const [seekRevision, setSeekRevision] = useState(0);
  const [rate, setRate] = useState(1);
  const [playhead, setPlayhead] = useState<number | null>(null);

  /* What this view last wrote into `?tick=`. Anything else arriving there came
     from somewhere the local playhead has to yield to. */
  const written = useRef<number | null>(null);
  const wroteAt = useRef(0);

  const effectiveTick = slice === null ? null : clampTick(playhead ?? contextTick ?? slice.startTick, slice);
  const liveTick = useRef<number | null>(effectiveTick);
  const readLiveTick = useCallback(() => liveTick.current ?? 0, []);

  // Reset only for a changed data slice or an explicit seek. The 30 Hz React
  // publication must not overwrite a newer animation-frame sample of this clock.
  // oxlint-disable-next-line react-hooks/exhaustive-deps -- resets only for a changed slice, as the comment above says
  useLayoutEffect(() => { liveTick.current = effectiveTick; }, [slice]);

  /* A `?tick=` this view did not write wins over the local playhead — that is
     「定位」 from the panel, a deep link, or the Agent. */
  useEffect(() => {
    if (contextTick !== null && contextTick !== written.current) {
      liveTick.current = slice === null ? contextTick : clampTick(contextTick, slice);
      setSeekRevision((revision) => revision + 1);
      setPlayhead(contextTick);
    }
  // oxlint-disable-next-line react-hooks/exhaustive-deps -- only a changed `?tick=` seeks, as the comment above says
  }, [contextTick]);

  /* A different round is a different slice; the playhead from the old one is
     meaningless in it. The shell already dropped `?tick=` (workspaceContext), so
     this only has to drop the local copy. */
  useEffect(() => {
    // oxlint-disable-next-line react/set-state-in-effect -- drops the old round's playhead and stops playback for a new round
    setPlayhead(null);
    liveTick.current = contextTick ?? slice?.startTick ?? null;
    setPlaying(false);
    onResetRound();
    written.current = null;
  // oxlint-disable-next-line react-hooks/exhaustive-deps -- only a different round or Demo resets, as the comment above says
  }, [round, demoId]);

  const publishTick = (tick: number, immediate: boolean) => {
    const now = Date.now();
    if (!immediate && now - wroteAt.current < TICK_URL_THROTTLE_MS) return;
    wroteAt.current = now;
    written.current = Math.round(tick);
    updateContext({ tick: Math.round(tick) }, { replace: true });
  };

  const seekTo = (tick: number) => {
    if (slice === null) return;
    const next = clampTick(tick, slice);
    liveTick.current = next;
    setSeekRevision((revision) => revision + 1);
    setPlayhead(next);
    publishTick(next, true);
  };

  const jumpToTick = (tick: number) => {
    setPlayhead(tick);
    liveTick.current = tick;
    written.current = tick;
    wroteAt.current = Date.now();
  };

  usePlaybackClock({
    playing: playing && slice !== null,
    onFrame: (elapsedSeconds) => {
      if (slice !== null && liveTick.current !== null) {
        liveTick.current = clampTick(liveTick.current + elapsedSeconds * rate * slice.tickRate, slice);
      }
    },
    onAdvance: () => {
      if (slice === null || effectiveTick === null) return;
      const next = liveTick.current ?? effectiveTick;
      if (next >= slice.endTick) {
        setPlayhead(slice.endTick);
        setPlaying(false);
        publishTick(slice.endTick, true);
        return;
      }
      setPlayhead(next);
      publishTick(next, false);
    },
  });

  const scrubChange = (offset: number) => {
    setPlaying(false);
    if (slice !== null) {
      const next = clampTick(slice.startTick + offset, slice);
      liveTick.current = next;
      setSeekRevision((revision) => revision + 1);
      setPlayhead(next);
    }
  };

  const scrubCommit = (offset: number) => {
    if (slice !== null) seekTo(slice.startTick + offset);
  };

  const togglePlay = () => {
    if (playing && liveTick.current !== null) {
      setPlayhead(liveTick.current);
      publishTick(liveTick.current, true);
    } else if (!playing && slice !== null && (liveTick.current ?? effectiveTick ?? slice.startTick) >= slice.endTick) {
      liveTick.current = slice.startTick;
      setSeekRevision((revision) => revision + 1);
      setPlayhead(slice.startTick);
      publishTick(slice.startTick, true);
    }
    setPlaying((current) => !current);
  };

  const seekSeconds = (seconds: number) => {
    setPlaying(false);
    if (slice !== null) seekTo(slice.startTick + Math.round(seconds * slice.tickRate));
  };

  return {
    playing,
    seekRevision,
    rate,
    setRate,
    effectiveTick,
    readLiveTick,
    jumpToTick,
    scrubChange,
    scrubCommit,
    togglePlay,
    seekSeconds,
  };
}
