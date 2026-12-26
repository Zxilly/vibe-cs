import type { LocalRig } from './LocalRig';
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

  constructor(load = fetchDefaultRig) {
    this.load = load;
  }

  get loading() { return this.pending !== undefined; }

  setFolder(folder?: RigSelection['folder']) {
    this.cancel();
    for (const rig of this.recent.values()) rig.dispose();
    this.recent.clear();
    this.folder = folder;
  }

  set(key: string, rig: LocalRig | null) {
    if (this.selected === key) this.cancel();
    this.manual.get(key)?.dispose();
    this.manual.delete(key);
    if (rig) {
      this.recent.get(key)?.dispose();
      this.recent.delete(key);
      this.manual.set(key, rig);
    }
  }

  select(key: string): LocalRig | undefined {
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
    const request = this.folder?.(key, signal) ?? this.load(key, signal);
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
