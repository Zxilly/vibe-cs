import { createContext, useContext, useMemo, useState, type ReactNode } from 'react';

import { formatMillisecondTimecode } from '../../../../design/timeline';
import type { MatchVideoSelection } from '../viewContract';

export interface ReplayRangeState {
  readonly provided: boolean;
  readonly clipInTick: number | null;
  readonly clipOutTick: number | null;
  readonly setClipInTick: (tick: number | null) => void;
  readonly setClipOutTick: (tick: number | null) => void;
  readonly inspectorOpen: boolean;
  readonly setInspectorOpen: (open: boolean | ((current: boolean) => boolean)) => void;
  readonly clearedPlayer: boolean;
  readonly setClearedPlayer: (cleared: boolean) => void;
}

const NO_REPLAY_RANGE: ReplayRangeState = {
  provided: false,
  clipInTick: null,
  clipOutTick: null,
  setClipInTick: () => undefined,
  setClipOutTick: () => undefined,
  inspectorOpen: true,
  setInspectorOpen: () => undefined,
  clearedPlayer: false,
  setClearedPlayer: () => undefined,
};

const ReplayRangeContext = createContext<ReplayRangeState>(NO_REPLAY_RANGE);

export function ReplayRangeProvider({ children }: { readonly children: ReactNode }) {
  const [clipInTick, setClipInTick] = useState<number | null>(null);
  const [clipOutTick, setClipOutTick] = useState<number | null>(null);
  const [inspectorOpen, setInspectorOpen] = useState(true);
  const [clearedPlayer, setClearedPlayer] = useState(false);
  const value = useMemo<ReplayRangeState>(
    () => ({
      provided: true,
      clipInTick,
      clipOutTick,
      setClipInTick,
      setClipOutTick,
      inspectorOpen,
      setInspectorOpen,
      clearedPlayer,
      setClearedPlayer,
    }),
    [clipInTick, clipOutTick, inspectorOpen, clearedPlayer],
  );
  return <ReplayRangeContext.Provider value={value}>{children}</ReplayRangeContext.Provider>;
}

export function useReplayClipRange(): ReplayRangeState {
  const shared = useContext(ReplayRangeContext);
  const [localIn, setLocalIn] = useState<number | null>(null);
  const [localOut, setLocalOut] = useState<number | null>(null);
  const [localInspectorOpen, setLocalInspectorOpen] = useState(true);
  const [localClearedPlayer, setLocalClearedPlayer] = useState(false);
  return shared.provided
    ? shared
    : {
        provided: false,
        clipInTick: localIn,
        clipOutTick: localOut,
        setClipInTick: setLocalIn,
        setClipOutTick: setLocalOut,
        inspectorOpen: localInspectorOpen,
        setInspectorOpen: setLocalInspectorOpen,
        clearedPlayer: localClearedPlayer,
        setClearedPlayer: setLocalClearedPlayer,
      };
}

export function resolveMarkedClipRange(
  clipInTick: number | null,
  clipOutTick: number | null,
): { readonly startTick: number; readonly endTick: number } | null {
  if (clipInTick === null || clipOutTick === null || clipInTick === clipOutTick) return null;
  return {
    startTick: Math.min(clipInTick, clipOutTick),
    endTick: Math.max(clipInTick, clipOutTick),
  };
}

export function buildMarkedClipSelection({
  round,
  playerId,
  playerName,
  range,
  tickRate,
}: {
  readonly round: number | null;
  readonly playerId: string;
  readonly playerName: string | null;
  readonly range: { readonly startTick: number; readonly endTick: number };
  readonly tickRate: number;
}): MatchVideoSelection {
  return {
    ...(round === null ? {} : { round }),
    playerId,
    label: `${playerName ?? playerId} · ${formatMillisecondTimecode(range.startTick / tickRate)}–${formatMillisecondTimecode(range.endTick / tickRate)}`,
    startTick: range.startTick,
    endTick: range.endTick,
    tickRate,
  };
}
