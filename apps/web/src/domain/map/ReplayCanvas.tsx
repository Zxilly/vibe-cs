/*
 * pages/match/views — the drawing half of 回放与热力图.
 *
 * Presentational: every piece of state is a prop and every action leaves as a
 * callback, so `ReplayView.tsx` owns the playhead, the layer switches and the
 * selection, and this file owns nothing. Split out because the view is already
 * a rail, a transport and a clock; the map is the part worth rendering on its
 * own in a markup test.
 *
 * Three of the four layers are `domain/map`'s — `HeatLayer`, `PathLayer`,
 * `EngagementLayer`. The fourth, 「选手位置」, is drawn here.
 *
 * ── Why 选手位置 is drawn in `pages/` ───────────────────────────────────────
 *
 * Artboard 04 lists it first: 24×24 squares carrying the player's initial, the
 * focused one filled and the rest hollow. `domain/map` has no component for it
 * and this phase may not add one, so it is drawn through `MapCanvas`'s
 * projection callback — the seam that directory documents for exactly this
 * ("Layers arrive as children and receive the projection through a render
 * callback"). It reuses the directory's own selection behaviour
 * (`useRovingSelection`) rather than inventing a second one, so the markers are
 * one tab stop with arrow-key movement like every other layer. Promoting it to
 * `domain/map/PlayerLayer` is a move, not a rewrite, and it is in the report.
 */

import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import type { ReactNode } from 'react';

import { cn } from '../../design/primitives';
import { useGameIcons, type HudIcon } from '../hud/GameIcon';

import {
  EngagementLayer,
  HeatLayer,
  MapCanvas,
  PathLayer,
  useRovingSelection,
  type Engagement,
  type HeatDistribution,
  type MapCanvasStatus,
  type MapCanvasProjection,
  type MapLegendItem,
  type OverviewTransform,
  type PlayerPath,
} from '.';
import type { MapWorldBounds } from './mapProjection';
import { bombPhase, heightLevel, type BombPhase, type PlayerMarker, type ProjectileTrail } from './replayModel';
import type { ReplayFrameRecord, ReplayProjectileRecord } from '../../shared/desktop/dto';

/**
 * A followed window crops the map. What falls outside it is held on the rim, so
 * a teammate or the C4 stays findable and no half-drawn glyph pokes in.
 */
function pinToWindow(projection: MapCanvasProjection, world: { readonly x: number; readonly y: number }, inset: number) {
  const point = projection.toCanvas(world);
  if (projection.focus.size >= 1) return { ...point, pinned: false };
  const x = Math.min(projection.viewport.width - inset, Math.max(inset, point.x));
  const y = Math.min(projection.viewport.height - inset, Math.max(inset, point.y));
  return { x, y, pinned: x !== point.x || y !== point.y };
}

/* ── the player layer ────────────────────────────────────────────────────── */

/** CSS pixels. Marker identity stays readable when the map surface shrinks. */
const MARKER_SIZE = 24;
/** The health bar runs down the inside of the left edge, clear of the caret,
 *  the facing line and a followed window's rim. */
const HEALTH_INSET = 2;
const HEALTH_WIDTH = 3;

function healthTone(health: number): string {
  if (health > 50) return 'fill-ok';
  return health > 20 ? 'fill-warn' : 'fill-fail';
}

export interface PlayerLayerProps {
  readonly projection: MapCanvasProjection;
  readonly markers: readonly PlayerMarker[];
  readonly visible?: boolean | undefined;
  readonly selectedPlayerId?: string | null | undefined;
  readonly onSelectPlayer?: ((playerId: string) => void) | undefined;
}

