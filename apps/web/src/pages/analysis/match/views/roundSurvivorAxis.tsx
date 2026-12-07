import { Trans } from '@lingui/react/macro';
import type { ReactNode } from 'react';

import { formatTickClock } from '../../../../domain/match';
import {
  curvePolylines,
  survivorCurve,
  type RoundDetail,
  type RoundMoment,
} from './roundDetail';

export function MomentLabel({ moment }: { readonly moment: RoundMoment }) {
  if (moment.kind === 'bomb_plant') return <Trans>下包</Trans>;
  if (moment.kind === 'bomb_defuse') return <Trans>拆包</Trans>;
  if (moment.kind === 'bomb_explode') return <Trans>炸弹引爆</Trans>;
  return <Trans>击杀</Trans>;
}

export interface SurvivorAxisProps {
  readonly detail: RoundDetail;
  readonly tickRate: number;
  readonly teamAName: ReactNode;
  readonly teamBName: ReactNode;
}

/**
 * 「人数与事件轴 · 每一次变化都来自一条死亡或目标事件」.
 *
 * The lines are a `viewBox="0 0 1 1"` unit box stretched by `preserveAspect
 * Ratio="none"`, with `vector-effect="non-scaling-stroke"` so the stroke stays
 * one hairline instead of being scaled into a wedge. The arithmetic that puts a
 * point anywhere is `survivorCurve` / `curvePolylines`, which are pure and
 * pinned in the node project — including the zero-length round that would
 * otherwise divide by zero here.
 *
 * The chart is `aria-hidden`: it restates the event table underneath it, and a
 * screen reader reading a polyline's point list learns nothing. The table is the
 * accessible form, and the counts are in every row of it.
 *
 * The box is padded on the inside (`py-2`, on the `<svg>` itself, so the unit
 * viewBox maps onto the content box): a full roster sits at y = 0, and without
 * the inset the 5v5 opening of every round — the whole of a round with no
 * kills — lay exactly on the top border and could not be told from an empty
 * box. A round with nothing on its axis says so in words instead.
 */
export function SurvivorAxis({ detail, tickRate, teamAName, teamBName }: SurvivorAxisProps) {
  const points = survivorCurve(detail);
  const lines = curvePolylines(detail, points);
  const span = Math.max(1, detail.endTick - detail.startTick);

  return (
    <div data-match-survivor-axis="" className="flex flex-col gap-2 px-3.5 py-3">
      <div className="relative">
        <svg
          viewBox="0 0 1 1"
          preserveAspectRatio="none"
          aria-hidden="true"
          className="h-24 w-full border border-divider py-2"
        >
          <polyline
            points={lines.a}
            fill="none"
            stroke="var(--color-accent)"
            strokeWidth={2}
            vectorEffect="non-scaling-stroke"
          />
          {/* Dashed, not merely a second hue — §6.2. */}
          <polyline
            points={lines.b}
            fill="none"
            stroke="var(--color-team-b)"
            strokeWidth={2}
            strokeDasharray="5 4"
            vectorEffect="non-scaling-stroke"
          />
        </svg>
        {detail.objectives.map((moment) => (
          <span
            key={moment.id}
            data-match-objective-marker={moment.kind}
            className="pointer-events-none absolute top-0 h-full border-l border-dashed border-neutral-500"
            style={{ left: `${(moment.offsetTick / span) * 100}%` }}
          />
        ))}
        {detail.moments.length === 0 ? (
          <p
            data-match-survivor-axis-empty=""
            className="pointer-events-none absolute inset-0 flex items-center justify-center font-mono text-xs tabular-nums text-neutral-600"
          >
            {`${detail.rosterA} v ${detail.rosterB}`}
          </p>
        ) : null}
      </div>

      <div className="flex flex-wrap items-center gap-x-5 gap-y-1.5 text-xs text-neutral-700">
        <span className="flex items-center gap-1.5">
          <span aria-hidden="true" className="h-0.5 w-5 flex-none bg-accent" />
          <Trans>{teamAName} 存活</Trans>
        </span>
        <span className="flex items-center gap-1.5">
          {/* The legend swatch is dashed the way the line is, so the legend
              teaches the shape and not only the hue. */}
          <span
            aria-hidden="true"
            className="h-0 w-5 flex-none border-t-2 border-dashed border-team-b"
          />
          <Trans>{teamBName} 存活</Trans>
        </span>
        {detail.objectives.map((moment) => (
          <span key={moment.id} className="flex items-center gap-1.5 font-mono">
            <MomentLabel moment={moment} />
            {formatTickClock(moment.offsetTick, tickRate)}
          </span>
        ))}
        {detail.unattributedKills > 0 ? (
          <span data-match-unattributed="" className="text-warn-text">
            <Trans>{detail.unattributedKills} 条击杀没能归属到队伍，曲线未计入</Trans>
          </span>
        ) : null}
      </div>
    </div>
  );
}
