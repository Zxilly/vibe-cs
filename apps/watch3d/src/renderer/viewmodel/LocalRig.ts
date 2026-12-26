import {
  AnimationMixer, Light, LoadingManager, SkinnedMesh,
  type AnimationAction, type AnimationClip, type Group,
} from 'three';
import { GLTFLoader } from 'three/addons/loaders/GLTFLoader.js';
import type { SandboxFrame, SandboxPlayer, SandboxWeaponAction } from '../../types/sandbox';
import { disposeTree } from '../resources.ts';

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

function clipFor(kind: RigAction, clips: string[]) {
  const exact = clips.find(name => name.toLowerCase() === kind);
  if (exact) return exact;
  // Common DCC prefixes and take numbers, e.g. Armature|draw, ak47_shoot01.
  return clips.find(name => name.toLowerCase().split(/[^a-z0-9]+/)
    .some(word => branches[kind].test(word.replace(/\d+$/, ''))));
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
    for (const kind of kinds) {
      const name = selected[kind];
      if (!name) continue;
      const clip = animations.find(clip => clip.name === name)!;
      if (!clip.tracks.length || !Number.isFinite(clip.duration) ||
          (kind !== 'idle' && clip.duration <= 0) || !clip.validate()) throw new LocalRigError('clips');
      this.actions.set(kind, this.mixer.clipAction(clip).play());
    }
    this.clips = [...this.actions.keys()];
  }

  pose(frame: SandboxFrame, player: SandboxPlayer) {
    const { matchTimeSec: time, tickRate } = frame;
    const event = player.weaponAction;
    const idle = this.actions.get('idle')!;
    const period = idle.getClip().duration;
    idle.time = period > 0 ? time % period : 0;
    for (const action of this.actions.values()) action.weight = 0;
    idle.weight = 1;
    const action = event && this.actions.get(event.kind);
    if (event && action && frame.tick >= event.startTick) {
      const age = time - event.startTick / tickRate;
      const length = action.getClip().duration;
      // Reload and equip are synchronised to the recorded attack unlock.
      const duration = event.endTick && event.endTick > event.startTick
        ? (event.endTick - event.startTick) / tickRate : length;
      if (age >= 0 && age < duration) {
        const cancelAge = event.cancelTick === undefined ? 0 : time - event.cancelTick / tickRate;
        const fade = Math.min(1, Math.max(0, cancelAge / .12));
        action.time = length * age / duration;
        action.weight = 1 - fade;
        idle.weight = fade;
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
