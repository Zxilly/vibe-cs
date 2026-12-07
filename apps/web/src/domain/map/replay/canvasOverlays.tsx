import { t } from '@lingui/core/macro';

import { cn } from '../../../design/primitives';
import { useGameIcons, type HudIcon } from '../../hud/GameIcon';
import type { MapCanvasProjection } from '..';
import { bombPhase, type BombPhase, type ProjectileTrail } from '../replayModel';
import type { ReplayFrameRecord, ReplayProjectileRecord } from '../../../shared/desktop/dto';

/**
 * A followed window crops the map. What falls outside it is held on the rim, so
 * a teammate or the C4 stays findable and no half-drawn glyph pokes in.
 */
export function pinToWindow(
  projection: MapCanvasProjection,
  world: { readonly x: number; readonly y: number },
  inset: number,
) {
  const point = projection.toCanvas(world);
  if (projection.focus.size >= 1) return { ...point, pinned: false };
  const x = Math.min(projection.viewport.width - inset, Math.max(inset, point.x));
  const y = Math.min(projection.viewport.height - inset, Math.max(inset, point.y));
  return { x, y, pinned: x !== point.x || y !== point.y };
}

export const BOMB_TONE = { planted: 'fail', defused: 'ok', exploded: 'muted' } as const;
const BOMB_FILL: Record<BombPhase, string> = {
  planted: 'fill-fail',
  defused: 'fill-ok',
  exploded: 'fill-neutral-400',
};

export function bombLabel(phase: BombPhase): string {
  if (phase === 'defused') return t`C4 已拆除`;
  if (phase === 'exploded') return t`C4 已爆炸`;
  return t`C4 已安放`;
}

/** A diamond, so the device is never mistaken for one of the square players. */
export function ReplayBombMarker({ projection, bomb }: {
  readonly projection: MapCanvasProjection;
  readonly bomb: NonNullable<ReplayFrameRecord['bomb']>;
}) {
  const scale = projection.annotationScale;
  const half = 14 * scale;
  const point = pinToWindow(projection, { x: bomb.position[0], y: bomb.position[1] }, half);
  const phase = bombPhase(bomb.state);
  return (
    <g role="img" aria-label={bombLabel(phase)} data-layer="bomb" data-bomb-phase={phase} pointerEvents="none">
      <title>{bombLabel(phase)}</title>
      <polygon
        points={`${point.x},${point.y - half} ${point.x + half},${point.y} ${point.x},${point.y + half} ${point.x - half},${point.y}`}
        className={`${BOMB_FILL[phase]} stroke-bg`}
        strokeWidth={1.5}
        vectorEffect="non-scaling-stroke"
      />
      <text x={point.x} y={point.y} textAnchor="middle" dominantBaseline="central" fontSize={11 * scale} className="fill-bg">C4</text>
    </g>
  );
}

/** The game's icon for each recorded utility kind. */
const UTILITY_ICONS: Readonly<Record<string, string>> = {
  smoke: 'equipment/smokegrenade',
  flash: 'equipment/flashbang',
  he: 'equipment/hegrenade',
  inferno: 'equipment/molotov',
  molotov: 'equipment/molotov',
  incendiary: 'equipment/incgrenade',
  decoy: 'equipment/decoy',
};

/** A dark disc holding the icon, white as the game draws it. */
function UtilityBadge({ x, y, size, icon, fire }: {
  readonly x: number;
  readonly y: number;
  readonly size: number;
  readonly icon: HudIcon;
  readonly fire: boolean;
}) {
  const height = size * 1.4;
  const width = Math.min(size * 1.7, height * icon.ratio);
  return (
    <>
      <circle cx={x} cy={y} r={size} strokeWidth={1.5} vectorEffect="non-scaling-stroke" className={cn('fill-media', fire ? 'stroke-warn' : 'stroke-accent')} />
      <image data-utility-icon="" href={icon.url} x={x - width / 2} y={y - height / 2} width={width} height={height} />
    </>
  );
}

const FLAMES = 11;
/** The angle that spreads points over a disc without lining them up. */
const GOLDEN_ANGLE = 2.399963;

