import { useLingui } from '@lingui/react/macro';
import { Skull, ShieldCheck, Shield, UserRound, Wrench } from 'lucide-react';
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
  const alive = (side: TeamSide) => players.filter(p => p.team === side && p.alive).length;
  function team(side: TeamSide) {
    if (clean && !detailed) {
      return <div className="observer-alive" data-side={side}>
        <b>{alive(side)}</b><span>{t`存活`}</span>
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
            <span className="observer-kills">{Array.from({ length: Math.min(5, player.roundKills ?? 0) }, (_, i) => <Skull key={i} />)}</span>
            <b>${player.money}</b>
            {hp > 0 && <>
              <span className="observer-weapon">{primary && <ItemIcon item={primary.key} />}</span>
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
          {planted ? <span className="observer-bomb"><ItemIcon item="c4" /></span> : winner ? null : countdown(clock)}
        </span>
        <span className="observer-points">
          {(['CT', 'T'] as const).map(side => <b key={side} data-side={side} title={side === 'CT' ? score.ctName : score.tName}>
            {side === 'CT' ? score.ctScore : score.tScore}
            {detailed && <small><UserRound strokeWidth={0} fill="currentColor" />{alive(side)}</small>}
          </b>)}
        </span>
      </Scoreboard>
    </div>
    {team('T')}
    {winner && <div className="observer-victory" data-side={winner}>{t`${teamName} 赢得回合胜利`}</div>}
  </section>;
}
