import type { LocalRig } from './LocalRig';
import type { SandboxPlayer, TeamSide } from '../../types/sandbox';
import type { FrameTimeline } from '../../cstv/FrameTimeline';
import { itemKey } from '../itemKey.ts';
import { gloveLook, weaponLook } from './lookKey.ts';
import { LookSlot } from './appearance.ts';
import { AppearanceMesh } from './appearanceMesh.ts';
import { parseWorldModel, type WorldModel } from './worldMesh.ts';
import { hostedSources } from './equipment.ts';
import { Compositor } from './compositor.ts';
import { selectVpkFiles } from './vpkSource.ts';
import { ArmSkin } from './armSkin.ts';
import { fetchDefaultRig } from './rigPack.ts';

/** Manual imports belong to the user until removed. The local pack, on the
 * other hand, may contain hundreds of MB of textures and animation data. */
export class RigSelection {
  private readonly manual = new Map<string, LocalRig>();
  private readonly recent = new Map<string, LocalRig>();
  private selected?: string;
  private pending?: AbortController;
  private next?: { key: string; controller: AbortController };
  private sampled?: { at: number; through: number; player: string };
  private readonly load: typeof fetchDefaultRig;
  private folder?: (key: string, signal: AbortSignal) => Promise<LocalRig> | undefined;
  private readonly arms = new ArmSkin((key, signal) => this.read(key, signal));
  private compositor?: Compositor;
  private connecting?: Compositor;
  private localFiles?: File[];
  private readonly worldCache = new Map<string, { model: WorldModel; touched: number }>();
  private readonly worldPending = new Map<string, AbortController>();
  private readonly worldFailed = new Set<string>();
  private worldBytes = 0;

  private readonly readAppearance = async (body: string, signal: AbortSignal, canDecode: (size: number) => boolean) => {
    if (!this.localFiles && !hostedSources) return;
    if (!this.compositor || this.compositor.closed) {
      this.compositor = new Compositor(this.localFiles);
    }
    const bytes = await this.compositor.render(body, signal, 1);
    signal.throwIfAborted();
    if (bytes && canDecode(bytes.byteLength)) return new AppearanceMesh(bytes);
  };
  private readonly finish = new LookSlot('Weapon', this.readAppearance);
  private readonly gloves = new LookSlot('Arms', this.readAppearance);
  private get hasFinishes() { return !!this.compositor || hostedSources; }

  constructor(load = fetchDefaultRig) {
    this.load = load;
  }

  async setVpk(files?: FileList) {
    this.connecting?.dispose();
    this.connecting = undefined;
    const selected = files && selectVpkFiles(files);
    if (selected) {
      const next = new Compositor(selected);
      this.connecting = next;
      try {
        await next.ready;
      } catch (error) {
        next.dispose();
        if (next === this.connecting) this.connecting = undefined;
        throw error;
      }
      if (next !== this.connecting) return;
    }
    this.finish.clear();
    this.gloves.clear();
    this.clearWorld();
    this.sampled = undefined;
    this.compositor?.dispose();
    this.compositor = this.connecting;
    this.localFiles = selected;
    this.connecting = undefined;
  }

  get charm() { return this.finish.charm; }

  /** Returns a cached third-person agent or weapon model, scheduling background
   * composition (lower priority than POV) when not yet cached. */
  worldModel(key?: string, prepare?: (model: WorldModel) => void): WorldModel | undefined {
    if (!key || (!this.localFiles && !hostedSources)) return;
    const now = performance.now();
    const cached = this.worldCache.get(key);
    if (cached) {
      cached.touched = now;
      this.worldCache.delete(key);
      this.worldCache.set(key, cached);
      return cached.model;
    }
    if (this.worldPending.has(key) || this.worldFailed.has(key)) return;
    if (!this.compositor || this.compositor.closed) {
      this.compositor = new Compositor(this.localFiles);
    }
    const controller = new AbortController();
    this.worldPending.set(key, controller);
    void this.compositor.render(key, controller.signal, 0).then(bytes => {
      if (controller.signal.aborted) return;
      this.worldPending.delete(key);
      const model = parseWorldModel(bytes);
      prepare?.(model);
      const budget = 128 * 1024 * 1024;
      const cutoff = performance.now() - 5000;
      for (const [oldKey, entry] of this.worldCache) {
        if (this.worldBytes + model.bytes <= budget) break;
        if (entry.touched > cutoff) continue;
        this.worldBytes -= entry.model.bytes;
        entry.model.dispose();
        this.worldCache.delete(oldKey);
      }
      this.worldCache.set(key, { model, touched: performance.now() });
      this.worldBytes += model.bytes;
    }).catch(error => {
      if (controller.signal.aborted) return;
      this.worldPending.delete(key);
      this.worldFailed.add(key);
      console.warn('Third-person appearance unavailable', error);
    });
  }

