import {
  AnimationClip, AnimationMixer, Light, LoadingManager, SkinnedMesh,
  type AnimationAction, type Group,
} from 'three';
import { GLTFLoader } from 'three/addons/loaders/GLTFLoader.js';
import type { FrameTimeline } from '../../cstv/FrameTimeline';
import type { SandboxFrame, SandboxPlayer, SandboxWeaponAction } from '../../types/sandbox';
import { disposeTree } from '../resources.ts';
import { leftPistol } from './rigEffects.ts';

export type RigAction = 'idle' | SandboxWeaponAction['kind'];
/** Omit an action for automatic matching, or pass '' to disable it explicitly. */
export type ClipNames = Partial<Record<RigAction, string>>;
type Failure = 'size' | 'format' | 'external' | 'skin' | 'clips';

export class LocalRigError extends Error {
  readonly code: Failure;

  constructor(code: Failure, cause?: unknown) {
    super(code, { cause });
    this.code = code;
  }
}

const maxSize = 128 * 1024 * 1024;
const branches: Record<RigAction, RegExp> = {
  idle: /^(idle|rest)$/,
  fire: /^(fire|shoot)$/,
  reload: /^reload$/,
  draw: /^(draw|deploy|equip)$/,
  inspect: /^(inspect|lookat)$/,
};

const kinds = Object.keys(branches) as RigAction[];

// Prefer the main take over modifiers even when the GLB stores them first.
const preferred: Record<RigAction, string[]> = {
  idle: ['idle', 'rest'],
  fire: ['fire', 'shoot', 'shoot_right', 'fire_light_hit', 'fire_throw_overhand', 'fire_plant', 'fire_inject'],
  reload: ['reload'],
  draw: ['draw', 'deploy', 'equip'],
  inspect: ['inspect', 'lookat', 'lookat01'],
};

function clipFor(kind: RigAction, clips: string[]) {
  for (const primary of preferred[kind]) {
    const exact = clips.find(name => name.toLowerCase() === primary);
    if (exact) return exact;
  }
  // Common DCC prefixes and take numbers, e.g. Armature|draw, ak47_shoot01.
  return clips.find(name => name.toLowerCase().split(/[^a-z0-9]+/)
    .some(word => branches[kind].test(word.replace(/\d+$/, ''))));
}

// Optional takes are driven only by observations in the recording. Unmarked
// cosmetic alternates remain available for explicit selection in the menu.
const variants: Record<RigAction, string[]> = {
  idle: ['idle_slide_back', 'idle_leftempty', 'idle_leftrightempty'],
  draw: ['draw_silenced'],
  inspect: ['lookat01_draw'],
  reload: ['reload_empty', 'empty_reload'],
  fire: ['shoot_left', 'shoot_leftlast', 'shoot_rightlast', 'shoot_empty', 'shoot_alt',
    'light_hit2', 'light_miss', 'heavy_hit', 'heavy_miss',
    'pullpin', 'throwcharge_high', 'throwcharge_mid', 'throwcharge_low', 'throw_underhand'],
};

function earlier(timeline: FrameTimeline | undefined, frame: SandboxFrame, p: SandboxPlayer, tick: number) {
  if (!timeline?.first || tick < timeline.first.tick || tick > frame.tick) return;
  const sample = timeline.atTick(tick);
  if (!sample || sample.score.roundNumber !== frame.score.roundNumber || tick - sample.tick > frame.tickRate / 4) return;
  return sample.players.find(q => q.id === p.id && q.alive && q.activeWeapon === p.activeWeapon &&
    q.weaponDefIndex === p.weaponDefIndex);
}

function smooth(x: number) {
  const t = Math.max(0, Math.min(1, x));
  return t * t * (3 - 2 * t);
}

interface Sample {
  action: AnimationAction;
  time: number;
  weight: number;
}

function bindings(clips: string[], requested: ClipNames = {}) {
  // Three caches one mixer action per clip. Reserve explicit bindings first
  // so the automatic pass never shares that action's weight or time.
  const available = new Set(clips);
  const names: ClipNames = {};
  for (const kind of kinds) {
    const name = requested[kind];
    if (!name) continue;
    if (!available.delete(name)) throw new LocalRigError('clips');
    names[kind] = name;
  }
  for (const kind of kinds) {
    if (requested[kind] !== undefined) continue;
    const name = clipFor(kind, [...available]);
    if (!name) continue;
    available.delete(name);
    names[kind] = name;
  }
  return names;
}

