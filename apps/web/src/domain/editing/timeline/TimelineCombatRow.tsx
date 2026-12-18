import { t } from '@lingui/core/macro';
import { ChevronLeft, ChevronRight, Crosshair, Skull, Zap } from 'lucide-react';
import { memo, useMemo } from 'react';

import { Button, cn } from '../../../design/primitives';
import { formatMillisecondTimecode, timeToPx, type TimeScale } from '../../../design/timeline/timeScale';
import type { CombatMarker } from './combatMarkers';

interface CombatRowProps {
  readonly markers: readonly CombatMarker[];
  readonly scale: TimeScale;
  readonly contentWidth: number;
  readonly fps: number;
  readonly playheadSeconds: number;
  readonly onSelectClip: (clipId: string) => void;
  readonly onSeek: (seconds: number) => void;
}

function seekMarker(props: CombatRowProps, marker: CombatMarker) {
  props.onSelectClip(marker.clipId);
  props.onSeek(marker.time);
}

export const TimelineCombatRow = memo(function TimelineCombatRow(props: CombatRowProps) {
  const { markers, contentWidth, fps, playheadSeconds } = props;
  const frame = Math.round(playheadSeconds * fps);
  const lanes = useMemo(() => [
    { id: 'outcomes', events: markers.filter((marker) => marker.kind !== 'shots') },
    { id: 'shots', events: markers.filter((marker) => marker.kind === 'shots') },
  ], [markers]);
  return (
    <div role="group" aria-label={t`事件`} className="grid grid-cols-[var(--w-track-head)_minmax(0,1fr)] grid-rows-2 border-b border-divider">
      {lanes.map(({ id, events }) => {
        const shots = id === 'shots';
        const previous = events.findLast((marker) => Math.round(marker.time * fps) < frame);
        const next = events.find((marker) => Math.round(marker.time * fps) > frame);
        const deaths = shots ? 0 : events.filter((marker) => marker.kind === 'deaths').length;
        const label = shots ? t`开火` : t`击杀`;
        const Icon = shots ? Zap : Crosshair;
        return (
          <div key={id} className="contents">
            <div className="sticky left-0 z-30 flex items-center gap-1 border-r border-divider bg-surface-chrome pl-2 pr-1 text-xs font-medium">
              <Icon className={cn('size-3.5', shots ? 'text-neutral-600' : 'text-accent-600')} aria-hidden="true" />
              {label} {events.length - deaths}
              {deaths > 0 && <><Skull className="size-3.5" aria-label={t`死亡`} />{deaths}</>}
              <div className="ml-auto flex">
                <Button variant="ghost" size="xs" icon className="grid size-5 place-items-center rounded-sm hover:not-disabled:bg-accent-100 disabled:opacity-30" disabled={!previous}
                  aria-label={`${label} · ${t`上一个标记`}`} onClick={() => previous && seekMarker(props, previous)}>
                  <ChevronLeft className="size-3.5" />
                </Button>
                <Button variant="ghost" size="xs" icon className="grid size-5 place-items-center rounded-sm hover:not-disabled:bg-accent-100 disabled:opacity-30" disabled={!next}
                  aria-label={`${label} · ${t`下一个标记`}`} onClick={() => next && seekMarker(props, next)}>
                  <ChevronRight className="size-3.5" />
                </Button>
              </div>
            </div>
            <CombatLane markers={events} shots={shots} contentWidth={contentWidth} scale={props.scale}
              onSelectClip={props.onSelectClip} onSeek={props.onSeek} />
          </div>
        );
      })}
    </div>
  );
});

