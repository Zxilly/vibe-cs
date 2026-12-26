import { SkinnedMesh, type Object3D, type Skeleton } from 'three';
import type { TeamSide } from '../../types/sandbox';
import { disposeTree } from '../resources.ts';
import type { LocalRig } from './LocalRig';

type Load = (key: string, signal: AbortSignal) => Promise<LocalRig | undefined> | undefined;
type Skin = { team: TeamSide; root: Object3D; skeleton: Skeleton };
type Template = Skin & { joints: (string | undefined)[] };

// Every weapon on a side has the same arm meshes, weights and textures.
// Read the smallest member of each side only when a cross-team pickup occurs.
const source = { T: 'knife_t', CT: 'healthshot' };

function skin(rig: LocalRig): Skin | undefined {
  const root = rig.model.getObjectByName('Arms');
  if (root?.parent !== rig.model || !rig.model.getObjectByName('ViewmodelRoot')) return;
  const first = root.children[0];
  if (!(first instanceof SkinnedMesh) || root.children.length !== 3) return;
  const skeleton = first.skeleton;
  if (!root.children.every(child => child instanceof SkinnedMesh && child.skeleton === skeleton)) return;
  const bones = skeleton.bones;
  if (bones[0]?.name !== 'arm_root_motion' || !skeleton.getBoneByName('arm_hand_R')) return;
  if (bones.length === 86) return { team: 'T', root, skeleton };
  if (bones.length === 94 && skeleton.getBoneByName('arm_jiggle_hood')) return { team: 'CT', root, skeleton };
}

function takeArms(s: Skin): Template {
  const used = new Set<number>();
  for (const mesh of s.root.children as SkinnedMesh[]) {
    const { skinIndex, skinWeight } = mesh.geometry.attributes;
    for (let i = 0; i < skinIndex.count; i++) {
      for (let j = 0; j < 4; j++) {
        if (skinWeight.getComponent(i, j) > 0) used.add(skinIndex.getComponent(i, j));
      }
    }
  }
  // The two skeletons have different index orders and extra unweighted
  // equipment joints. Keep the donor palette order and inverse binds, but
  // release every reference to its weapon, animation mixer and bone tree.
  const joints = s.skeleton.bones.map((b, i) => used.has(i) ? b.name : undefined);
  s.skeleton.bones = [];
  s.root.removeFromParent();
  s.root.name = 'TeamArms';
  return { ...s, joints };
}

function bind(template: Template, current: Skin) {
  const target = current.skeleton;
  const byName = new Map(target.bones.map((b, i) => [b.name, i]));
  const bones = [];
  for (const [i, name] of template.joints.entries()) {
    const index = name === undefined ? 0 : byName.get(name);
    if (index === undefined) return false;
    if (name !== undefined) {
      const inverse = target.boneInverses[index].elements;
      const expected = template.skeleton.boneInverses[i].elements;
      if (expected.some((value, j) => Math.abs(value - inverse[j]) > .001)) return false;
    }
    bones.push(target.bones[index]);
  }
  template.skeleton.bones = bones;
  current.root.visible = false;
  current.root.parent!.add(template.root);
  return true;
}

/** One visible POV. The weapon's mixer drives both arm skins. Each donor
 * owns only its geometry, textures and palette, never the player's bones. */
export class ArmSkin {
  private readonly load: Load;
  private readonly templates = new Map<TeamSide, Template>();
  private current?: { rig: LocalRig; team: TeamSide };
  private active?: { original: Skin; replacement: Template };
  private pending?: AbortController;

  constructor(load: Load) {
    this.load = load;
  }

  update(rig: LocalRig | undefined, team?: TeamSide) {
    if (this.current?.rig === rig && this.current?.team === team) return;
    this.detach();
    if (!rig || !team) return;
    this.current = { rig, team };
    const original = skin(rig);
    if (!original || original.team === team) return;
    const show = (replacement: Template) => {
      if (bind(replacement, original)) this.active = { original, replacement };
    };
    const cached = this.templates.get(team);
    if (cached) return show(cached);
    const { signal } = this.pending = new AbortController();
    void this.load(source[team], signal)?.then(donor => {
      if (!donor) return;
      try {
        if (signal.aborted) return;
        const arms = skin(donor);
        if (arms?.team !== team) return;
        const replacement = takeArms(arms);
        this.templates.set(team, replacement);
        show(replacement);
      } finally {
        donor.dispose();
      }
    }).catch(error => {
      if (!signal.aborted) console.warn('Could not load team arms', team, error);
    });
  }

  /** Detach before disposing a weapon so its teardown cannot free our skin. */
  release(rig: LocalRig) {
    if (this.current?.rig === rig) this.detach();
  }

  private detach() {
    this.pending?.abort();
    this.pending = undefined;
    this.current = undefined;
    if (!this.active) return;
    const { original, replacement } = this.active;
    replacement.root.removeFromParent();
    replacement.skeleton.bones = [];
    original.root.visible = true;
    this.active = undefined;
  }

  clear() {
    this.detach();
    for (const template of this.templates.values()) disposeTree(template.root);
    this.templates.clear();
  }
}
