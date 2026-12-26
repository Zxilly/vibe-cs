import type { SandboxPlayer } from '../../types/sandbox';
import type { LocalRig } from './LocalRig';
import { AppearanceMesh } from './appearanceMesh.ts';

const endpoint = '/__watch3d-rigs/appearance';
let available: Promise<boolean> | undefined;
export function localAppearance() {
  if (typeof location === 'undefined' || !['localhost', '127.0.0.1', '[::1]'].includes(location.hostname)) return;
  return available ??= fetch(endpoint, { credentials: 'omit' }).then(async response =>
    response.ok && response.headers.get('content-type')?.includes('application/json') === true &&
    (await response.json()).available === true).catch(() => false);
}

function paint(kit?: number, seed = 0, wear = 0) {
  return kit ? { kit, seed, wear } : undefined;
}

export function weaponLook(p: SandboxPlayer) {
  if (!p.weaponDefIndex || !(p.paintKit || p.stickers?.length || p.charm)) return;
  return JSON.stringify({
    kind: 'weapon', item: p.weaponDefIndex, paint: paint(p.paintKit, p.paintSeed, p.paintWear),
    stickers: p.stickers ?? [], charm: p.charm,
  });
}

export function gloveLook(p: SandboxPlayer) {
  const g = p.gloves;
  if (!g?.paintKit) return;
  return JSON.stringify({
    kind: 'gloves', item: g.defIndex, agent: p.characterDefIndex ?? (p.team === 'CT' ? 5037 : 5036),
    paint: paint(g.paintKit, g.seed, g.wear),
  });
}

async function load(body: string, signal: AbortSignal) {
  if (!await localAppearance()) return;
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
  private pending?: AbortController;
  private current?: AppearanceMesh;
  private incompatible?: WeakRef<LocalRig>;

  constructor(part: 'Weapon' | 'Arms', read = load) {
    this.part = part;
    this.read = read;
  }

  update(key?: string, rig?: LocalRig) {
    if (this.key !== key) {
      this.pending?.abort();
      this.current?.detach();
      this.key = key;
      this.incompatible = undefined;
      this.current = key ? this.cache.get(key) : undefined;
      if (key && this.current) {
        this.cache.delete(key);
        this.cache.set(key, this.current);
      } else if (key) {
        const { signal } = this.pending = new AbortController();
        void this.read(key, signal).then(look => {
          if (!look) return;
          if (signal.aborted) return look.dispose();
          this.current = look;
          // Two guns for quick-switch, one pair of gloves. A large finish
          // may evict the previous gun even before reaching the count cap.
          for (const [k, old] of this.cache) {
            if (this.part === 'Arms' || old.bytes + look.bytes > 128 * 1024 * 1024 || this.cache.size > 1) {
              old.dispose();
              this.cache.delete(k);
            }
          }
          this.cache.set(key, look);
        }).catch(err => {
          if (!signal.aborted) console.warn('Local appearance unavailable', err);
        });
      }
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
    this.update();
    for (const mesh of this.cache.values()) mesh.dispose();
    this.cache.clear();
  }
}