  private clearWorld() {
    for (const controller of this.worldPending.values()) controller.abort();
    this.worldPending.clear();
    this.worldFailed.clear();
    for (const entry of this.worldCache.values()) entry.model.dispose();
    this.worldCache.clear();
    this.worldBytes = 0;
  }

  private read(key: string, signal: AbortSignal) {
    return this.folder?.(key, signal) ?? this.load(key, signal);
  }

  setFolder(folder?: RigSelection['folder']) {
    this.cancel();
    this.clearNext();
    this.finish.clear();
    this.gloves.clear();
    this.arms.clear();
    for (const rig of this.recent.values()) rig.dispose();
    this.recent.clear();
    this.folder = folder;
  }

  set(key: string, rig: LocalRig | null) {
    if (this.next?.key === key) this.clearNext();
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
    const wearer = this.hasFinishes && (pack || this.pending) && player;
    this.finish.update(wearer ? weaponLook(wearer) : undefined, pack);
    const equipped = this.gloves.update(wearer ? gloveLook(wearer) : undefined, pack);
    this.arms.update(equipped ? undefined : pack, team);
    // A cross-team sleeve donor may just have restored the original mesh.
    if (equipped) pack!.model.getObjectByName('Arms')!.visible = false;
    return rig;
  }

  // Only inspect this POV's already decoded horizon. A future item never
  // changes the active binding, event feed or timeline.
  prepareNext(player: SandboxPlayer, now: number, timeline: FrameTimeline) {
    const through = Math.min(now + 6, timeline.last?.matchTimeSec ?? now);
    const prior = this.sampled;
    if (prior && prior.player === player.id && Math.abs(now - prior.at) < .4 &&
        Math.abs(through - prior.through) < .4) return;
    this.sampled = { at: now, through, player: player.id };
    let upcoming: SandboxPlayer | undefined;
    timeline.forEachBetween(now, through, frame => {
      if (upcoming) return;
      const p = frame.players.find(q => q.id === player.id);
      if (p?.alive && p.activeWeapon &&
          (p.weaponDefIndex !== player.weaponDefIndex || p.activeWeapon !== player.activeWeapon)) upcoming = p;
    });
    const key = upcoming && itemKey(upcoming.activeWeapon, upcoming.weaponDefIndex);
    if (this.next && this.next.key !== key) this.clearNext();
    if (!upcoming || !key || this.manual.has(key) || key === this.selected) {
      this.finish.prepare();
      return;
    }
    if (!this.next && !this.recent.has(key)) {
      this.next = { key, controller: new AbortController() };
      this.request(key, this.next.controller);
    }
    if (this.hasFinishes) this.finish.prepare(weaponLook(upcoming));
  }

  private clearNext() {
    this.next?.controller.abort();
    this.next = this.sampled = undefined;
    this.finish.prepare();
  }

  private choose(key: string): LocalRig | undefined {
    const manual = this.manual.get(key);
    const cached = this.recent.get(key);
    // Polling the same paused frame must neither refetch nor retry a miss.
    if (this.selected === key) return manual ?? cached;
    this.cancel();
    this.selected = key;
    this.sampled = undefined;
    if (this.next && this.next.key !== key) this.clearNext();
    if (manual) return manual;
    if (cached) {
      this.recent.delete(key);
      this.recent.set(key, cached);
      return cached;
    }
    if (this.next) {
      this.pending = this.next.controller;
      this.next = undefined;
    } else {
      this.pending = new AbortController();
      this.request(key, this.pending);
    }
  }

  private request(key: string, controller: AbortController) {
    const { signal } = controller;
    const request = this.read(key, signal);
    if (!request) {
      if (this.pending === controller) this.pending = undefined;
      if (this.next?.controller === controller) this.next = undefined;
      return;
    }
    void request.then(rig => {
      if (this.pending === controller) this.pending = undefined;
      if (this.next?.controller === controller) this.next = undefined;
      if (!rig) return;
      // The decoder may complete after a switch, a manual import or teardown.
      if (signal.aborted) return rig.dispose();
      this.recent.set(key, rig);
      // Keep a quick switch back to the previous weapon cheap.
      if (this.recent.size > 2) {
        const [oldest, oldRig] = [...this.recent].find(([k]) => k !== this.selected && k !== key)!;
        this.recent.delete(oldest);
        this.arms.release(oldRig);
        oldRig.dispose();
      }
    }).catch(error => {
      if (signal.aborted) return;
      if (this.pending === controller) this.pending = undefined;
      if (this.next?.controller === controller) this.next = undefined;
      console.warn('Could not load viewmodel', key, error);
    });
  }

  private cancel() {
    this.pending?.abort();
    this.pending = undefined;
    this.selected = undefined;
  }

  clear() {
    this.clearWorld();
    this.connecting?.dispose();
    this.compositor?.dispose();
    this.connecting = this.compositor = undefined;
    this.localFiles = undefined;
    this.setFolder();
    for (const rig of this.manual.values()) rig.dispose();
    this.manual.clear();
  }
}
