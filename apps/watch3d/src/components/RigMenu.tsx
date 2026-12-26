import { useEffect, useEffectEvent, useRef, useState } from 'react';
import { useLingui } from '@lingui/react/macro';
import { FileBox, Pencil, Trash2 } from 'lucide-react';
import { EXPORTED_WEAPONS, itemKey } from '../renderer/itemKey';
import { weaponName } from '../renderer/weaponName';
import {
  inspectRigClips, LocalRigError, loadLocalRig, type LocalRig, type RigAction,
} from '../renderer/viewmodel/LocalRig';
import { useWatchStore } from '../store/useWatchStore';
import { forgetRig, listSavedRigs, readSavedRig, saveRig, type SavedRig } from '../renderer/viewmodel/rigStorage';

export type RigChange = (key: string, rig: LocalRig | null) => void;
type Binding = SavedRig & { remembered: boolean; file?: File; failed?: boolean };
type Draft = { key: string; file: File; remembered: boolean } & Awaited<ReturnType<typeof inspectRigClips>>;
type RigError = LocalRigError['code'] | 'save' | 'read' | 'remove';

const actions: RigAction[] = ['idle', 'fire', 'reload', 'draw', 'inspect'];
const weapons = [...EXPORTED_WEAPONS].sort((a, b) => weaponName(a).localeCompare(weaponName(b)));

function loadBoundRig(file: File, names: SavedRig['names']) {
  // An unassigned action explicitly opts out of automatic matching.
  const mapping = { ...names };
  for (const action of actions) mapping[action] ??= '';
  return loadLocalRig(file, mapping);
}

