import { useEffect, useId, useRef, useState, type ReactNode } from 'react';
import { createPortal } from 'react-dom';
import { useLingui } from '@lingui/react/macro';
import { Crosshair, Shield, ShieldCheck, Skull, Wrench, X } from 'lucide-react';
import { teamRoster } from '../cstv/lineup';
import { itemKey } from '../renderer/itemKey';
import { weaponName } from '../renderer/weaponName';
import { countdown } from '../sync/timecode';
import { useWatchStore } from '../store/useWatchStore';
import type { SandboxFrame, TeamSide } from '../types/sandbox';
import { ItemIcon } from './ItemIcon';
import '../scoreboard.css';

export function Scoreboard({ frame, pov, children }: { frame: SandboxFrame; pov: string; children: ReactNode }) {
  const { t } = useLingui();
  const id = useId();
  const trigger = useRef<HTMLButtonElement>(null);
  const panel = useRef<HTMLElement>(null);
  const [open, setOpen] = useState<{ mode: 'held' | 'click' | 'keyboard'; stage: Element } | null>(null);
  const select = useWatchStore(s => s.setPov);
  const { players, score } = frame;
  const label = t`计分板`;
  const timer = score.roundPhase === 'bomb_planted'
    ? 'C4 ' + countdown(frame.bomb?.fuseTimeRemainingSec ?? score.roundTimeRemainingSec)
    : countdown(score.roundTimeRemainingSec);

  useEffect(() => {
    const button = trigger.current!;
    const stage = button.closest('.watch-stage')!;
    const close = () => setOpen(null);
    function dismiss(e: Event) {
      if (open && !button.contains(e.target as Node) && !panel.current?.contains(e.target as Node)) close();
    }
    function down(e: KeyboardEvent) {
      if (e.defaultPrevented) return;
      if (e.key === 'Escape' && open) {
        e.preventDefault();
        if (panel.current?.contains(document.activeElement)) button.focus({ preventScroll: true });
        close();
        return;
      }
      if (e.key !== 'Tab' || e.ctrlKey || e.altKey || e.metaKey || e.shiftKey) return;
      if (open) {
        if (open.mode === 'held') e.preventDefault();
        return;
      }
      // Only borrow Tab over the play surface. Controls keep normal focus traversal.
      const viewing = e.target === document.body && stage.matches(':hover');
      if (!viewing && e.target !== stage && !(e.target instanceof HTMLCanvasElement && stage.contains(e.target))) return;
      if (!button.checkVisibility({ visibilityProperty: true })) return;
      e.preventDefault();
      if (!e.repeat) setOpen({ mode: 'held', stage });
    }
    function up(e: KeyboardEvent) {
      if (e.key === 'Tab') setOpen(current => current?.mode === 'held' ? null : current);
    }
    window.addEventListener('keydown', down, true);
    window.addEventListener('keyup', up);
    window.addEventListener('blur', close);
    window.addEventListener('pointerdown', dismiss);
    window.addEventListener('focusin', dismiss);
    return () => {
      window.removeEventListener('keydown', down, true);
      window.removeEventListener('keyup', up);
      window.removeEventListener('blur', close);
      window.removeEventListener('pointerdown', dismiss);
      window.removeEventListener('focusin', dismiss);
    };
  }, [open]);

  function team(side: TeamSide, name: string, points: number) {
    const members = teamRoster(players, side);
    return <div className="scoreboard-team" data-side={side}>
      <div className="scoreboard-row scoreboard-head">
        <h3><b>{points}</b>{side}<span>{name}</span></h3>
        <span>{t`金钱`}</span><span>HP</span><Shield size={14} />
        <span className="scoreboard-equipment" title={t`装备`}>
          <span>{t`装备`}</span><Crosshair size={13} aria-label={t`装备`} />
        </span>
        <span>K</span><span>A</span><span>D</span>
      </div>
      {members.map(({ player, key: digit }) => {
        const { id, name, activeWeapon, weaponDefIndex, alive, health, armor, kills, assists, deaths } = player;
        const item = itemKey(activeWeapon, weaponDefIndex);
        const weapon = weaponName(item);
        const Armor = player.hasHelmet ? ShieldCheck : Shield;
        return <button type="button" className="scoreboard-row scoreboard-player" key={id}
          aria-pressed={id === pov} data-dead={!alive || undefined}
          autoFocus={open?.mode === 'keyboard' && id === pov}
          aria-description={t`击杀 ${kills}，助攻 ${assists}，阵亡 ${deaths}`}
          aria-keyshortcuts={digit?.toString()} onClick={() => { select(id); setOpen(null); }}>
          <span className="scoreboard-name">
            <small>{digit}</small><b dir="auto" title={name}>{name}</b>
            {alive && player.hasBomb && <span role="img" aria-label="C4"><ItemIcon item="c4" /></span>}
            {alive && player.hasDefuser && <Wrench size={13} aria-label={t`拆弹器`} />}
          </span>
          <span className="scoreboard-cash">${player.money}</span>
          {alive ? <>
            <span data-low={health <= 20 || undefined} aria-label={t`生命值 ${health}`}>{health}</span>
            <span className="scoreboard-armor" aria-label={player.hasHelmet ? t`头盔和护甲 ${armor}` : t`护甲 ${armor}`}>
              <Armor size={13} />{armor}
            </span>
            <span className="scoreboard-item" title={weapon} aria-label={weapon}>
              {item && <ItemIcon item={item} />}<span>{weapon}</span>
            </span>
          </> : <span className="scoreboard-death"><Skull size={14} />{t`已阵亡`}</span>}
          <b>{kills}</b><span>{assists}</span><span>{deaths}</span>
        </button>;
      })}
    </div>;
  }

  return <>
    <button type="button" ref={trigger} className="scoreboard-toggle" title={label + ' (Tab)'}
      aria-keyshortcuts="Tab" aria-expanded={!!open} aria-controls={open ? id : undefined}
      aria-description={`CT ${score.ctScore} · ${timer} · T ${score.tScore}`}
      aria-label={label} onClick={e => setOpen(open ? null : {
        mode: e.detail === 0 ? 'keyboard' : 'click', stage: e.currentTarget.closest('.watch-stage')!,
      })}>
      {children}
    </button>
    {open && createPortal(
      <section className="observer-scoreboard" ref={panel} id={id} aria-label={label}>
        <header>
          <strong>{label}</strong> {score.mapName && score.mapName + ' · '}R{score.roundNumber}
          <button type="button" aria-label={t`关闭`} onClick={() => setOpen(null)}><X size={16} /></button>
        </header>
        {team('CT', score.ctName, score.ctScore)}
        {team('T', score.tName, score.tScore)}
      </section>,
      open.stage,
    )}
  </>;
}
