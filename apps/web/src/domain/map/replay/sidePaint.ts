import type { MapSide } from '../types';

/** Side belongs to the current round. Never infer CT/T from roster order. */
export function sidePaint(side: MapSide | undefined) {
  if (side === 'CT') return { tone: 'accent', stroke: 'stroke-accent-800', fill: 'fill-accent-800' } as const;
  if (side === 'T') return { tone: 'team-b', stroke: 'stroke-team-b', fill: 'fill-team-b' } as const;
  return { tone: 'muted', stroke: 'stroke-neutral-600', fill: 'fill-neutral-600' } as const;
}
