import type { LocalRig } from './LocalRig';
import type { SandboxPlayer, TeamSide } from '../../types/sandbox';
import { gloveLook, localAppearance, LookSlot, weaponLook } from './appearance.ts';
import { ArmSkin } from './armSkin.ts';
import { fetchDefaultRig } from './rigPack.ts';

/** Manual imports belong to the user until removed. The local pack, on the
 * other hand, may contain hundreds of MB of textures and animation data. */
export class RigSelection {
  private readonly manual = new Map<string, LocalRig>();
  private readonly recent = new Map<string, LocalRig>();
  private selected?: string;
  private pending?: AbortController;
  private readonly load: typeof fetchDefaultRig;
  private folder?: (key: string, signal: AbortSignal) => Promise<LocalRig> | undefined;
  private readonly arms = new ArmSkin((key, signal) => this.read(key, signal));
  private readonly finish = new LookSlot('Weapon');
  private readonly gloves = new LookSlot('Arms');
  private native = false;

  constructor(load = fetchDefaultRig) {
    this.load = load;
    void localAppearance()?.then(available => { this.native = available; });
  }

  private read(key: string, signal: AbortSignal) {
    return this.folder?.(key, signal) ?? this.load(key, signal);
  }

  setFolder(folder?: RigSelection['folder']) {
    this.cancel();
    this.finish.clear();
    this.gloves.clear();
    this.arms.clear();
    for (const rig of this.recent.values()) rig.dispose();
    this.recent.clear();
    this.folder = folder;
  }

  set(key: string, rig: LocalRig | null) {
    if (this.selected === key) {
      this.cancel();
      this.finish.update();
      this.gloves.update();
    }
    this.manual.get(key)?.dispose();
    this.manual.delete(key);
    if (rig) {
      const cached = this.recent.get(key);
      if (cached) {
        this.arms.release(cached);
        cached.dispose();
      }
      this.recent.delete(key);
      this.manual.set(key, rig);
    }
  }

  select(key: string, team?: TeamSide, player?: SandboxPlayer): LocalRig | undefined {
    const rig = this.choose(key);
    // A standalone import is the user's complete rig and stays untouched.
    const pack = this.manual.has(key) ? undefined : rig;
    const wearer = this.native && (pack || this.pending) && player;
    this.finish.update(wearer ? weaponLook(wearer) : undefined, pack);
    const equipped = this.gloves.update(wearer ? gloveLook(wearer) : undefined, pack);
    this.arms.update(equipped ? undefined : pack, team);
    // A cross-team sleeve donor may just have restored the original mesh.
    if (equipped) pack!.model.getObjectByName('Arms')!.visible = false;
    return rig;
  }

  private choose(key: string): LocalRig | undefined {
    const manual = this.manual.get(key);
    const cached = this.recent.get(key);
    // Polling the same paused frame must neither refetch nor retry a miss.
    if (this.selected === key) return manual ?? cached;
    this.cancel();
    this.selected = key;
    if (manual) return manual;
    if (cached) {
      this.recent.delete(key);
      this.recent.set(key, cached);
      return cached;
    }
    const { signal } = this.pending = new AbortController();
    const request = this.read(key, signal);
    if (!request) {
      this.pending = undefined;
      return;
    }
    void request.then(rig => {
      if (!signal.aborted) this.pending = undefined;
      if (!rig) return;
      // The decoder may complete after a switch, a manual import or teardown.
      if (signal.aborted) return rig.dispose();
      this.recent.set(key, rig);
      // Keep a quick switch back to the previous weapon cheap.
      if (this.recent.size > 2) {
        const [oldest, oldRig] = this.recent.entries().next().value!;
        this.recent.delete(oldest);
        this.arms.release(oldRig);
        oldRig.dispose();
      }
    }).catch(error => {
      if (signal.aborted) return;
      this.pending = undefined;
      console.warn('Could not load viewmodel', key, error);
    });
  }

  private cancel() {
    this.pending?.abort();
    this.pending = undefined;
    this.selected = undefined;
  }

  clear() {
    this.setFolder();
    for (const rig of this.manual.values()) rig.dispose();
    this.manual.clear();
  }
}
