import { useLingui } from '@lingui/react/macro';
import { Skull, ShieldCheck, Shield, Wrench } from 'lucide-react';
import { Scoreboard } from './Scoreboard';
import { ItemIcon } from './ItemIcon';
import { lineup } from '../cstv/lineup';
import { useWatchStore } from '../store/useWatchStore';
import { countdown } from '../sync/timecode';
import type { SandboxFrame, TeamSide } from '../types/sandbox';

export function ObserverScore({ frame, pov, clean }: { frame: SandboxFrame; pov: string; clean: boolean }) {
  const { t } = useLingui();
  const { score, bomb, players } = frame;
  const select = useWatchStore(s => s.setPov);
  const planted = bomb?.state === 'planted' && score.roundPhase === 'bomb_planted';
  const clock = score.roundTimeRemainingSec;
  const winner = score.roundPhase === 'over' && score.winner;
  const detailed = score.roundPhase === 'freezetime' || score.roundPhase === 'over' || score.roundPhase === 'halftime';
  const teamName = winner === 'CT' ? score.ctName : score.tName;
  function team(side: TeamSide) {
    if (clean && !detailed) {
      const count = players.filter(p => p.team === side && p.alive).length;
      return <div className="observer-alive" data-side={side}>
        <b>{count}</b><span>{t`存活`}</span>
      </div>;
    }
    return <div className="observer-slots" data-side={side}>
      {lineup(players, side).map(({ player, key }) => {
        const hp = player.alive ? player.health : 0;
        const title = key + ' · ' + player.name + (hp ? ' · ' + hp + ' HP' : ' · ' + t`已阵亡`);
        const initials = Array.from(player.name.replace(/[^\p{L}\p{N}]/gu, '')).slice(0, 2).join('').toUpperCase();
        const primary = player.loadout?.find(item => item.slot <= 2);
        const Armor = player.hasHelmet ? ShieldCheck : Shield;
        return <button type="button" className="observer-slot" key={player.id} title={title}
          aria-label={title} aria-keyshortcuts={String(key)} aria-pressed={pov === player.id}
          data-dead={!hp || undefined} onClick={() => select(player.id)}>
          <span className="observer-name" dir="auto">{player.name}</span>
          <span className="observer-avatar" data-color={player.colorIndex}>
            {hp ? initials : <Skull size={16} />}
            {!clean && <small>{key}</small>}
          </span>
          <span className="observer-health" data-low={hp < 60 || undefined}>{hp || ''}<i style={{ width: hp + '%' }} /></span>
          {detailed && <span className="observer-kit">
            <span>{Array.from({ length: Math.min(5, player.roundKills ?? 0) }, (_, i) => <Skull key={i} />)}</span>
            <b>${player.money}</b>
            {hp > 0 && <>
              <span>{primary && <ItemIcon item={primary.key} />}</span>
              <span>{player.loadout?.filter(item => item.slot === 4).flatMap(item =>
                Array.from({ length: Math.min(2, item.quantity) }, (_, i) => <ItemIcon key={item.key + i} item={item.key} />))}</span>
              <span>{player.armor > 0 && <Armor />}{player.hasBomb && <ItemIcon item="c4" />}{player.hasDefuser && <Wrench />}</span>
            </>}
          </span>}
        </button>;
      })}
    </div>;
  }
  return <section className="watch-score observer-score" data-detail={detailed || undefined}>
    {team('CT')}
    <div className="observer-clock">
      <Scoreboard frame={frame} pov={pov}>
        <span className="observer-timer" data-low={planted || (clock <= 10 && !winner) || undefined}>
          {planted ? <ItemIcon item="c4" /> : winner ? null : countdown(clock)}
        </span>
        <span className="observer-points">
          <b data-side="CT" title={score.ctName}>{score.ctScore}</b>
          <b data-side="T" title={score.tName}>{score.tScore}</b>
        </span>
      </Scoreboard>
    </div>
    {team('T')}
    {winner && <div className="observer-victory" data-side={winner}>{t`${teamName} 赢得回合胜利`}</div>}
  </section>;
}
