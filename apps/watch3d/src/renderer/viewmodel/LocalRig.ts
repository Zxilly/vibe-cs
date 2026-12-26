import {
  AnimationMixer, Light, LoadingManager, SkinnedMesh,
  type AnimationAction, type AnimationClip, type Group,
} from 'three';
import { GLTFLoader } from 'three/addons/loaders/GLTFLoader.js';
import type { SandboxFrame, SandboxPlayer, SandboxWeaponAction } from '../../types/sandbox';
import { disposeTree } from '../resources.ts';

type Action = 'idle' | SandboxWeaponAction['kind'];
type ClipNames = Partial<Record<Action, string>>;
type Failure = 'size' | 'format' | 'external' | 'skin' | 'clips';

export class LocalRigError extends Error {
  readonly code: Failure;

  constructor(code: Failure, cause?: unknown) {
    super(code, { cause });
    this.code = code;
  }
}

const maxSize = 128 * 1024 * 1024;
const branches: Record<Action, RegExp> = {
  idle: /^(idle|rest)$/,
  fire: /^(fire|shoot)$/,
  reload: /^reload$/,
  draw: /^(draw|deploy|equip)$/,
  inspect: /^(inspect|lookat)$/,
};

function clipFor(kind: Action, clips: AnimationClip[], name?: string) {
  if (name) return clips.find(clip => clip.name === name);
  const exact = clips.find(clip => clip.name.toLowerCase() === kind);
  if (exact) return exact;
  // Common DCC prefixes and take numbers, e.g. Armature|draw, ak47_shoot01.
  return clips.find(clip => clip.name.toLowerCase().split(/[^a-z0-9]+/)
    .some(word => branches[kind].test(word.replace(/\d+$/, ''))));
}

// Inspect the GLB before GLTFLoader can start a single resource request.
// Only the BIN chunk may supply buffers and texture images. Even a relative
// URI would be resolved against the watch site, not the user's directory.
function validateGlb(bytes: ArrayBuffer) {
  const view = new DataView(bytes);
  const u32 = (offset: number) => view.getUint32(offset, true);
  if (view.byteLength < 20 || u32(0) !== 0x46546c67 || u32(4) !== 2 ||
      u32(8) !== view.byteLength || u32(16) !== 0x4e4f534a) {
    throw new LocalRigError('format');
  }
  const json = JSON.parse(new TextDecoder().decode(new Uint8Array(bytes, 20, u32(12))));
  for (const ref of [...(json.buffers ?? []), ...(json.images ?? [])]) {
    if ('uri' in ref) throw new LocalRigError('external');
  }
  const bin = 20 + u32(12);
  if (json.asset?.version !== '2.0' || json.buffers?.length !== 1 ||
      u32(bin + 4) !== 0x004e4942 || u32(bin) + bin + 8 !== view.byteLength ||
      json.buffers[0].byteLength > u32(bin)) throw new LocalRigError('format');
  for (const image of json.images ?? []) {
    if (!Number.isInteger(image.bufferView) || !/^image\/(png|jpeg|webp|avif)$/.test(image.mimeType)) {
      throw new LocalRigError('format');
    }
  }
}

/** A self-contained camera-space skin in metres. The imported skeleton,
 * inverse bind matrices and joint curves stay together for the whole take. */
export class LocalRig {
  readonly model: Group;
  readonly clips: readonly Action[];
  private readonly scenes: Group[];
  private readonly mixer: AnimationMixer;
  private readonly actions = new Map<Action, AnimationAction>();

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

    this.mixer = new AnimationMixer(model);
    for (const kind of Object.keys(branches) as Action[]) {
      const clip = clipFor(kind, animations, names[kind]);
      if (!clip) {
        if (kind === 'idle' || names[kind]) throw new LocalRigError('clips');
        continue;
      }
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
  if (file.size > maxSize) throw new LocalRigError('size');
  let scenes: Group[] = [];
  try {
    const bytes = await file.arrayBuffer();
    validateGlb(bytes);
    const manager = new LoadingManager();
    manager.setURLModifier(url => {
      // GLTFLoader creates these object URLs for embedded image bufferViews.
      if (!url.startsWith('blob:')) throw new LocalRigError('external');
      return url;
    });
    const gltf = await new GLTFLoader(manager).parseAsync(bytes, '');
    scenes = gltf.scenes;
    return new LocalRig(gltf.scene, scenes, gltf.animations, names);
  } catch (error) {
    disposeTree(...scenes);
    if (error instanceof LocalRigError) throw error;
    throw new LocalRigError('format', error);
  }
}
