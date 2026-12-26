import { useEffect, useRef, useState } from 'react';
import { useLingui } from '@lingui/react/macro';
import { FileBox, Pencil, Trash2 } from 'lucide-react';
import { EXPORTED_WEAPONS, itemKey } from '../renderer/itemKey';
import { weaponName } from '../renderer/weaponName';
import {
  inspectRigClips, LocalRigError, loadLocalRig, type LocalRig, type RigAction,
} from '../renderer/viewmodel/LocalRig';
import { useWatchStore } from '../store/useWatchStore';

export type RigChange = (key: string, rig: LocalRig | null) => void;
type Binding = { key: string; file: File } & Awaited<ReturnType<typeof inspectRigClips>>;

const actions: RigAction[] = ['idle', 'fire', 'reload', 'draw', 'inspect'];
const weapons = [...EXPORTED_WEAPONS].sort((a, b) => weaponName(a).localeCompare(weaponName(b)));

export function RigMenu({ open, onRig }: { open: boolean; onRig: RigChange }) {
  const { t } = useLingui();
  const [bindings, setBindings] = useState<Binding[]>([]);
  const [draft, setDraft] = useState<Binding>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<LocalRigError['code']>();
  const [weapon, setWeapon] = useState('');
  const ticket = useRef(0);
  useEffect(() => {
    if (!open) return;
    const { currentFrame, povId } = useWatchStore.getState();
    const p = currentFrame?.players.find(p => p.id === povId);
    const key = p && itemKey(p.activeWeapon, p.weaponDefIndex);
    setWeapon(key && EXPORTED_WEAPONS.has(key) ? key : 'ak47');
    setError(undefined);
    setBusy(false);
    setDraft(undefined);
    return () => { ticket.current++; };
  }, [open]);

  if (!open) return null;
  const errors = {
    size: t`文件超过 128 MiB。`,
    external: t`请把贴图和缓冲区嵌入 GLB 文件。`,
    format: t`无法读取此文件，请选择 GLB 2.0 模型。`,
    skin: t`模型中没有可用的蒙皮或骨骼。`,
    clips: t`请检查动画轨道，至少需要一个有名称的待机动作。`,
  };
  const labels = { idle: t`待机`, fire: t`开火`, reload: t`换弹`, draw: t`切枪`, inspect: t`检视` };

  async function load(source: File | Binding) {
    const id = ++ticket.current;
    setBusy(true);
    setError(undefined);
    try {
      if (source instanceof File) {
        const mapping = await inspectRigClips(source);
        if (id === ticket.current) setDraft({ key: weapon, file: source, ...mapping });
        return;
      }
      // A blank choice explicitly opts out of the importer's automatic match.
      const names = { ...source.names };
      for (const action of actions) names[action] ??= '';
      const rig = await loadLocalRig(source.file, names);
      if (id !== ticket.current) return rig.dispose();
      onRig(source.key, rig);
      setBindings(list => [source, ...list.filter(b => b.key !== source.key)]);
      setDraft(undefined);
    } catch (e) {
      if (id === ticket.current) setError(e instanceof LocalRigError ? e.code : 'format');
    } finally {
      if (id === ticket.current) setBusy(false);
    }
  }

  return <aside className="watch-menu rig-menu">
    <strong>{t`第一人称模型`}</strong>
    {draft ? <>
      <p className="rig-file"><strong>{weaponName(draft.key)}</strong> {draft.file.name}</p>
      {actions.map(action => {
        const value = draft.names[action] ?? '';
        return <label className="rig-take" key={action}>
          {labels[action]}
          <select disabled={busy} value={value} onChange={e => {
            setDraft({ ...draft, names: { ...draft.names, [action]: e.target.value } });
            setError(undefined);
          }}>
            <option value="">{action === 'idle' ? t`选择待机动画` : t`使用待机动画`}</option>
            {draft.clips.map(name => <option value={name} key={name}
              disabled={name !== value && Object.values(draft.names).includes(name)}>{name}</option>)}
          </select>
        </label>;
      })}
      <div className="rig-actions">
        <button type="button" className="watch-action" disabled={busy}
          onClick={() => { setDraft(undefined); setError(undefined); }}>{t`取消`}</button>
        <button type="button" className="watch-primary" disabled={busy || !draft.names.idle}
          onClick={() => void load(draft)}>{busy ? t`载入中` : t`应用模型`}</button>
      </div>
    </> : <>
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
              if (file) void load(file);
              e.target.value = '';
            }} />
        </label>
      </div>
      {bindings.map(binding => <div key={binding.key} className="rig-binding">
        <span><strong>{weaponName(binding.key)}</strong> {binding.file.name}
          <small>{actions.filter(a => binding.names[a]).map(a => labels[a]).join(' · ')}</small>
        </span>
        <button type="button" className="watch-icon" disabled={busy}
          aria-label={t`映射动作` + ' ' + weaponName(binding.key)}
          onClick={() => { setDraft(binding); setError(undefined); }}><Pencil size={16} /></button>
        <button type="button" className="watch-icon" disabled={busy}
          aria-label={t`移除模型` + ' ' + weaponName(binding.key)} onClick={() => {
          onRig(binding.key, null);
          setBindings(list => list.filter(b => b.key !== binding.key));
        }}><Trash2 size={16} /></button>
      </div>)}
    </>}
    {error && <p role="alert">{errors[error]}</p>}
  </aside>;
}
