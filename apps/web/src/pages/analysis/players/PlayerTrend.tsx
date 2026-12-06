/* Plot available values from recent matches in chronological order.
 * Missing values are omitted; the caption states the measured sample size. */

import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import type { ReactNode } from 'react';
import { Link } from 'react-router-dom';

import { Empty, Skeleton } from '../../../design/data';
import { Alert } from '../../../design/feedback';
import { Seg, type SegOption } from '../../../design/primitives';
import type { PlayerMatch } from '../../../shared/desktop/dto';
import {
  TREND_METRICS,
  TREND_WINDOW,
  formatFixed,
  formatPercent,
  trendAverage,
  trendCoordinates,
  trendGeometry,
  trendSeries,
  type TrendMetric,
} from './playerStats';

/** View-box units. The artboard's box is 560 × 170; the SVG stretches to its
 *  container (`preserveAspectRatio="none"`, as `Waveform` and `RoundsView`
 *  draw their own horizontal lines), so these are a ratio anchor rather than a
 *  pixel commitment — the same disposition `MAP_CANVAS_EXTENT` records. The
 *  strokes are `non-scaling` so a wide panel does not fatten the line. */
const CHART_WIDTH = 560;
const CHART_HEIGHT = 170;

function metricLabel(metric: TrendMetric): ReactNode {
  switch (metric) {
    case 'kd':
      return <Trans>K/D</Trans>;
    case 'adr':
      return <Trans>ADR</Trans>;
    case 'headshot':
      return <Trans>爆头率</Trans>;
  }
}

function metricName(metric: TrendMetric): string {
  switch (metric) {
    case 'kd':
      return 'K/D';
    case 'adr':
      return 'ADR';
    case 'headshot':
      return t`爆头率`;
  }
}

/** The axis and the accessible summary print the metric in its own units. */
function printValue(metric: TrendMetric, value: number | null): string {
  if (metric === 'headshot') return formatPercent(value);
  return formatFixed(value, metric === 'adr' ? 1 : 2);
}

export interface PlayerTrendProps {
  /** Newest first, as `listPlayerMatches` answers. `trendSeries` reverses it. */
  readonly matches: readonly PlayerMatch[];
  readonly metric: TrendMetric;
  readonly onMetricChange: (metric: TrendMetric) => void;
  /** Optional player id so each point links directly to that match focused on this player. */
  readonly playerId?: string | undefined;
  readonly loading?: boolean | undefined;
  readonly error?: { readonly message: string; readonly onRetry: () => void } | undefined;
}

