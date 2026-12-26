import { useLingui } from '@lingui/react/macro';
import { Shield, ShieldCheck, Skull } from 'lucide-react';
import { weaponName } from '../renderer/weaponName';
import { useWatchStore } from '../store/useWatchStore';
import '../playerHud.css';

export function PlayerHud() {
  const { t } = useLingui();
  const povId = useWatchStore(s => s.povId);
  const player = useWatchStore(s => povId ? s.currentFrame?.players.find(p => p.id === povId) : undefined);
  const loading = useWatchStore(s => !!s.mapLoadProgress);
  if (!povId || loading) return null;
  if (!player) return <div className="pov-hud">
    <div className="pov-panel">{t`等待选手数据`}</div>
  </div>;

  const { alive, health, armor, hasHelmet, ammo, reserveAmmo, activeWeapon } = player;
  const status = player.isPlanting ? t`正在安放炸弹` : player.isDefusing ? t`正在拆弹`
    : player.hasBomb ? 'C4' : player.hasDefuser ? t`拆弹器` : '';
  const weapon = weaponName(activeWeapon);
  const Armor = hasHelmet ? ShieldCheck : Shield;
  return <div className="pov-hud" data-team={player.team} data-dead={!alive || undefined}>
    {alive && <div aria-hidden="true" className={player.isScoped ? 'pov-scope' : 'pov-crosshair'} />}
    <div className="pov-panel pov-player">
      {alive ? <div className="pov-hp" data-critical={health <= 20 || undefined}>
        <b aria-label={t`生命值 ${health}`}>{health}</b>
        <div><i style={{ width: `${health}%` }} /></div>
      </div> : <Skull className="pov-skull" size={25} />}
      <div className="pov-details">
        <b>{player.name}</b>
        <div className="pov-meta">
          {alive && <span aria-label={hasHelmet ? t`头盔和护甲 ${armor}` : t`护甲 ${armor}`}>
            <Armor size={13} strokeWidth={2.5} />{armor}
          </span>}
          {!alive && <span>{t`已阵亡`}</span>}
          <span>${player.money}</span>
        </div>
      </div>
    </div>
    {alive && (weapon || status) && <div className="pov-panel pov-equipment">
      <div className="pov-details">
        <b>{weapon}</b>
        {status && status !== weapon && <span className="pov-meta">{status}</span>}
      </div>
      {ammo != null && <div className="pov-ammo">
        <b aria-label={t`弹药 ${ammo}`}>{ammo}</b>
        {reserveAmmo != null && <span aria-label={t`备用弹匣 ${reserveAmmo}`}>
          {reserveAmmo}
          <svg width="12" height="16" viewBox="0 0 12 16" fill="currentColor" aria-hidden="true">
            <path fillRule="evenodd" d="M1 1h7l.6 6.8 2.3 6.6L4 15.6 1.6 8zM3 3l.5 4.6 1.8 5.7 1.1-.2-1.9-5.8L4 3zm2.4 0 .5 4.3 1.9 5.6 1-.2L7 7l-.5-4z" />
          </svg>
        </span>}
      </div>}
    </div>}
  </div>;
}