// Inspect the GLB before GLTFLoader can start a single resource request.
// Only the BIN chunk may supply buffers and texture images. Even a relative
// URI would be resolved against the watch site, not the user's directory.
async function validateGlb(file: File, metadataOnly: boolean) {
  if (file.size > maxSize) throw new LocalRigError('size');
  const initial = await (metadataOnly ? file.slice(0, 20) : file).arrayBuffer();
  const view = new DataView(initial);
  const u32 = (offset: number) => view.getUint32(offset, true);
  if (view.byteLength < 20 || u32(0) !== 0x46546c67 || u32(4) !== 2 ||
      u32(8) !== file.size || u32(16) !== 0x4e4f534a) {
    throw new LocalRigError('format');
  }
  const bin = 20 + u32(12);
  if (bin % 4 || bin + 8 > file.size) throw new LocalRigError('format');
  const bytes = metadataOnly ? await file.slice(0, bin + 8).arrayBuffer() : initial;
  const chunk = new DataView(bytes, bin, 8);
  const length = chunk.getUint32(0, true);
  const json = JSON.parse(new TextDecoder().decode(new Uint8Array(bytes, 20, u32(12))));
  for (const ref of [...(json.buffers ?? []), ...(json.images ?? [])]) {
    if ('uri' in ref) throw new LocalRigError('external');
  }
  if (json.asset?.version !== '2.0' || json.buffers?.length !== 1 ||
      chunk.getUint32(4, true) !== 0x004e4942 || length + bin + 8 !== file.size ||
      json.buffers[0].byteLength > length) throw new LocalRigError('format');
  for (const image of json.images ?? []) {
    if (!Number.isInteger(image.bufferView) || !/^image\/(png|jpeg|webp|avif)$/.test(image.mimeType)) {
      throw new LocalRigError('format');
    }
  }
  const animations = json.animations ?? [];
  if (!Array.isArray(animations)) throw new LocalRigError('format');
  const indices = new Map<string, number>();
  for (const [index, { name }] of animations.entries()) {
    if (name === undefined) continue;
    if (typeof name !== 'string') throw new LocalRigError('format');
    if (name.trim() && !indices.has(name)) indices.set(name, index);
  }
  return { bytes, indices };
}

/** Read the JSON and BIN header only, leaving meshes and images on disk. */
export async function inspectRigClips(file: File): Promise<{ clips: string[]; names: ClipNames }> {
  try {
    const { indices } = await validateGlb(file, true);
    const clips = [...indices.keys()];
    if (!clips.length) throw new LocalRigError('clips');
    return { clips, names: bindings(clips) };
  } catch (error) {
    if (error instanceof LocalRigError) throw error;
    throw new LocalRigError('format', error);
  }
}

/** A self-contained camera-space skin in metres. The imported skeleton,
 * inverse bind matrices and joint curves stay together for the whole take. */
export class LocalRig {
  readonly model: Group;
  readonly clips: readonly RigAction[];
  private readonly scenes: Group[];
  private readonly mixer: AnimationMixer;
  private readonly actions = new Map<RigAction, AnimationAction>();
  private readonly alternates = new Map<string, AnimationAction>();
  private readonly repeats = new Map<AnimationAction, AnimationAction>();

  constructor(model: Group, scenes: Group[], animations: AnimationClip[], names: ClipNames) {
    this.model = model;
    this.scenes = scenes;
    let skin = false;
    model.traverse(node => {
      if (node instanceof Light) node.visible = false;
      if (!(node instanceof SkinnedMesh)) return;
      const { skinIndex, skinWeight } = node.geometry.attributes;
      if (!node.skeleton?.bones.length || !skinIndex || !skinWeight) throw new LocalRigError('skin');
      // An animated wrist can enter the view from outside the rest bounds.
      node.frustumCulled = false;
      skin = true;
    });
    if (!skin) throw new LocalRigError('skin');

    const selected = bindings(animations.map(clip => clip.name), names);
    if (!selected.idle) throw new LocalRigError('clips');
    this.mixer = new AnimationMixer(model);
    const reserved = new Set(Object.values(selected));
    for (const kind of kinds) {
      const name = selected[kind];
      if (!name) continue;
      const clip = animations.find(clip => clip.name === name)!;
      if (!clip.tracks.length || !Number.isFinite(clip.duration) ||
          (kind !== 'idle' && clip.duration <= 0) || !clip.validate()) throw new LocalRigError('clips');
      this.actions.set(kind, this.mixer.clipAction(clip).play());
      if (names[kind] !== undefined) continue;
      for (const variant of variants[kind]) {
        const take = animations.find(a => a.name.toLowerCase() === variant && !reserved.has(a.name));
        if (take && take.duration > 0 && Number.isFinite(take.duration) && take.validate()) {
          this.alternates.set(variant, this.mixer.clipAction(take).play());
        }
      }
    }
    this.clips = [...this.actions.keys()];
  }

