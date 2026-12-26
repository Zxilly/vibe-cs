import { useEffect, useRef, useState } from 'react';
import { useLingui } from '@lingui/react/macro';
import { FileBox, Trash2 } from 'lucide-react';
import { EXPORTED_WEAPONS, itemKey } from '../renderer/itemKey';
import { weaponName } from '../renderer/weaponName';
import { LocalRigError, loadLocalRig, type LocalRig } from '../renderer/viewmodel/LocalRig';
import { useWatchStore } from '../store/useWatchStore';

export type RigChange = (key: string, rig: LocalRig | null) => void;
type Binding = { key: string; name: string; clips: LocalRig['clips'] };

const weapons = [...EXPORTED_WEAPONS].sort((a, b) => weaponName(a).localeCompare(weaponName(b)));

export function RigMenu({ open, onRig }: { open: boolean; onRig: RigChange }) {
  const { t } = useLingui();
  const [bindings, setBindings] = useState<Binding[]>([]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<LocalRigError['code']>();
  const [weapon, setWeapon] = useState('');
  const ticket = useRef(0);
  useEffect(() => () => { ticket.current++; }, []);
  useEffect(() => {
    if (!open) return;
    const { currentFrame, povId } = useWatchStore.getState();
    const p = currentFrame?.players.find(p => p.id === povId);
    const key = p && itemKey(p.activeWeapon, p.weaponDefIndex);
    setWeapon(key && EXPORTED_WEAPONS.has(key) ? key : 'ak47');
    setError(undefined);
  }, [open]);

  if (!open) return null;
  const errors = {
    size: t`文件超过 128 MiB。`,
    external: t`请把贴图和缓冲区嵌入 GLB 文件。`,
    format: t`无法读取此文件，请选择 GLB 2.0 模型。`,
    skin: t`模型中没有可用的蒙皮或骨骼。`,
    clips: t`请检查动画轨道，至少需要一个 idle 动作。`,
  };
  const labels = { idle: t`待机`, fire: t`开火`, reload: t`换弹`, draw: t`切枪`, inspect: t`检视` };

  async function attach(file: File) {
    const id = ++ticket.current;
    setBusy(true);
    setError(undefined);
    try {
      const rig = await loadLocalRig(file);
      if (id !== ticket.current) return rig.dispose();
      onRig(weapon, rig);
      setBindings(list => [{ key: weapon, name: file.name, clips: rig.clips }, ...list.filter(b => b.key !== weapon)]);
    } catch (e) {
      if (id === ticket.current) setError(e instanceof LocalRigError ? e.code : 'format');
    } finally {
      if (id === ticket.current) setBusy(false);
    }
  }

  return <aside className="watch-menu rig-menu">
    <strong>{t`第一人称模型`}</strong>
    <p>{t`选择带手臂、武器和待机动画的蒙皮 GLB。文件仅在当前页面使用。`}</p>
    <div>
      <select value={weapon} disabled={busy} aria-label={t`绑定武器`} onChange={e => setWeapon(e.target.value)}>
        {weapons.map(key => <option value={key} key={key}>{weaponName(key)}</option>)}
      </select>
      <label className="watch-primary">
        <FileBox size={16} />{busy ? t`载入中` : t`载入 GLB`}
        <input type="file" accept=".glb" disabled={busy || !weapon} aria-label={t`载入 GLB`}
          onChange={e => {
            const file = e.target.files?.[0];
            if (file) void attach(file);
            e.target.value = '';
          }} />
      </label>
    </div>
    {error && <p role="alert">{errors[error]}</p>}
    {bindings.map(({ key, name, clips }) => <div key={key} className="rig-binding">
      <span><strong>{weaponName(key)}</strong> {name}
        <small>{clips.map(c => labels[c]).join(' · ')}</small>
      </span>
      <button type="button" className="watch-icon" aria-label={t`移除模型` + ' ' + weaponName(key)} onClick={() => {
        onRig(key, null);
        setBindings(list => list.filter(b => b.key !== key));
      }}><Trash2 size={16} /></button>
    </div>)}
  </aside>;
}