export function RigMenu({ open, onRig }: { open: boolean; onRig: RigChange }) {
  const { t } = useLingui();
  const [bindings, setBindings] = useState<Binding[]>([]);
  const [draft, setDraft] = useState<Draft>();
  const [storage, setStorage] = useState<'pending' | 'ready' | 'unavailable'>('pending');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<RigError>();
  const [weapon, setWeapon] = useState('');
  const ticket = useRef(0);
  const restoring = useRef<Binding | null>(null);
  const active = useWatchStore(s => {
    const player = s.povId && s.currentFrame?.players.find(p => p.id === s.povId);
    return player && player.alive && s.weaponView !== 'hidden'
      ? itemKey(player.activeWeapon, player.weaponDefIndex) : '';
  });
  const needed = open || !!active;
  useEffect(() => {
    if (!needed || storage !== 'pending') return;
    let cancelled = false;
    void listSavedRigs().then(saved => {
      if (cancelled) return;
      setBindings(saved.filter(b => EXPORTED_WEAPONS.has(b.key) && typeof b.filename === 'string'
        && typeof b.names?.idle === 'string').map(b => ({ ...b, remembered: true })));
      setStorage('ready');
    }).catch(() => { if (!cancelled) setStorage('unavailable'); });
    return () => { cancelled = true; };
  }, [needed, storage]);

  const current = bindings.find(b => b.key === active);
  const restore = useEffectEvent(onRig);
  useEffect(() => {
    if (!current || current.file || current.failed) return;
    const { key } = current;
    restoring.current = current;
    let cancelled = false;
    const stale = () => cancelled || restoring.current !== current;
    void readSavedRig(key).then(async saved => {
      if (stale()) return;
      const rig = await loadBoundRig(saved.file, saved.names);
      if (stale()) return rig.dispose();
      restore(key, rig);
      setBindings(list => list.map(b => b === current ? { ...saved, remembered: true } : b));
    }).catch(() => {
      if (!stale()) setBindings(list => list.map(b => b === current ? { ...b, failed: true } : b));
    });
    return () => { cancelled = true; };
  }, [current]);

  useEffect(() => {
    if (!open) {
      setError(undefined);
      setDraft(undefined);
      return;
    }
    const { currentFrame, povId } = useWatchStore.getState();
    const p = currentFrame?.players.find(p => p.id === povId);
    const key = p && itemKey(p.activeWeapon, p.weaponDefIndex);
    setWeapon(key && EXPORTED_WEAPONS.has(key) ? key : 'ak47');
    return () => { ticket.current++; };
  }, [open]);

  if (!open) return null;
  const errors = {
    size: t`文件超过 128 MiB。`,
    external: t`请把贴图和缓冲区嵌入 GLB 文件。`,
    format: t`无法读取此文件，请选择 GLB 2.0 模型。`,
    skin: t`模型中没有可用的蒙皮或骨骼。`,
    clips: t`请检查动画轨道，至少需要一个有名称的待机动作。`,
    read: t`无法读取本地模型，请重新选择 GLB。`,
    save: t`无法保存模型，请检查存储权限和剩余空间，或取消勾选后重试。`,
    remove: t`无法删除本地模型，请检查存储权限后重试。`,
  };
  const labels = { idle: t`待机`, fire: t`开火`, reload: t`换弹`, draw: t`切枪`, inspect: t`检视` };

  async function edit(source: File | Binding) {
    const id = ++ticket.current;
    setBusy(true);
    setError(undefined);
    try {
      if (source instanceof File) {
        const mapping = await inspectRigClips(source);
        if (id === ticket.current) setDraft({ key: weapon, file: source, remembered: false, ...mapping });
      } else {
        const { key, remembered } = source;
        const { file, names } = source.file ? { file: source.file, names: source.names } : await readSavedRig(key);
        const { clips } = await inspectRigClips(file);
        if (id === ticket.current) setDraft({ key, file, names, clips, remembered });
      }
    } catch (e) {
      if (id === ticket.current) setError(e instanceof LocalRigError ? e.code : 'read');
    } finally {
      setBusy(false);
    }
  }

  async function apply({ key, file, names, remembered }: Draft) {
    const id = ++ticket.current;
    setBusy(true);
    setError(undefined);
    let rig: LocalRig | undefined;
    try {
      rig = await loadBoundRig(file, names);
      if (id !== ticket.current) return rig.dispose();
      // Once a transaction starts, finish updating the renderer and menu even
      // if the popover closes. Keep the old rig intact until commit succeeds.
      const info = { key, names, filename: file.name };
      if (remembered) await saveRig(info, file);
      else if (bindings.some(b => b.key === key && b.remembered)) await forgetRig(key);
      if (restoring.current?.key === key) restoring.current = null;
      onRig(key, rig);
      setBindings(list => [{ ...info, file, remembered }, ...list.filter(b => b.key !== key)]);
      setDraft(undefined);
    } catch (e) {
      rig?.dispose();
      if (rig || id === ticket.current) setError(e instanceof LocalRigError ? e.code : remembered ? 'save' : 'remove');
    } finally {
      setBusy(false);
    }
  }

  async function remove({ key, remembered }: Binding) {
    setBusy(true);
    setError(undefined);
    try {
      if (remembered) await forgetRig(key);
      if (restoring.current?.key === key) restoring.current = null;
      onRig(key, null);
      setBindings(list => list.filter(b => b.key !== key));
    } catch {
      setError('remove');
    } finally {
      setBusy(false);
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
      <label className="rig-remember">
        <input type="checkbox" disabled={busy || storage !== 'ready'} checked={draft.remembered}
          onChange={e => {
            setDraft({ ...draft, remembered: e.target.checked });
            setError(undefined);
          }} />
        {t`在此设备上记住`}
      </label>
      {draft.remembered
        ? <p>{t`模型和动作映射保存在此浏览器，下次持有这把武器时自动载入。`}</p>
        : bindings.some(b => b.key === draft.key && b.remembered) &&
          <p>{t`应用后将删除已保存的默认模型，本次选择仅在当前页面使用。`}</p>}
      <div className="rig-actions">
        <button type="button" className="watch-action" disabled={busy}
          onClick={() => { setDraft(undefined); setError(undefined); }}>{t`取消`}</button>
        <button type="button" className="watch-primary" disabled={busy || !draft.names.idle}
          onClick={() => void apply(draft)}>{busy ? t`载入中` : t`应用模型`}</button>
      </div>
    </> : <>
      <p>{t`选择带手臂、武器和待机动画的蒙皮 GLB。默认仅在当前页面使用。`}</p>
      <div>
        <select value={weapon} disabled={busy} aria-label={t`绑定武器`} onChange={e => setWeapon(e.target.value)}>
          {weapons.map(key => <option value={key} key={key}>{weaponName(key)}</option>)}
        </select>
        <label className="watch-primary">
          <FileBox size={16} />{busy || storage === 'pending' ? t`载入中` : t`载入 GLB`}
          <input type="file" accept=".glb" disabled={busy || !weapon || storage === 'pending'} aria-label={t`载入 GLB`}
            onChange={e => {
              const file = e.target.files?.[0];
              if (file) void edit(file);
              e.target.value = '';
            }} />
        </label>
      </div>
      {bindings.map(binding => <div key={binding.key} className="rig-binding" data-saved={binding.remembered || undefined}>
        <span><strong>{weaponName(binding.key)}</strong>
          {binding.remembered && <em>{t`已保存`}</em>} {binding.filename}
          <small>{actions.filter(a => binding.names[a]).map(a => labels[a]).join(' · ')}</small>
          {binding.failed && <span role="alert">{errors.read}</span>}
        </span>
        <button type="button" className="watch-icon" disabled={busy}
          aria-label={t`映射动作` + ' ' + weaponName(binding.key)}
          onClick={() => void edit(binding)}><Pencil size={16} /></button>
        <button type="button" className="watch-icon" disabled={busy}
          aria-label={t`移除模型` + ' ' + weaponName(binding.key)}
          onClick={() => void remove(binding)}><Trash2 size={16} /></button>
      </div>)}
    </>}
    {storage === 'unavailable' && <p role="status">{t`浏览器存储不可用，模型仅在当前页面使用。`}</p>}
    {error && <p role="alert">{errors[error]}</p>}
  </aside>;
}