  private idle(p: SandboxPlayer) {
    const alt = this.alternates;
    const empty = p.ammo === 0 ? alt.get('idle_leftrightempty') ?? alt.get('idle_slide_back')
      : p.ammo === 1 ? alt.get('idle_leftempty') : undefined;
    return empty ?? this.actions.get('idle')!;
  }

  private variant(event: SandboxWeaponAction, p: SandboxPlayer, frame: SandboxFrame, timeline?: FrameTimeline) {
    const alt = this.alternates;
    const before = () => earlier(timeline, frame, p, event.startTick - 1);
    if (event.kind === 'reload') {
      const empty = alt.get('reload_empty') ?? alt.get('empty_reload');
      if (empty && (before()?.ammo ?? p.ammo) === 0) return empty;
      return;
    }
    if (event.kind === 'draw') return p.silenced !== false ? alt.get('draw_silenced') : undefined;
    if (event.kind === 'inspect') {
      const transition = alt.get('lookat01_draw');
      const draw = transition && before()?.weaponAction;
      if (draw?.kind !== 'draw') return;
      const duration = this.actions.get('draw')?.getClip().duration ?? 0;
      if (event.startTick < (draw.endTick ?? draw.startTick + frame.tickRate * duration)) return transition;
      return;
    }
    switch (event.variant) {
      case 200: return alt.get('pullpin');
      case 201: {
        const buttons = p.buttons ?? 0;
        return alt.get(buttons & 2048 ? buttons & 1 ? 'throwcharge_mid' : 'throwcharge_low' : 'throwcharge_high')
          ?? alt.get('pullpin');
      }
      case 202: {
        const buttons = before()?.buttons ?? p.buttons ?? 0;
        return buttons & 2048 && !(buttons & 1) ? alt.get('throw_underhand') : undefined;
      }
      case 501: return alt.get('light_miss') ?? alt.get('light_hit2');
      case 502: return alt.get('heavy_hit') ?? alt.get('heavy_miss');
      case 503: return alt.get('heavy_miss') ?? alt.get('heavy_hit');
    }
    if (alt.has('shoot_left') && leftPistol(event, p.ammo)) {
      if (p.ammo === 1 && alt.has('shoot_leftlast')) return alt.get('shoot_leftlast');
      return alt.get('shoot_left');
    }
    if (event.variant === 101 && alt.has('shoot_alt')) return alt.get('shoot_alt');
    if (p.ammo === 0) return alt.get('shoot_rightlast') ?? alt.get('shoot_empty');
  }

  private sample(frame: SandboxFrame, p: SandboxPlayer, event: SandboxWeaponAction, time: number,
    timeline?: FrameTimeline): Sample | undefined {
    const rate = frame.tickRate;
    const age = time - event.startTick / rate;
    if (age < 0) return;
    const action = this.variant(event, p, frame, timeline) ?? this.actions.get(event.kind);
    if (!action) return;
    const length = action.getClip().duration;
    // Keep the pin pulled until the actual throw. The charge is a loop,
    // whereas pullpin itself must stop at the final authored key.
    if (action === this.alternates.get('pullpin')) return { action, time: Math.min(age, length), weight: 1 };
    if (event.variant === 201 && action !== this.actions.get('fire')) return { action, time: age % length, weight: 1 };
    const duration = event.endTick !== undefined && event.endTick > event.startTick
      ? (event.endTick - event.startTick) / rate : length;
    if (age >= duration) return;
    // The return signal normally arrives during the authored lowering
    // gesture. Preserve that tail instead of snapping the weapon to idle.
    const recovery = event.variant === 1001 ? .84 : .12;
    const cancelAge = event.cancelTick === undefined || (event.variant === 1001 &&
      (event.cancelTick - event.startTick) / rate >= duration - recovery)
      ? 0 : Math.max(0, time - event.cancelTick / rate);
    const weight = (1 - smooth(cancelAge / recovery)) * smooth((duration - age) / Math.min(.08, duration * .2));
    return { action, time: length * (age - cancelAge) / duration, weight };
  }