export function PlayerLayer({
  projection,
  markers,
  visible = true,
  selectedPlayerId,
  onSelectPlayer,
}: PlayerLayerProps) {
  const items = markers.map((marker) => ({ id: marker.playerId }));
  const selection = useRovingSelection(items, {
    selectedId: selectedPlayerId,
    ...(onSelectPlayer ? { onSelect: onSelectPlayer } : {}),
  });

  if (!visible || markers.length === 0) return null;

  const reference = markers.find((marker) => marker.playerId === selectedPlayerId);

  return (
    <g
      data-layer="players"
      data-markers={markers.length}
      {...(selection.interactive ? { role: 'listbox' as const, 'aria-label': t`选手位置` } : {})}
    >
      {markers.map((marker, index) => {
        const focused = marker.playerId === selectedPlayerId || marker.playerId === selection.hoveredId;
        const scale = projection.annotationScale;
        const half = MARKER_SIZE / 2 * scale;
        const point = pinToWindow(projection, marker, half);
        const anchor = projection.toCanvas(marker);
        const facing = projection.toCanvas({ x: marker.x + Math.cos(marker.yaw * Math.PI / 180), y: marker.y + Math.sin(marker.yaw * Math.PI / 180) });
        const facingLength = Math.hypot(facing.x - anchor.x, facing.y - anchor.y);
        const dx = facingLength === 0 ? 0 : (facing.x - anchor.x) / facingLength;
        const dy = facingLength === 0 ? 0 : (facing.y - anchor.y) / facingLength;
        const level = reference === undefined ? null : heightLevel(marker.z, reference.z);
        const health = Math.max(0, Math.min(100, marker.health));
        const healthHeight = (MARKER_SIZE - 2 * HEALTH_INSET) * scale * health / 100;
        /* Under the marker, or over it where the canvas ends first. */
        const healthY = point.y + half + 10 * scale > projection.viewport.height
          ? point.y - half - 3 * scale
          : point.y + half + 10 * scale;
        const status = t`${marker.playerName}，剩余 ${marker.health} 点生命，手持 ${marker.weapon}`;
        /* A caret off the top or bottom right corner: higher or lower than the selected player. */
        const tipY = point.y + (level === 'above' ? -half - 4 * scale : half + 4 * scale);
        const baseY = point.y + (level === 'above' ? -half + 3 * scale : half - 3 * scale);
        return (
          <g
            key={marker.playerId}
            data-player-marker={marker.playerId}
            data-side={marker.side ?? 'unknown'}
            data-selected={marker.playerId === selectedPlayerId}
            data-level={level ?? 'same'}
            data-pinned={point.pinned}
            aria-label={level === null ? status : level === 'above' ? t`${status}，高于所选选手` : t`${status}，低于所选选手`}
            className="focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-accent"
            {...selection.itemProps(marker.playerId, index)}
          >
            {point.pinned ? null : <line aria-hidden="true" data-player-facing="" x1={point.x + dx * (half + 2 * scale)} y1={point.y + dy * (half + 2 * scale)} x2={point.x + dx * (half + 14 * scale)} y2={point.y + dy * (half + 14 * scale)} strokeWidth={2} vectorEffect="non-scaling-stroke" className={marker.team === 'A' ? 'stroke-accent' : 'stroke-team-b'} />}
            <rect
              x={point.x - half}
              y={point.y - half}
              width={MARKER_SIZE * scale}
              height={MARKER_SIZE * scale}
              strokeWidth={1.5}
              vectorEffect="non-scaling-stroke"
              className={focused ? 'fill-accent-800 stroke-accent-800' : marker.team === 'A' ? 'fill-bg stroke-accent' : 'fill-bg stroke-team-b'}
            />
            <text
              x={point.x}
              y={point.y}
              textAnchor="middle"
              dominantBaseline="central"
              fontSize={13 * scale}
              className={focused ? 'fill-bg' : marker.team === 'A' ? 'fill-accent' : 'fill-team-b'}
            >
              {marker.initial}
            </text>
            <rect
              aria-hidden="true"
              data-player-health={health}
              x={point.x - half + HEALTH_INSET * scale}
              y={point.y + half - HEALTH_INSET * scale - healthHeight}
              width={HEALTH_WIDTH * scale}
              height={healthHeight}
              className={healthTone(health)}
            />
            {health === 100 ? null : (
              <text
                aria-hidden="true"
                data-player-health-text=""
                x={point.x - half}
                y={healthY}
                fontSize={10 * scale}
                strokeWidth={3 * scale}
                paintOrder="stroke"
                className="fill-text stroke-bg font-mono tabular-nums"
              >
                {health}
              </text>
            )}
            {level === null ? null : (
              <polygon
                aria-hidden="true"
                data-player-level=""
                points={`${point.x + half},${tipY} ${point.x + half - 5 * scale},${baseY} ${point.x + half + 5 * scale},${baseY}`}
                className="fill-text stroke-bg"
                strokeWidth={1}
                vectorEffect="non-scaling-stroke"
              />
            )}
          </g>
        );
      })}
    </g>
  );
}

/* ── the canvas ──────────────────────────────────────────────────────────── */

export interface ReplayLayerVisibility {
  readonly players: boolean;
  readonly paths: boolean;
  readonly kills: boolean;
  readonly heat: boolean;
  readonly utilities: boolean;
  readonly bomb: boolean;
}

export interface ReplayCanvasProps {
  readonly mapName: string;
  readonly basemap?: ReactNode | undefined;
  readonly overviewTransform?: OverviewTransform | null | undefined;
  readonly label: string;
  readonly status?: MapCanvasStatus | undefined;
  readonly error?: { readonly message: ReactNode; readonly onRetry: () => void } | undefined;
  readonly emptyDescription?: ReactNode | undefined;
  readonly emptyActions?: ReactNode | undefined;
  readonly layers: ReplayLayerVisibility;
  readonly markers: readonly PlayerMarker[];
  readonly projectiles: readonly ReplayProjectileRecord[];
  readonly projectileTrails: readonly ProjectileTrail[];
  /** Replay time of the frame being shown; what the flames flicker by. */
  readonly seconds: number;
  readonly bomb: ReplayFrameRecord['bomb'];
  /** Fill the canvas with this region instead of the whole map. */
  readonly focusBounds?: MapWorldBounds | null | undefined;
  readonly paths: readonly PlayerPath[];
  readonly engagements: readonly Engagement[];
  readonly distribution: HeatDistribution;
  /** 「Kael 在这一回合的位置」 — what the heat numbers count. */
  readonly heatSubject?: string | undefined;
  readonly selectedPlayerId: string | null;
  readonly onSelectPlayer: (playerId: string) => void;
  readonly selectedEngagementId: string | null;
  readonly onSelectEngagement: (engagementId: string) => void;
  readonly selectionSummary?: ReactNode | undefined;
  readonly footnote?: ReactNode | undefined;
  /** Hide the floating legend on compact previews where it would cover markers. */
  readonly showLegend?: boolean | undefined;
  readonly className?: string | undefined;
}

