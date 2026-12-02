import type { ReplayProjectileRecord } from '../../shared/desktop/dto';

/** Encode one compact test field. A tagged start marks expanded-only density. */
export function fixedSmoke(runs: readonly (readonly [number, number, number])[], tick = 0): NonNullable<ReplayProjectileRecord['smoke_field']> {
  const cells: number[] = [];
  for (const [start, count, density] of runs) {
    cells.push(start & 255, start >>> 8, count & 255, count >>> 8);
    for (let i = 0; i < count; i++) cells.push(density);
  }
  return [{ tick, server_tick: tick, cells: Uint8Array.from(cells) }];
}
