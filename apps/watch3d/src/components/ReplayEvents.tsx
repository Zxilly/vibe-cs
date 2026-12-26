import { useLingui } from '@lingui/react/macro';
import { Crosshair, Flame, Skull, X } from 'lucide-react';
import type { FrameTimeline } from '../cstv/FrameTimeline';
import { replayEvents, type ReplayEvent } from '../cstv/replayEvents';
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

// Compact silhouettes for the event ribbon, with the exact weapon in its tooltip.
function ItemIcon({ item }: { item: string }) {
  if (/molotov|inferno|incendiary/.test(item)) return <Flame size={15} />;
  if (/flash|decoy/.test(item)) return (
    <svg viewBox="0 0 16 20" width="14" height="18" fill="currentColor">
      <path fillRule="evenodd" d="M4 1h7l3 5v2l-4-5v2h1v2h1v12H3V7h1V5h1V3H4ZM5 9v3h1V9Zm4 0v3h1V9Zm-4 5v3h1v-3Zm4 0v3h1v-3Z" />
    </svg>
  );
  if (/smoke/.test(item)) return (
    <svg viewBox="0 0 16 20" width="14" height="18" fill="currentColor">
      <path d="M5 1h6l3 6v9h-1V7l-3-4v2l2 1v8H3V6l3-1V3H5ZM3 15h9v3l-2 1H5l-2-1Z" />
    </svg>
  );
  if (/^he|grenade/.test(item)) return (
    <svg viewBox="0 0 18 20" width="15" height="17" fill="currentColor">
      <path d="M5 1h7l5 8v4l-2-4-4-6v3a7 7 0 1 1-5 0V3H5Z" />
    </svg>
  );
  if (/knife|bayonet/.test(item)) return (
    <svg viewBox="0 0 32 14" width="27" height="13" fill="currentColor">
      <path d="M1 5h10V2h2v2l18-2q-4 7-18 7v3h-2V9H1Z" />
    </svg>
  );
  if (/glock|usp|hkp2000|p250|fiveseven|tec9|cz75|deagle|elite|revolver|taser/.test(item)) return (
    <svg viewBox="0 0 22 16" width="21" height="15" fill="currentColor">
      <path fillRule="evenodd" d="M2 1h18v5h-7l-2 4H8l-1 5H1l3-9H1Zm6 5v3h2l1-3Z" />
    </svg>
  );
  if (/awp|ssg08|g3sg1|scar20/.test(item)) return (
    <svg viewBox="0 0 40 15" width="38" height="15" fill="currentColor">
      <path d="M9 1h3v1h6V1h4v4h-4V4h-5v2h11v1h15v2H24v1h-5v3h-4v-3h-2l-2 4H8l1-4H6l-5 3V6h10V4H9Z" />
    </svg>
  );
  if (!/ak47|m4a|galil|famas|sg55|mp[579]|aug|mac10|p90|ump|bizon|nova|mag7|xm1014|sawedoff|negev|m249/.test(item)) {
    return <Skull size={14} />;
  }
  return (
    <svg viewBox="0 0 34 15" width="32" height="15" fill="currentColor">
      <path fillRule="evenodd" d="M1 4h7v1h2V3h2v1h7V3h6V1h1v4h7v2h-8v1h-6l2 5-3 1-3-5h-3l-1 5H8l1-6H7l-6 3Zm11 2v2h3V6Z" />
    </svg>
  );
}

interface Props {
  timeline: FrameTimeline;
  seek: (seconds: number) => void;
  preset: (preset: CameraPreset) => void;
  history: boolean;
  close: () => void;
}

export function ReplayEvents({ timeline, seek, preset, history, close }: Props) {
  const { t } = useLingui();
  const events = useReplayEvents(timeline);
  const now = useWatchStore(s => history ? 0 : s.demoTimeline?.currentSec ?? 0);
  const origin = useWatchStore(s => s.demoTimeline?.originSec ?? 0);
  const rows = history ? [...events].reverse() : events.slice(-2).filter(event => now - event.time < 6);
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
          return (
            <li key={event.id}>
              {history && <small>R{event.round} · {timecode(event.time - origin)}</small>}
              <span className="replay-name" data-team={event.team} title={event.name}>{event.name}</span>
              <span className="replay-item" title={label} role="img" aria-label={label}>
                <ItemIcon item={event.kind === 'kill' ? event.kill.weapon : event.type} />
              </span>
              {kill?.headshot && <span role="img" aria-label={t`爆头`} title={t`爆头`}><Crosshair size={13} strokeWidth={2.5} /></span>}
              {kill && <span className="replay-name" data-team={kill.victimTeam} title={kill.victimName}>{kill.victimName}</span>}
              <div>
                <button type="button" onClick={() => replay(event, false)}>{t`回看`}</button>
                {canSwitch && <button type="button" onClick={() => replay(event, true)}>
                  {kill ? t`阵亡视角` : t`落点`}
                </button>}
              </div>
            </li>
          );
        })}
      </ol>
    </section>
  );
}