  // Two consecutive rounds fired can overlap within the same authored take.
  // Give the outgoing shot a separate time cursor, sharing its keyframes.
  private repeat(action: AnimationAction) {
    let copy = this.repeats.get(action);
    if (!copy) {
      const clip = action.getClip();
      copy = this.mixer.clipAction(new AnimationClip(clip.name, clip.duration, clip.tracks)).play();
      this.repeats.set(action, copy);
    }
    return copy;
  }

  pose(frame: SandboxFrame, player: SandboxPlayer, timeline?: FrameTimeline) {
    const { matchTimeSec: time, tickRate } = frame;
    let event = player.weaponAction;
    if (player.isPlanting && player.activeWeapon === 'c4' && timeline) {
      // Arming is a pawn state, not a weapon_fire event. A cancelled attempt
      // must not bleed into a later plant, even when seeking directly to it.
      let startTick: number | undefined;
      timeline.forEachBetween(time - 4, time, f => {
        const planting = f.score.roundNumber === frame.score.roundNumber &&
          f.players.some(p => p.id === player.id && p.alive && p.activeWeapon === 'c4' && p.isPlanting);
        startTick = planting ? startTick ?? f.tick : undefined;
      });
      event = { kind: 'fire', startTick: startTick ?? frame.tick };
    }
    const idle = this.idle(player);
    const period = idle.getClip().duration;
    idle.time = period > 0 ? time % period : 0;
    for (const action of this.actions.values()) action.weight = 0;
    for (const action of this.alternates.values()) action.weight = 0;
    for (const action of this.repeats.values()) action.weight = 0;
    idle.weight = 1;
    if (event && frame.tick >= event.startTick) {
      const now = this.sample(frame, player, event, time, timeline);
      const age = time - event.startTick / tickRate;
      if (now) {
        const fade = event.kind === 'fire' ? .032 : .14;
        const prev = event.kind !== 'draw' && age < fade && earlier(timeline, frame, player, event.startTick - 1);
        if (prev && prev.weaponAction && prev.weaponAction.startTick < event.startTick) {
          const prior = this.sample(frame, prev, prev.weaponAction, event.startTick / tickRate, timeline);
          if (prior && prior.weight > 0) {
            const outgoing = prior.action === now.action ? this.repeat(prior.action) : prior.action;
            const mix = smooth(age / fade);
            outgoing.time = prior.time;
            outgoing.weight = prior.weight * (1 - mix);
            idle.weight -= outgoing.weight;
            now.weight *= mix;
          }
        }
        now.action.time = now.time;
        now.action.weight = now.weight;
        idle.weight -= now.weight;
      }
    }
    // Sampling at absolute times avoids carrying mixer clock, loop counts
    // or crossfade state across seeks, round boundaries and repeated shots.
    this.mixer.update(0);
  }

  dispose() {
    this.mixer.stopAllAction();
    this.mixer.uncacheRoot(this.model);
    this.actions.clear();
    this.alternates.clear();
    this.repeats.clear();
    disposeTree(...this.scenes);
    this.scenes.length = 0;
  }
}

export async function loadLocalRig(file: File, names: ClipNames = {}): Promise<LocalRig> {
  let scenes: Group[] = [];
  try {
    const { bytes, indices } = await validateGlb(file, false);
    const manager = new LoadingManager();
    manager.setURLModifier(url => {
      // GLTFLoader creates these object URLs for embedded image bufferViews.
      if (!url.startsWith('blob:')) throw new LocalRigError('external');
      return url;
    });
    const gltf = await new GLTFLoader(manager).parseAsync(bytes, '');
    scenes = gltf.scenes;
    // GLTFLoader assigns animation_N to unnamed takes. A real authored
    // name may coincide with that generated label, so use the GLB indices.
    const animations = Array.from(indices.values(), index => gltf.animations[index]);
    return new LocalRig(gltf.scene, scenes, animations, names);
  } catch (error) {
    disposeTree(...scenes);
    if (error instanceof LocalRigError) throw error;
    throw new LocalRigError('format', error);
  }
}
