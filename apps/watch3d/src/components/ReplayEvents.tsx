import { useLingui } from '@lingui/react/macro';
import { Crosshair, MapPin, RotateCcw, Skull, X } from 'lucide-react';
import { ItemIcon } from './ItemIcon';
import type { FrameTimeline } from '../cstv/FrameTimeline';
import { replayEvents, type ReplayEvent } from '../cstv/replayEvents';
import { itemKey } from '../renderer/itemKey';
import { weaponName } from '../renderer/weaponName';
import { useWatchStore } from '../store/useWatchStore';
import { timecode } from '../sync/timecode';
import type { CameraPreset } from '../types/sandbox';
import './replayEvents.css';

const empty: readonly ReplayEvent[] = [];
export function useReplayEvents(timeline: FrameTimeline | null) {
  return useWatchStore(({ demoTimeline }) => timeline && demoTimeline && demoTimeline.pendingSec === undefined
    ? replayEvents(timeline, demoTimeline.currentSec) : empty);
}

interface Props {
  timeline: FrameTimeline;
  seek: (seconds: number) => void;
  preset: (preset: CameraPreset) => void;
  history: boolean;
  killsOnly: boolean;
  close: () => void;
}

export function ReplayEvents({ timeline, seek, preset, history, killsOnly, close }: Props) {
  const { t } = useLingui();
  const events = useReplayEvents(timeline);
  const now = useWatchStore(s => history ? 0 : s.demoTimeline?.currentSec ?? 0);
  const origin = useWatchStore(s => s.demoTimeline?.originSec ?? 0);
  const round = useWatchStore(s => s.currentFrame?.score.roundNumber);
  const viewer = useWatchStore(s => s.povId);
  const rows = history ? [...events].reverse() : [];
  if (!history) {
    for (let i = events.length - 1; i >= 0 && rows.length < 4; --i) {
      const event = events[i];
      if (event.round !== round || now - event.time >= 6) break;
      if (!killsOnly || event.kind === 'kill') rows.unshift(event);
    }
  }
  if (!history && !rows.length) return null;
  const utilities = {
    smoke: t`烟雾弹`, he: t`高爆手雷`, flash: t`闪光弹`,
    molotov: t`燃烧瓶`, incendiary: t`燃烧弹`, decoy: t`诱饵弹`,
  };

  function replay(event: ReplayEvent, alternate: boolean) {
    const store = useWatchStore.getState();
    const landing = event.kind === 'grenade' && alternate;
    const player = event.kind === 'kill' && alternate ? event.victimId : event.playerId;
    // The marker disappears on detonation. Show the final part of the flight.
    const target = event.kind === 'kill' ? event.time - 4
      : landing ? Math.max(event.thrownAt, event.time - 0.75) : event.thrownAt - 1.5;
    if (!timeline.first) return;
    seek(Math.max(timeline.first.matchTimeSec, target));
    if (!landing && player) store.setPov(player);
    else {
      preset('sandbox');
      store.selectPlayer(player ?? null);
      if (landing) {
        store.setFloorMode('all');
        if (!store.showUtility) store.toggleUtility();
      }
    }
    if (store.layout === 'focus') store.setLayout('split');
    store.setIsPlaying(true);
    close();
  }

  return (
    <section className={'replay-events' + (history ? ' is-history' : '')} aria-label={t`比赛事件`}>
      {history && <header>
        <strong>{t`比赛事件`}</strong>
        <button type="button" aria-label={t`关闭`} onClick={close}><X size={15} /></button>
      </header>}
      {!rows.length && <p>{t`当前进度之前暂无事件`}</p>}
      <ol>
        {rows.map(event => {
          const kill = event.kind === 'kill' ? event.kill : null;
          const label = event.kind === 'kill' ? weaponName(event.kill.weapon) : utilities[event.type];
          const canSwitch = event.kind === 'grenade' || event.victimId;
          const alternate = kill ? t`阵亡视角` : t`落点`;
          const involved = viewer && (viewer === event.playerId || (event.kind === 'kill' && viewer === event.victimId));
          return (
            <li key={event.id} data-involved={involved || undefined}
              style={killsOnly && !history ? { opacity: Math.min(1, (6 - (now - event.time)) * 2) } : undefined}>
              {history && <small>R{event.round} · {timecode(event.time - origin)}</small>}
              <span className="replay-name" data-team={event.team} title={event.name}>{event.name}</span>
              <span className="replay-item" title={label} role="img" aria-label={label}>
                <ItemIcon item={itemKey(event.kind === 'kill' ? event.kill.weapon : event.type)} />
              </span>
              {kill?.headshot && <span role="img" aria-label={t`爆头`} title={t`爆头`}><Crosshair size={13} strokeWidth={2.5} /></span>}
              {kill && <span className="replay-name" data-team={kill.victimTeam} title={kill.victimName}>{kill.victimName}</span>}
              <div>
                <button type="button" aria-label={t`回看`} title={t`回看`} onClick={() => replay(event, false)}>
                  {history ? t`回看` : <RotateCcw size={13} />}
                </button>
                {canSwitch && <button type="button" aria-label={alternate} title={alternate} onClick={() => replay(event, true)}>
                  {history ? alternate : kill ? <Skull size={14} /> : <MapPin size={14} />}
                </button>}
              </div>
            </li>
          );
        })}
      </ol>
    </section>
  );
}