export function ReplayCanvas({
  mapName,
  basemap,
  overviewTransform,
  label,
  status = 'ready',
  error,
  emptyDescription,
  emptyActions,
  layers,
  markers,
  projectiles,
  projectileTrails,
  seconds,
  bomb,
  focusBounds,
  paths,
  engagements,
  distribution,
  heatSubject,
  selectedPlayerId,
  onSelectPlayer,
  selectedEngagementId,
  onSelectEngagement,
  selectionSummary,
  footnote,
  showLegend = true,
  className,
}: ReplayCanvasProps) {
  /* Only the layers that are switched on get a legend row: a key for something
     that is not on screen is a key for nothing. */
  const legend: MapLegendItem[] = [];
  if (layers.players) {
    legend.push({ id: 'players', label: <Trans>选手位置</Trans>, glyph: 'outline', tone: 'team-b' });
  }
  if (layers.paths) {
    legend.push({ id: 'paths', label: <Trans>移动路线</Trans>, glyph: 'line', tone: 'accent' });
  }
  if (layers.kills) {
    legend.push({ id: 'kills', label: <Trans>交战方向</Trans>, glyph: 'dashed', tone: 'fail' });
  }
  if (layers.heat) {
    legend.push({ id: 'heat', label: <Trans>热力叠加</Trans>, glyph: 'swatch', tone: 'accent' });
  }
  if (layers.utilities) legend.push({ id: 'utilities', label: <Trans>投掷物与范围示意</Trans>, glyph: 'dashed', tone: 'accent' });
  const shownBomb = layers.bomb ? bomb : null;
  if (shownBomb !== null) {
    const phase = bombPhase(shownBomb.state);
    legend.push({ id: 'bomb', label: bombLabel(phase), glyph: 'swatch', tone: BOMB_TONE[phase] });
  }

  return (
    <MapCanvas
      fitToHeight
      mapName={mapName}
      basemap={basemap}
      overviewTransform={overviewTransform}
      focusBounds={focusBounds}
      label={label}
      status={status}
      className={className}
      {...(error === undefined
        ? {}
        : {
            error: {
              message: error.message,
              action: { label: <Trans>重新读取回放</Trans>, onAction: error.onRetry },
            },
          })}
      {...(emptyDescription === undefined ? {} : { emptyDescription })}
      {...(emptyActions === undefined ? {} : { emptyActions })}
      {...(selectionSummary === undefined ? {} : { selectionSummary })}
      {...(footnote === undefined ? {} : { footnote })}
      legend={showLegend ? legend : undefined}
    >
      {(projection: MapCanvasProjection) => (
        <>
          {/* Heat first: it is a field, and the objects on top of it have to
              stay readable. `HeatLayer` renders nothing when hidden. */}
          <HeatLayer
            projection={projection}
            distribution={distribution}
            visible={layers.heat}
            {...(heatSubject === undefined ? {} : { subject: heatSubject })}
          />
          <PathLayer
            projection={projection}
            paths={paths}
            visible={layers.paths}
            selectedPlayerId={selectedPlayerId}
            onSelectPlayer={onSelectPlayer}
          />
          <EngagementLayer
            projection={projection}
            engagements={engagements}
            visible={layers.kills}
            selectedEngagementId={selectedEngagementId}
            onSelectEngagement={onSelectEngagement}
          />
          {layers.utilities ? <ReplayUtilityLayer projection={projection} projectiles={projectiles} trails={projectileTrails} seconds={seconds} /> : null}
          {shownBomb === null ? null : <ReplayBombMarker projection={projection} bomb={shownBomb} />}
          <PlayerLayer
            projection={projection}
            markers={markers}
            visible={layers.players}
            selectedPlayerId={selectedPlayerId}
            onSelectPlayer={onSelectPlayer}
          />
        </>
      )}
    </MapCanvas>
  );
}

const BOMB_TONE = { planted: 'fail', defused: 'ok', exploded: 'muted' } as const;
const BOMB_FILL: Record<BombPhase, string> = { planted: 'fill-fail', defused: 'fill-ok', exploded: 'fill-neutral-400' };

function bombLabel(phase: BombPhase): string {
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

/**
 * Flames over the area an inferno is recorded to cover. The demo gives a centre
 * and a radius, not where each flame stands, so their places are invented. They
 * move by replay time, so a paused frame holds still.
 */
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

function ReplayUtilityLayer({ projection, projectiles, trails, seconds }: {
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
