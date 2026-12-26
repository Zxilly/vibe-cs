import { useLingui } from '@lingui/react/macro';
import { Skull } from 'lucide-react';
import { Inventory } from './Inventory';
import { hudFeedback } from '../cstv/hud';
import type { FrameTimeline } from '../cstv/FrameTimeline';
import { itemKey } from '../renderer/itemKey';
import { weaponName } from '../renderer/weaponName';
import { useWatchStore } from '../store/useWatchStore';
import '../playerHud.css';

export function PlayerHud({ timeline }: { timeline: FrameTimeline }) {
  const { t } = useLingui();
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
  const weapon = weaponName(itemKey(activeWeapon, weaponDefIndex));
  return <div className="pov-hud" data-team={player.team} data-dead={!alive || undefined}>
    {feedback.damage > 0 && <div aria-hidden="true" className="pov-damage" style={{ opacity: feedback.damage }} />}
    {alive && <div aria-hidden="true" className={player.isScoped ? 'pov-scope' : 'pov-crosshair'} />}
    <Inventory player={player} />
    <div className="pov-panel pov-player">
      <div className="pov-vitals">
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
        <span className="pov-cash">${player.money}</span>
      </div>
      <div className="pov-emblem" data-color={player.colorIndex}>
        {!!roundKills && <span className="pov-kills" aria-label={t`本回合击杀 ${roundKills}`}>
          <Skull />{roundKills}<Skull />
          {feedback.kill > 0 && <i aria-hidden="true" style={{ opacity: feedback.kill }} />}
        </span>}
        {alive ? <svg viewBox="0 0 44 44" aria-hidden="true">
          <path fill="var(--player)" d="m4 14 8-6 10 13L32 8l8 6-18 24Z" />
          <path fill="#fff" opacity=".6" d="M4 14l18 7v17Z" />
          <path fill="#112035" opacity=".38" d="M40 14l-18 7v17Z" />
          <path fill="#f8fbff" d="m22 5 5 6-5 6-5-6Z" />
        </svg> : <Skull aria-hidden="true" />}
      </div>
      <div className="pov-details pov-equipment">
        {alive && owner && <small>{t`${owner} 的`}</small>}
        <b>{alive ? weapon : t`已阵亡`}</b>
        {alive && status && status !== weapon && <small>{status}</small>}
      </div>
      {alive && ammo != null && <div className="pov-ammo">
        <div data-critical={ammo === 0 || undefined}>
          <b aria-label={t`弹药 ${ammo}`}>{ammo}</b>
          <div className="pov-meter">
            <i style={{ width: `${(reload ?? 1) * 100}%` }} />
          </div>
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
