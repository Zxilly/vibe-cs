import { useLingui } from '@lingui/react/macro';
import { Bomb, Skull } from 'lucide-react';
import { Scoreboard } from './Scoreboard';
import { lineup } from '../cstv/lineup';
import { useWatchStore } from '../store/useWatchStore';
import { timecode } from '../sync/timecode';
import type { SandboxFrame, TeamSide } from '../types/sandbox';

export function ObserverScore({ frame, pov }: { frame: SandboxFrame; pov: string }) {
  const { t } = useLingui();
  const { score, bomb, players } = frame;
  const select = useWatchStore(s => s.setPov);
  const planted = bomb?.state === 'planted';
  const clock = bomb?.fuseTimeRemainingSec ?? score.roundTimeRemainingSec;

  function team(side: TeamSide, name: string, points: number) {
    const slots = lineup(players, side);
    const count = players.filter(p => p.team === side && p.alive).length;
    return <div className="observer-team" data-side={side}>
      <div className="observer-slots">
        {slots.map(({ player, key }) => {
          const hp = player.alive ? player.health : 0;
          const title = key + ' · ' + player.name + (hp ? ' · ' + hp + ' HP' : ' · ' + t`已阵亡`);
          const initials = player.name.replace(/[^\p{L}\p{N}]/gu, '').slice(0, 2).toUpperCase();
          return <button type="button" className="observer-slot" key={player.id} title={title}
            aria-label={title} aria-keyshortcuts={String(key)} aria-pressed={pov === player.id}
            data-dead={!hp || undefined} onClick={() => select(player.id)}>
            <span>{hp ? initials : <Skull size={17} />}</span>
            <small>{key}</small>{player.hasBomb && hp > 0 && <Bomb size={10} />}
            <i><i style={{ width: hp + '%' }} /></i>
          </button>;
        })}
      </div>
      <b>{points}</b>
      <div className="observer-team-name">
        <span>{name || side}</span>
        <strong aria-label={t`存活人数`}>{count}</strong>
      </div>
    </div>;
  }

  return <section className="watch-score observer-score">
    {team('CT', score.ctName, score.ctScore)}
    <div className="observer-clock" data-planted={planted || undefined} data-low={clock < 11 || undefined}>
      <strong>{planted && <Bomb size={15} />}{timecode(clock)}</strong>
      <Scoreboard frame={frame} pov={pov} />
    </div>
    {team('T', score.tName, score.tScore)}
  </section>;
}
