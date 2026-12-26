import { useLingui } from '@lingui/react/macro';
import { Shield, ShieldCheck, Skull } from 'lucide-react';
import { category, itemKey } from '../renderer/itemKey';
import { weaponName } from '../renderer/weaponName';
import { useWatchStore } from '../store/useWatchStore';
import { ItemIcon } from './ItemIcon';
import '../playerHud.css';

export function PlayerHud() {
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
    weaponDefIndex, weaponAction: action, kills, assists, deaths } = player;
  // A recorded action can outlive the animation in the frame history.
  // Only display the loader during the known, uninterrupted lockout.
  const reload = action?.kind === 'reload' && action.endTick != null && action.cancelTick == null &&
    frame.tick >= action.startTick && frame.tick < action.endTick
    ? (frame.tick - action.startTick) / (action.endTick - action.startTick) : null;
  const status = player.isPlanting ? t`正在安放炸弹` : player.isDefusing ? t`正在拆弹`
    : reload != null ? t`换弹中` : player.hasBomb ? 'C4' : player.hasDefuser ? t`拆弹器` : '';
  const key = itemKey(activeWeapon, weaponDefIndex);
  const weapon = weaponName(key);
  const icon = category(key) && <ItemIcon item={key} />;
  const Armor = hasHelmet ? ShieldCheck : Shield;
  const initial = name.match(/[\p{L}\p{N}]/u)?.[0].toUpperCase() ?? player.team;
  return <div className="pov-hud" data-team={player.team} data-dead={!alive || undefined}>
    {alive && <div aria-hidden="true" className={player.isScoped ? 'pov-scope' : 'pov-crosshair'} />}
    <div className="pov-panel pov-player">
      <div className="pov-vitals">
        {alive && <>
          <span className="pov-armor" aria-label={hasHelmet ? t`头盔和护甲 ${armor}` : t`护甲 ${armor}`}>
            <Armor size={17} strokeWidth={2.4} />{armor}
          </span>
          <div className="pov-hp" data-critical={health <= 20 || undefined}>
            <b aria-label={t`生命值 ${health}`}>{health}</b>
            <div className="pov-meter"><i style={{ width: `${health}%` }} /></div>
          </div>
        </>}
      </div>
      <div className="pov-details">
        <b dir="auto">{name}</b>
        <div className="pov-meta">
          <span className="pov-cash">${player.money}</span>
          <span className="pov-stats" aria-label={t`击杀 ${kills}，助攻 ${assists}，阵亡 ${deaths}`}>
            K <b>{kills}</b> A <b>{assists}</b> D <b>{deaths}</b>
          </span>
        </div>
      </div>
      <div className="pov-emblem" data-color={player.colorIndex} aria-hidden="true">
        {alive ? initial : <Skull size={22} />}
      </div>
      <div className="pov-details pov-equipment">
        <b data-long={(alive && weapon.length > 9) || undefined}>{alive ? weapon : t`已阵亡`}</b>
        {alive && <div className="pov-meta">
          {status && status !== weapon && <span>{status}</span>}
          {ammo != null && icon}
        </div>}
      </div>
      {alive && (ammo == null ? <span className="pov-item" aria-hidden="true">{icon}</span> :
        <div className="pov-ammo">
          <div data-critical={ammo === 0 || undefined}>
            <b aria-label={t`弹药 ${ammo}`}>{ammo}</b>
            {reload != null && <div className="pov-meter"><i style={{ width: `${reload * 100}%` }} /></div>}
          </div>
          {reserveAmmo != null && <span aria-label={t`备用弹匣 ${reserveAmmo}`}>
            {reserveAmmo}
            <svg width="12" height="16" viewBox="0 0 12 16" fill="currentColor" aria-hidden="true">
              <path fillRule="evenodd" d="M1 1h7l.6 6.8 2.3 6.6L4 15.6 1.6 8zM3 3l.5 4.6 1.8 5.7 1.1-.2-1.9-5.8L4 3zm2.4 0 .5 4.3 1.9 5.6 1-.2L7 7l-.5-4z" />
            </svg>
          </span>}
        </div>)}
    </div>
  </div>;
}