function combatMarkerTitle(
  marker: CombatMarker,
  labels: Readonly<Record<CombatMarker['kind'], string>>,
): string {
  const parts: string[] = [labels[marker.kind]];
  if (marker.multiKillIndex !== null) parts.push(`${marker.multiKillIndex}K`);
  if (marker.headshot) parts.push(t`爆头`);
  if (marker.penetrated) parts.push(t`穿墙`);
  if (marker.weapon !== null) parts.push(marker.weapon);
  if (marker.playerName !== null && marker.opponentName !== null) {
    parts.push(marker.kind === 'deaths'
      ? `${marker.opponentName} → ${marker.playerName}`
      : `${marker.playerName} → ${marker.opponentName}`);
  } else if (marker.playerName !== null) {
    parts.push(marker.playerName);
  } else {
    parts.push(marker.name);
  }
  parts.push(formatMillisecondTimecode(marker.time));
  parts.push(`Tick ${marker.tick}`);
  return parts.join(' · ');
}

const CombatLane = memo(function CombatLane({ markers, shots, contentWidth, scale, onSelectClip, onSeek }:
  Omit<CombatRowProps, 'fps' | 'playheadSeconds'> & { readonly shots: boolean }) {
  const labels = { kills: t`击杀`, deaths: t`死亡`, shots: t`开火` };
  return (
    <div className={cn('relative overflow-hidden', shots && 'border-t border-divider/50 bg-surface-chrome/40')} style={{ width: contentWidth }}>
      {markers.map((marker, i) => {
        const { kind, time, tick, clipId, headshot, multiKillIndex, weapon } = marker;
        const x = timeToPx(scale, time);
        const next = markers[i + 1];
        const gap = next ? timeToPx(scale, next.time) - x : contentWidth - x;
        const title = combatMarkerTitle(marker, labels);
        const Icon = kind === 'kills' ? Crosshair : Skull;
        const showMultiKillChip = !shots && multiKillIndex !== null && multiKillIndex >= 2 && gap > 44;
        const showDetailLabel = !shots && gap > 108;
        return (
          <Button
            variant="ghost" size="xs" key={marker.id} tabIndex={shots ? -1 : 0}
            title={title} aria-label={title}
            data-combat-event={kind}
            data-event-time={time}
            data-event-tick={tick}
            data-combat-headshot={headshot ? 'true' : undefined}
            data-combat-multikill={multiKillIndex !== null ? `${multiKillIndex}K` : undefined}
            data-combat-weapon={weapon ?? undefined}
            className={cn(
              'group absolute inset-y-0 flex h-full items-center justify-start gap-0 rounded-sm border-0 p-0 hover:z-10 hover:bg-accent-100 focus-visible:z-10 focus-visible:ring-1 focus-visible:ring-inset focus-visible:ring-accent',
              kind === 'kills' ? 'text-accent-700' : 'text-neutral-600',
            )}
            style={{ left: x - (shots ? 2.5 : 7), width: shots ? 5 : 14 }}
            onClick={() => { onSelectClip(clipId); onSeek(time); }}
          >
            {shots ? <span className="mx-auto h-3 w-0.5 rounded-full bg-accent-600/70 group-hover:h-5 group-hover:bg-accent" /> : (
              <>
                <span className="relative inline-flex shrink-0 items-center justify-center">
                  <Icon aria-hidden="true" className="size-3.5 shrink-0" />
                  {headshot ? (
                    <span
                      aria-hidden="true"
                      className={cn(
                        'pointer-events-none absolute -right-0.5 -top-0.5 size-1.5 rounded-full ring-1 ring-bg',
                        kind === 'kills' ? 'bg-warn' : 'bg-fail-border',
                      )}
                    />
                  ) : null}
                </span>
                {showMultiKillChip ? (
                  <span className="pointer-events-none ml-1 shrink-0 rounded-sm bg-accent-100 px-1 font-mono text-xs font-semibold text-accent-800">
                    {multiKillIndex}K
                  </span>
                ) : null}
                {showDetailLabel ? (
                  <span className="pointer-events-none ml-1 whitespace-nowrap font-mono text-xs">
                    {weapon !== null ? `${weapon} · ${formatMillisecondTimecode(time)}` : formatMillisecondTimecode(time)}
                  </span>
                ) : null}
              </>
            )}
          </Button>
        );
      })}
    </div>
  );
});
