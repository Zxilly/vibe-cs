import { useLingui } from '@lingui/react/macro';
import { Skull } from 'lucide-react';
import { useId } from 'react';
import { Inventory } from './Inventory';
import { hudFeedback } from '../cstv/hud';
import { weaponFinish } from '../cstv/finish';
import type { FrameTimeline } from '../cstv/FrameTimeline';
import { itemKey } from '../renderer/itemKey';
import { weaponName } from '../renderer/weaponName';
import { useWatchStore } from '../store/useWatchStore';
import '../playerHud.css';

// The demo reports the remaining rounds, not the weapon's nominal clip size.
// Unknown weapons still show their count without a misleading capacity bar.
const magazine: Record<string, number> = {
  ak47: 30, aug: 30, awp: 5, bizon: 64, cz75a: 12, deagle: 7, elite: 30, famas: 25,
  fiveseven: 20, g3sg1: 20, galilar: 35, glock: 20, hkp2000: 13, m249: 100,
  m4a1: 30, m4a1_silencer: 20, mac10: 30, mag7: 5, mp5sd: 30, mp7: 30, mp9: 30,
  negev: 150, nova: 8, p250: 13, p90: 50, revolver: 8, sawedoff: 7, scar20: 20,
  sg556: 30, ssg08: 10, taser: 1, tec9: 18, ump45: 25, usp_silencer: 12, xm1014: 7,
};

// Stagger the changing digits without inventing intermediate account balances.
function Cash({ amount, change }: { amount: number; change: ReturnType<typeof hudFeedback>['cash'] }) {
  if (!change) return <span className="pov-cash">${amount}</span>;
  const width = Math.max(String(amount).length, String(change.from).length);
  const old = String(change.from).padStart(width);
  const next = String(amount).padStart(width);
  return <span className="pov-cash" aria-label={`$${amount}`}>$
    {Array.from(next, (digit, i) => {
      const progress = Math.min(1, Math.max(0, change.progress * 1.6 - (width - i - 1) * .15));
      const offset = progress * progress * (3 - 2 * progress) * (amount > change.from ? 100 : -100);
      return old[i] === digit ? digit : <span key={i} aria-hidden="true">
        <span style={{ transform: `translateY(${-offset}%)` }}>{old[i]}</span>
        <span style={{ transform: `translateY(${(amount > change.from ? 100 : -100) - offset}%)` }}>{digit}</span>
      </span>;
    })}
  </span>;
}

function PlayerMark() {
  const gradient = useId();
  return <svg viewBox="0 0 44 44" aria-hidden="true">
    <defs>
      <linearGradient id={gradient} x1="0" y1=".4" x2="1" y2=".7">
        <stop stopColor="#77dbb4" />
        <stop offset=".5" stopColor="var(--player)" />
        <stop offset="1" stopColor="#e7a557" />
      </linearGradient>
    </defs>
    <path fill={`url(#${gradient})`} d="m2 14 10-9 10 14L32 5l10 9-20 26Z" />
    <path fill="#fff" opacity=".47" d="m2 14 20 5v21Z" />
    <path fill="#402847" opacity=".27" d="M42 14 22 19v21Z" />
    <path fill="#edfbff" d="m22 4 5 6-5 6-5-6Z" />
  </svg>;
}

