import type { ReplayProjectileRecord } from '../../shared/desktop/dto';
import { frameIndexAtTick } from '../map/replayModel';
import type { SmokeVoxelRuns } from './smokeGrid';

type Track = NonNullable<ReplayProjectileRecord['smoke_field']>;
type Keyframe = Track[number];
type Run = [start: number, length: number, value: number];

export interface SmokeFieldFrame {
  readonly core: SmokeVoxelRuns;
  readonly expanded: SmokeVoxelRuns;
}

export interface SmokeFieldSample {
  readonly previous: SmokeFieldFrame;
  readonly current: SmokeFieldFrame;
  readonly blend: number;
  readonly serverSeconds: number;
}

const SMOKE_FIELD_CONFIG = {
  cache: {
    maxFrames: 64,
    maxRuns: 96_000,
  },
  wire: {
    cellIndexMask: 0x7fff,
    headerBytes: 4,
    byteShift: 8,
  },
  journalHz: 10,
  /** The recorded byte covers 50 solver density units; light-path extinction saturates at 8. */
  solverDensityUnits: 50,
  fullExtinctionDensity: 8,
} as const;

const EMPTY: SmokeFieldFrame = { core: [], expanded: [] };
const EMPTY_SAMPLE: SmokeFieldSample = { previous: EMPTY, current: EMPTY, blend: 0, serverSeconds: 0 };
const decoded = new Map<Keyframe, SmokeFieldFrame>();
let cachedRuns = 0;

function append(runs: Run[], index: number, value: number): void {
  const tail = runs.at(-1);
  if (tail && tail[2] === value && tail[0] + tail[1] === index) tail[1]++;
  else runs.push([index, 1, value]);
}

function runCount(frame: SmokeFieldFrame): number {
  return frame.core.length + (frame.expanded === frame.core ? 0 : frame.expanded.length);
}

/** The wire reader validates spans. Both consumers share this bounded sparse decode. */
function decode(frame: Keyframe): SmokeFieldFrame {
  const found = decoded.get(frame);
  if (found) return found;
  const core: Run[] = [], expanded: Run[] = [];
  const bytes = frame.cells;
  let hasEdge = false;
  const { cellIndexMask, headerBytes, byteShift } = SMOKE_FIELD_CONFIG.wire;
  for (let i = 0; i < bytes.length;) {
    const taggedStart = bytes[i]! | bytes[i + 1]! << byteShift;
    const count = bytes[i + 2]! | bytes[i + 3]! << byteShift;
    const start = taggedStart & cellIndexMask, edge = taggedStart !== start;
    i += headerBytes;
    hasEdge ||= edge;
    for (let offset = 0; offset < count; offset++) {
      const index = start + offset, value = bytes[i++]!;
      append(expanded, index, value);
      if (!edge) append(core, index, value);
    }
  }
  const result = { core, expanded: hasEdge ? expanded : core };
  const cost = runCount(result);
  while (decoded.size >= SMOKE_FIELD_CONFIG.cache.maxFrames || cachedRuns + cost > SMOKE_FIELD_CONFIG.cache.maxRuns) {
    const [key, oldest] = decoded.entries().next().value!;
    decoded.delete(key);
    cachedRuns -= runCount(oldest);
  }
  decoded.set(frame, result);
  cachedRuns += cost;
  return result;
}

/** Journal endpoints advance at 10 Hz. Ticks identify the observed transition. */
export function sampleSmokeField(track: Track, tick: number, tickRate: number): SmokeFieldSample {
  const index = frameIndexAtTick(track, tick);
  if (index < 0) return EMPTY_SAMPLE;
  const key = track[index]!;
  const current = decode(key);
  const blend = Math.min(1, (tick - key.tick) * SMOKE_FIELD_CONFIG.journalHz / tickRate);
  const previous = index === 0 ? EMPTY : decode(track[index - 1]!);
  return { previous, current, blend, serverSeconds: (key.server_tick + (tick - key.tick)) / tickRate };
}

export const SMOKE_OPTICAL_GAIN = SMOKE_FIELD_CONFIG.solverDensityUnits / SMOKE_FIELD_CONFIG.fullExtinctionDensity;

export function opticalSmokeDensity(core: number): number {
  return Math.min(1, core * SMOKE_OPTICAL_GAIN);
}