function ReplayFire({ x, y, radius, seconds, seed }: {
  readonly x: number;
  readonly y: number;
  readonly radius: number;
  readonly seconds: number;
  readonly seed: number;
}) {
  return (
    <g data-fire="">
      {Array.from({ length: FLAMES }, (_, index) => {
        const reach = radius * 0.8 * Math.sqrt((index + 0.5) / FLAMES);
        const angle = index * GOLDEN_ANGLE + seed;
        const phase = (seed + index * 0.618) % 1;
        const flicker = 0.72 + 0.28 * Math.sin(2 * Math.PI * (seconds * (1.4 + (index % 3) * 0.6) + phase));
        const fx = x + reach * Math.cos(angle);
        const fy = y + reach * Math.sin(angle);
        const tall = radius * 0.48 * flicker;
        const tip = fx + tall * 0.18 * Math.sin(2 * Math.PI * (seconds * 0.9 + phase));
        return (
          <path
            key={index}
            d={`M${tip} ${fy - tall}C${fx + tall * 0.6} ${fy - tall * 0.3} ${fx + tall * 0.5} ${fy + tall * 0.45} ${fx} ${fy + tall * 0.45}C${fx - tall * 0.5} ${fy + tall * 0.45} ${fx - tall * 0.6} ${fy - tall * 0.3} ${tip} ${fy - tall}Z`}
            className={index % 3 === 0 ? 'fill-fail' : 'fill-warn'}
            fillOpacity={0.45 + 0.4 * flicker}
          />
        );
      })}
    </g>
  );
}

/** A number that differs between two fires and never changes for one. */
function seedOf(id: string): number {
  let sum = 0;
  for (const character of id) sum = (sum * 31 + character.charCodeAt(0)) % 1_000;
  return sum / 1_000 * 2 * Math.PI;
}

export function ReplayUtilityLayer({ projection, projectiles, trails, seconds }: {
  readonly projection: MapCanvasProjection;
  readonly projectiles: readonly ReplayProjectileRecord[];
  readonly trails: readonly ProjectileTrail[];
  readonly seconds: number;
}) {
  const icons = useGameIcons();
  const scale = projection.annotationScale;
  return (
    <g role="group" data-layer="utilities" aria-label={t`投掷物与范围示意`} pointerEvents="none">
      {trails.map((trail) => {
        const current = projectiles.find((projectile) => projectile.id === trail.id);
        const points = current === undefined ? trail.points : [...trail.points, { x: current.position[0], y: current.position[1] }];
        return <polyline key={trail.id} data-projectile-trail={trail.id} points={points.map((point) => { const pixel = projection.toCanvas(point); return `${pixel.x},${pixel.y}`; }).join(' ')} fill="none" strokeWidth={2} strokeDasharray="4 3" className="stroke-accent opacity-70" />;
      })}
      {projectiles.filter((projectile) => projectile.active).map((projectile) => {
        const point = projection.toCanvas({ x: projectile.position[0], y: projectile.position[1] });
        const edge = projection.toCanvas({ x: projectile.position[0] + (projectile.radius ?? 0), y: projectile.position[1] });
        const radius = Math.hypot(edge.x - point.x, edge.y - point.y);
        const kind = projectile.kind.replace(/_event$/u, '');
        const fire = projectile.phase === 'effect' && (kind === 'inferno' || kind === 'molotov' || kind === 'incendiary');
        const area = projectile.phase === 'effect' && radius > 0;
        const icon = icons.get(UTILITY_ICONS[kind] ?? '');
        return (
          <g key={projectile.id} data-projectile={projectile.id} data-projectile-phase={projectile.phase}>
            <title>{projectile.kind}</title>
            {area ? <circle cx={point.x} cy={point.y} r={radius} strokeWidth={1} className={fire ? 'fill-warn/20 stroke-warn/60' : 'fill-neutral-400/20 stroke-neutral-500/60'} /> : null}
            {area && fire ? <ReplayFire x={point.x} y={point.y} radius={radius} seconds={seconds} seed={seedOf(projectile.id)} /> : null}
            {area && fire ? null : icon === undefined
              ? <circle cx={point.x} cy={point.y} r={projectile.phase === 'flying' ? 4 : 3} className={fire ? 'fill-warn' : 'fill-accent'} />
              : <UtilityBadge x={point.x} y={point.y} size={(projectile.phase === 'flying' ? 10 : 9) * scale} icon={icon} fire={fire} />}
          </g>
        );
      })}
    </g>
  );
}
