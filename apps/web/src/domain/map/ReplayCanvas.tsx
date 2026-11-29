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
  type MapProjection,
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
      legend={legend}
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
          {layers.utilities ? <ReplayUtilityLayer projection={projection} projectiles={projectiles} trails={projectileTrails} /> : null}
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

function ReplayUtilityLayer({ projection, projectiles, trails }: {
  readonly projection: MapProjection;
  readonly projectiles: readonly ReplayProjectileRecord[];
  readonly trails: readonly ProjectileTrail[];
}) {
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
        const fire = projectile.kind.startsWith('inferno');
        return (
          <g key={projectile.id} data-projectile={projectile.id} data-projectile-phase={projectile.phase}>
            <title>{projectile.kind}</title>
            {projectile.phase === 'effect' && radius > 0 ? <circle cx={point.x} cy={point.y} r={radius} strokeWidth={1} className={fire ? 'fill-warn/20 stroke-warn/60' : 'fill-neutral-400/20 stroke-neutral-500/60'} /> : null}
            <circle cx={point.x} cy={point.y} r={projectile.phase === 'flying' ? 4 : 3} className={fire ? 'fill-warn' : 'fill-accent'} />
          </g>
        );
      })}
    </g>
  );
}
