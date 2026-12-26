/*
 * Presentational 2D replay canvas: composes HeatLayer, PathLayer,
 * EngagementLayer, PlayerLayer, ReplayUtilityLayer, and ReplayBombMarker.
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
  type OverviewTransform,
  type PlayerPath,
} from '.';
import type { MapWorldBounds } from './mapProjection';
import { bombPhase, heightLevel, type PlayerMarker, type ProjectileTrail } from './replayModel';
import { sidePaint } from './replay/sidePaint';
import {
  BOMB_TONE,
  ReplayBombMarker,
  ReplayUtilityLayer,
  bombLabel,
  pinToWindow,
} from './replay/canvasOverlays';
import type { ReplayFrameRecord, ReplayProjectileRecord } from '../../shared/desktop/dto';

export { ReplayBombMarker } from './replay/canvasOverlays';

/* ── the player layer ────────────────────────────────────────────────────── */

/** CSS pixels. Marker identity stays readable when the map surface shrinks. */
const MARKER_SIZE = 24;
/** The health bar sits just to the left of the selection ring. */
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
        const selected = marker.playerId === selectedPlayerId;
        const focused = selected || marker.playerId === selection.hoveredId;
        const paint = sidePaint(marker.side);
        const scale = projection.annotationScale;
        const half = MARKER_SIZE / 2 * scale;
        const point = pinToWindow(projection, marker, half + (selected ? 4 * scale : 0));
        const anchor = projection.toCanvas(marker);
        const facing = projection.toCanvas({ x: marker.x + Math.cos(marker.yaw * Math.PI / 180), y: marker.y + Math.sin(marker.yaw * Math.PI / 180) });
        const facingLength = Math.hypot(facing.x - anchor.x, facing.y - anchor.y);
        const dx = facingLength === 0 ? 0 : (facing.x - anchor.x) / facingLength;
        const dy = facingLength === 0 ? 0 : (facing.y - anchor.y) / facingLength;
        const level = reference === undefined ? null : heightLevel(marker.z, reference.z);
        const health = Math.max(0, Math.min(100, marker.health));
        const healthHeight = (MARKER_SIZE - 2 * HEALTH_INSET) * scale * health / 100;
        const healthX = point.x - half - (selected ? 9 : 6) * scale;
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
            data-selected={selected}
            data-level={level ?? 'same'}
            data-pinned={point.pinned}
            aria-label={level === null ? status : level === 'above' ? t`${status}，高于所选选手` : t`${status}，低于所选选手`}
            className="focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-accent"
            {...selection.itemProps(marker.playerId, index)}
          >
            {point.pinned ? null : (
              <line
                aria-hidden="true"
                data-player-facing=""
                x1={point.x + dx * half} y1={point.y + dy * half}
                x2={point.x + dx * (half + (focused ? 36 : 14) * scale)}
                y2={point.y + dy * (half + (focused ? 36 : 14) * scale)}
                strokeWidth={2} strokeLinecap="round" vectorEffect="non-scaling-stroke"
                className={paint.stroke}
              />
            )}
            {selected && (
              <circle
                aria-hidden="true"
                data-player-ring=""
                cx={point.x} cy={point.y} r={half + 3 * scale}
                fill="none" className="stroke-text" strokeWidth={1.5}
                vectorEffect="non-scaling-stroke"
              />
            )}
            <rect
              x={point.x - half}
              y={point.y - half}
              width={MARKER_SIZE * scale}
              height={MARKER_SIZE * scale}
              rx={half}
              strokeWidth={1.5}
              vectorEffect="non-scaling-stroke"
              className={`${focused ? paint.fill : 'fill-bg'} ${paint.stroke}`}
            />
            <text
              x={point.x}
              y={point.y}
              textAnchor="middle"
              dominantBaseline="central"
              fontSize={13 * scale}
              className={focused ? 'fill-bg font-bold' : paint.fill}
            >
              {marker.initial}
            </text>
            <rect
              aria-hidden="true"
              data-player-health={health}
              x={healthX < 0 ? point.x + half + (selected ? 6 : 3) * scale : healthX}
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
  const legend: MapLegendItem[] = [];
  const focus = markers.find((marker) => marker.playerId === selectedPlayerId);
  if (layers.players && showLegend) {
    if (markers.length > 0 && markers.every((marker) => marker.side !== undefined)) {
      for (const side of ['CT', 'T'] as const) {
        const count = markers.filter((marker) => marker.side === side).length;
        legend.push({
          id: side, glyph: 'dot', tone: sidePaint(side).tone,
          label: <span role="img" aria-label={t`${side} 存活 ${count} 人`} className="font-mono font-medium tabular-nums">{side} {count}</span>,
        });
      }
    } else {
      legend.push({ id: 'players', label: <Trans>选手位置</Trans>, glyph: 'outline', tone: 'muted' });
    }
    if (focus) {
      legend.push({
        id: 'selected', glyph: 'ring', tone: sidePaint(focus.side).tone,
        label: <span className="max-w-32 truncate font-medium text-text">{focus.playerName}</span>,
      });
    }
  }
  if (layers.paths) {
    const track = paths.find((path) => path.playerId === selectedPlayerId);
    legend.push({ id: 'paths', label: <Trans>移动路线</Trans>, glyph: 'line', tone: sidePaint(track?.side).tone });
  }
  if (layers.kills) {
    legend.push({ id: 'kills', label: <Trans>交战方向</Trans>, glyph: 'dashed', tone: 'fail' });
  }
  if (layers.heat) {
    legend.push({ id: 'heat', label: <Trans>热力叠加</Trans>, glyph: 'swatch', tone: 'accent' });
  }
  if (layers.utilities && projectiles.some((item) => item.active)) {
    legend.push({ id: 'utilities', label: <Trans>道具</Trans>, glyph: 'dashed', tone: 'accent' });
  }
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