export function PlayerTrend({ matches, metric, onMetricChange, playerId, loading = false, error }: PlayerTrendProps) {
  const points = trendSeries(matches, metric);
  const geometry = trendGeometry(points, CHART_WIDTH, CHART_HEIGHT);
  const coordinates = trendCoordinates(points, CHART_WIDTH, CHART_HEIGHT);
  const midpoint = (geometry.maximum + geometry.minimum) / 2;
  const average = trendAverage(points);
  const first = points[0];
  const last = points[points.length - 1];

  const options: readonly SegOption<TrendMetric>[] = TREND_METRICS.map((value) => ({
    value,
    label: metricLabel(value),
  }));

  return (
    <section className="flex flex-col gap-3" data-player-trend={metric}>
      <div className="flex flex-wrap items-center gap-2.5">
        <Seg
          name="player-trend"
          value={metric}
          options={options}
          onChange={onMetricChange}
          aria-label={t`趋势指标`}
        />
        <div className="flex-1" aria-hidden="true" />
        {loading || error !== undefined ? null : <span className="text-xs text-neutral-600">
          <Trans>
            最近 {TREND_WINDOW} 场 · {points.length} 场有数据 · 虚线为均值
          </Trans>
        </span>}
      </div>

      {loading ? (
        <div role="status" aria-busy="true" className="flex flex-col gap-2">
          <Skeleton className="h-[170px]" />
          <span className="text-xs text-neutral-600"><Trans>正在读取比赛趋势</Trans></span>
        </div>
      ) : error !== undefined ? (
        <Alert variant="danger" action={{ label: <Trans>重试</Trans>, onAction: error.onRetry }}>
          <Trans>比赛趋势没能读出来：{error.message}</Trans>
        </Alert>
      ) : points.length === 0 ? (
        <Empty
          title={<Trans>暂无趋势数据</Trans>}
          description={
            <Trans>最近比赛中没有可用的 {metricName(metric)} 数据。</Trans>
          }
          actions={null}
        />
      ) : (
        <div className="flex items-stretch gap-2.5 rounded-lg border border-divider bg-bg p-3">
          <div
            aria-hidden="true"
            data-trend-y-ticks=""
            className="flex flex-none flex-col justify-between py-0.5 text-right font-mono text-xs tabular-nums text-neutral-600"
          >
            <span>{printValue(metric, geometry.maximum)}</span>
            <span>{printValue(metric, midpoint)}</span>
            <span>{printValue(metric, geometry.minimum)}</span>
          </div>
          <div className="relative min-w-0 flex-1 border border-divider bg-bg">
            <svg
              viewBox={`0 0 ${String(CHART_WIDTH)} ${String(CHART_HEIGHT)}`}
              preserveAspectRatio="none"
              className="block h-[170px] w-full"
              role="img"
              aria-label={t`${metricName(metric)} 趋势，共 ${points.length} 场，从 ${printValue(metric, geometry.minimum)} 到 ${printValue(metric, geometry.maximum)}，均值 ${printValue(metric, average)}`}
            >
              {/* Hairlines two steps lighter than the mean rule, so the one
                  dashed line the caption names cannot be mistaken for a
                  gridline when the mean happens to land on one. */}
              <g className="stroke-neutral-200" strokeWidth={1}>
                <path
                  d={`M0 ${String(CHART_HEIGHT / 4)} H${String(CHART_WIDTH)} M0 ${String(CHART_HEIGHT / 2)} H${String(CHART_WIDTH)} M0 ${String((CHART_HEIGHT * 3) / 4)} H${String(CHART_WIDTH)}`}
                  fill="none"
                  vectorEffect="non-scaling-stroke"
                />
              </g>
              {geometry.averageY === null ? null : (
                <path
                  d={`M0 ${String(geometry.averageY)} H${String(CHART_WIDTH)}`}
                  className="stroke-neutral-500"
                  strokeWidth={1}
                  strokeDasharray="5 4"
                  fill="none"
                  vectorEffect="non-scaling-stroke"
                  data-trend-average=""
                />
              )}
              <path
                d={geometry.path}
                className="stroke-accent-800"
                strokeWidth={2}
                fill="none"
                vectorEffect="non-scaling-stroke"
                data-trend-path=""
              />
            </svg>
            {/* Explicit circular plot markers overlaid in CSS space so they stay
                round even while the SVG stretches to its container width. */}
            {coordinates.map((coord) => {
              const pointLabel = `${coord.point.label} · ${printValue(metric, coord.point.value)}`;
              const href = `/match/${encodeURIComponent(coord.point.demoId)}${playerId === undefined || playerId === '' ? '' : `?player=${encodeURIComponent(playerId)}`}`;
              const posStyle = {
                left: `${String((coord.x / CHART_WIDTH) * 100)}%`,
                top: `${String((coord.y / CHART_HEIGHT) * 100)}%`,
              };
              return playerId === undefined ? (
                <span
                  key={coord.point.demoId}
                  data-trend-point={coord.point.demoId}
                  title={pointLabel}
                  aria-hidden="true"
                  className="pointer-events-auto absolute size-2.5 -translate-x-1/2 -translate-y-1/2 rounded-full border-2 border-bg bg-accent-800"
                  style={posStyle}
                />
              ) : (
                <Link
                  key={coord.point.demoId}
                  to={href}
                  data-trend-point={coord.point.demoId}
                  title={pointLabel}
                  aria-label={t`打开比赛 ${pointLabel}`}
                  className="pointer-events-auto absolute size-2.5 -translate-x-1/2 -translate-y-1/2 rounded-full border-2 border-bg bg-accent-800 transition-transform hover:scale-125 focus-visible:scale-125 focus-visible:outline-2 focus-visible:outline-accent"
                  style={posStyle}
                />
              );
            })}
          </div>
        </div>
      )}

      {/* The time axis: which match the line starts and ends on. The 最近比赛
          list beside the chart names every match; this only anchors the two
          ends so the slope can be read as a direction in time. */}
      {loading || error !== undefined || first === undefined || last === undefined || first === last ? null : (
        <div className="flex justify-between gap-3 text-xs tabular-nums text-neutral-600" data-trend-axis="">
          <span className="min-w-0 truncate">
            <Trans>最早 {first.label}</Trans>
          </span>
          <span className="min-w-0 truncate text-right">
            <Trans>最近 {last.label}</Trans>
          </span>
        </div>
      )}

      {/* The axis, as text beside the box rather than inside it: a `<text>` in
          an SVG that scales with its container would scale its own type, and
          §3.2's sizes are not negotiable per container width. */}
      {loading || error !== undefined || points.length === 0 ? null : <div className="flex justify-between font-mono text-xs tabular-nums text-neutral-600">
        <span>
          <Trans>低 {printValue(metric, points.length === 0 ? null : geometry.minimum)}</Trans>
        </span>
        <span>
          <Trans>均值 {printValue(metric, average)}</Trans>
        </span>
        <span>
          <Trans>高 {printValue(metric, points.length === 0 ? null : geometry.maximum)}</Trans>
        </span>
      </div>}
    </section>
  );
}
