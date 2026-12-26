import type { LocalRig } from './LocalRig';
import { AppearanceMesh } from './appearanceMesh.ts';
import { equipmentCatalog, hostedEquipment, recordedLook } from './equipment.ts';

const endpoint = '/__watch3d-rigs/appearance';
let available: Promise<boolean> | undefined;
export function appearanceAvailable() {
  if (hostedEquipment) return equipmentCatalog('looks').then(() => true, () => false);
  if (typeof location === 'undefined' || !['localhost', '127.0.0.1', '[::1]'].includes(location.hostname)) return;
  return available ??= fetch(endpoint, { credentials: 'omit' }).then(async response =>
    response.ok && response.headers.get('content-type')?.includes('application/json') === true &&
    (await response.json()).available === true).catch(() => false);
}

const meshBudget = 192 * 1024 * 1024;

async function load(body: string, signal: AbortSignal, canDecode: (bytes: number) => boolean) {
  if (hostedEquipment) {
    const bytes = await recordedLook(body, signal, canDecode);
    if (bytes) return new AppearanceMesh(bytes);
    return;
  }
  if (!await appearanceAvailable()) return;
  signal.throwIfAborted();
  const res = await fetch(endpoint, {
    method: 'POST', credentials: 'omit', signal, body, headers: { 'Content-Type': 'application/json' },
  });
  if (res.status === 204) return;
  if (!res.ok || res.headers.get('content-type') !== 'application/octet-stream') {
    throw new Error('Appearance service HTTP ' + res.status);
  }
  const bytes = await res.arrayBuffer();
  signal.throwIfAborted();
  return new AppearanceMesh(bytes);
}

// Cache by economy state, never by the current player or weapon class.
// Keep gloves across weapon switches, but never display the previous owner's
// cosmetics while a different item is being composited.
export class LookSlot {
  private readonly cache = new Map<string, AppearanceMesh>();
  private readonly part: 'Weapon' | 'Arms';
  private readonly read: typeof load;
  private key?: string;
  private pending = new Map<string, AbortController>();
  private ahead?: string;
  private current?: AppearanceMesh;
  private incompatible?: WeakRef<LocalRig>;

  constructor(part: 'Weapon' | 'Arms', read = load) {
    this.part = part;
    this.read = read;
  }

  get charm() { return this.current?.charm; }

  private cancel(key?: string) {
    if (!key) return;
    this.pending.get(key)?.abort();
    this.pending.delete(key);
  }

  // Read one upcoming switch without changing the visible weapon. If its
  // event arrives during the bake, the very same request becomes current.
  prepare(key?: string) {
    if (this.ahead === key) return;
    if (this.ahead !== this.key) this.cancel(this.ahead);
    this.ahead = key;
    if (key && key !== this.key && !this.cache.has(key)) this.request(key);
  }

  private request(key: string) {
    if (this.pending.has(key)) return;
    const controller = new AbortController();
    this.pending.set(key, controller);
    const { signal } = controller;
    const canDecode = (bytes: number) => key === this.key || !this.current || this.current.bytes + bytes <= meshBudget;
    void this.read(key, signal, canDecode).then(look => {
      if (signal.aborted) return look?.dispose();
      this.pending.delete(key);
      if (!look) return;
      const selected = key === this.key;
      if (selected) this.current = look;
      for (const [k, old] of this.cache) {
        // Preserve the visible gun when a large future skin cannot fit.
        const large = old.bytes + look.bytes > meshBudget;
        if (!selected && old === this.current) {
          if (large) return look.dispose();
          continue;
        }
        if (this.part === 'Arms' || large || this.cache.size > 1) {
          old.dispose();
          this.cache.delete(k);
        }
      }
      this.cache.set(key, look);
    }).catch(err => {
      if (signal.aborted) return;
      this.pending.delete(key);
      console.warn('Equipment appearance unavailable', err);
    });
  }

  update(key?: string, rig?: LocalRig) {
    if (this.key !== key) {
      this.cancel(this.key);
      if (key === this.ahead) this.ahead = undefined;
      else this.prepare();
      this.current?.detach();
      this.key = key;
      this.incompatible = undefined;
      this.current = key ? this.cache.get(key) : undefined;
      if (key && this.current) {
        this.cache.delete(key);
        this.cache.set(key, this.current);
      } else if (key) this.request(key);
    }
    if (!rig || !this.current || this.incompatible?.deref() === rig) {
      this.current?.detach();
      return false;
    }
    if (this.current.attach(rig.model, this.part)) return true;
    this.incompatible = new WeakRef(rig);
    return false;
  }

  clear() {
    this.prepare();
    this.update();
    for (const mesh of this.cache.values()) mesh.dispose();
    this.cache.clear();
  }
}