export function PlayerHud({ timeline }: { timeline: FrameTimeline }) {
  const { t, i18n } = useLingui();
  const povId = useWatchStore(s => s.povId);
  const frame = useWatchStore(s => s.currentFrame);
  const loading = useWatchStore(s => !!s.mapLoadProgress);
  if (!povId || loading) return null;
  const player = frame?.players.find(p => p.id === povId);
  if (!frame || !player) return <div className="pov-hud">
    <div className="pov-panel pov-waiting">{t`等待选手数据`}</div>
  </div>;

  const { name, alive, health, armor, hasHelmet, ammo, reserveAmmo, activeWeapon,
    weaponDefIndex, weaponOwner: owner, weaponAction: action, roundKills } = player;
  // A recorded action can outlive the animation in the frame history.
  // Only display the loader during the known, uninterrupted lockout.
  const reload = action?.kind === 'reload' && action.endTick != null && action.cancelTick == null &&
    frame.tick >= action.startTick && frame.tick < action.endTick
    ? (frame.tick - action.startTick) / (action.endTick - action.startTick) : null;
  const status = player.isPlanting ? t`正在安放炸弹` : player.isDefusing ? t`正在拆弹`
    : reload != null ? t`换弹中` : '';
  const feedback = hudFeedback(timeline, frame, player);
  const key = itemKey(activeWeapon, weaponDefIndex);
  const weapon = weaponName(key);
  const finish = weaponFinish(weaponDefIndex, player.paintKit, i18n.locale);
  const capacity = magazine[key];
  const fraction = ammo != null && capacity ? Math.min(1, ammo / capacity) : undefined;
  return <div className="pov-hud" data-team={player.team} data-dead={!alive || undefined}>
    {feedback.damage > 0 && <div aria-hidden="true" className="pov-damage" style={{ opacity: feedback.damage }} />}
    {alive && <div aria-hidden="true" className={player.isScoped ? 'pov-scope' : 'pov-crosshair'} />}
    <Inventory player={player} finish={finish?.name} />
    <div className="pov-panel pov-player">
      <div className="pov-vitals" data-hit={feedback.damage > .4 || undefined}>
        {alive && <>
          {armor > 0 && <span className="pov-armor" aria-label={hasHelmet ? t`头盔和护甲 ${armor}` : t`护甲 ${armor}`}>
            <svg viewBox="0 0 28 35" aria-hidden="true">
              <path d="M2 8 Q14 6 26 8 V22 Q26 29 14 34 Q2 29 2 22 Z" fill="none" stroke="currentColor" strokeWidth="1.5" />
              {hasHelmet && <path fill="currentColor" d="M6 10Q6 2 14 2T22 10L18 11L17 8H11L10 11Z" />}
            </svg>
            {armor}
          </span>}
          <div className="pov-hp" data-critical={health <= 20 || undefined}>
            <b aria-label={t`生命值 ${health}`}>{health}</b>
            <div className="pov-meter" data-damaged={health < 100 || undefined}>
              <i style={{ width: `${health}%` }} />
            </div>
          </div>
        </>}
      </div>
      <div className="pov-details">
        <b dir="auto">{name}</b>
        <Cash amount={player.money} change={feedback.cash} />
      </div>
      <div className="pov-emblem" data-color={player.colorIndex}>
        {!!roundKills && <span className="pov-kills" aria-label={t`本回合击杀 ${roundKills}`}>
          <Skull />{roundKills}<Skull />
          {feedback.kill > 0 && <i aria-hidden="true" style={{ opacity: feedback.kill }} />}
        </span>}
        {alive ? <PlayerMark /> : <Skull aria-hidden="true" />}
        {feedback.kill > 0 && <i className="pov-award" aria-hidden="true" style={{ opacity: feedback.kill }} />}
      </div>
      <div className="pov-details pov-equipment" data-finish={alive && !!finish && !status || undefined}>
        {alive && owner && <small>{t`${owner} 的`}</small>}
        <b>{alive ? weapon : t`已阵亡`}</b>
        {alive && (status || finish) && <small style={status ? undefined : { color: finish?.color }}>
          {status || finish?.name}
        </small>}
      </div>
      {alive && ammo != null && <div className="pov-ammo" data-firing={player.isShooting || undefined}>
        <div data-critical={ammo === 0 || undefined}>
          <b aria-label={t`弹药 ${ammo}`}>{ammo}</b>
          {fraction != null && <div className="pov-meter">
            <i style={{ width: `${fraction * 100}%` }} />
            {reload != null && <i className="pov-reload" style={{ width: `${reload * 100}%` }} />}
          </div>}
        </div>
        {reserveAmmo != null && <span aria-label={t`备用弹匣 ${reserveAmmo}`}>
          {reserveAmmo}
          <svg viewBox="0 0 12 16" fill="currentColor" aria-hidden="true">
            <path fillRule="evenodd" d="M1 1h7l.6 6.8 2.3 6.6L4 15.6 1.6 8zM3 3l.5 4.6 1.8 5.7 1.1-.2-1.9-5.8L4 3zm2.4 0 .5 4.3 1.9 5.6 1-.2L7 7l-.5-4z" />
          </svg>
        </span>}
      </div>}
    </div>
  </div>;
}
