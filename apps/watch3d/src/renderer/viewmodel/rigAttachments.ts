import { SkinnedMesh, Vector3, type Object3D } from 'three';
import { category } from '../itemKey.ts';
import type { LocalRig } from './LocalRig';
import type { RigEffects } from './rigEffects';

type Attachment = { bone: Object3D; point: Vector3 };

// These rigs don't have muzzle sockets. Their weapon vertices are rigidly
// weighted and +X points down the bore in the mesh's bind space. Find the
// barrel's end once, separately from the suppressor and the other pistol.
function muzzle(weapon: Object3D, name: string): Attachment | undefined {
  let front = -Infinity;
  let result: Attachment | undefined;
  weapon.traverse(mesh => {
    if (!(mesh instanceof SkinnedMesh)) return;
    const joint = mesh.skeleton.bones.findIndex(bone => bone.name === name);
    if (joint < 0) return;
    const { position, skinIndex } = mesh.geometry.attributes;
    let index = -1;
    for (let i = 0; i < position.count; i++) {
      if (skinIndex.getX(i) !== joint || position.getX(i) <= front) continue;
      front = position.getX(i);
      index = i;
    }
    if (index < 0) return;
    const point = new Vector3().fromBufferAttribute(position, index);
    point.x += .65;
    point.applyMatrix4(mesh.bindMatrix).applyMatrix4(mesh.skeleton.boneInverses[joint]);
    result = { bone: mesh.skeleton.bones[joint], point };
  });
  return result;
}

/** The pack includes a complete camera-space transform. Keep the skin and
 * PBR materials intact, including on manual imports of individual files. */
export class RigAttachments {
  readonly pistol: boolean;
  private readonly model: Object3D;
  private readonly weapon?: Object3D;
  private readonly right?: Attachment;
  private readonly left?: Attachment;
  private readonly suppressor?: Attachment;
  private readonly rightPort = new Vector3();
  private readonly leftPort = new Vector3();

  constructor(key: string, rig: LocalRig) {
    const kind = category(key);
    this.pistol = kind === 'pistol';
    this.model = rig.model;
    const weapon = rig.model.getObjectByName('Weapon');
    // Arbitrary user-authored GLBs may follow other naming conventions.
    if (!weapon || !rig.model.getObjectByName('ViewmodelRoot')) return;
    this.weapon = weapon;
    if (!kind || kind === 'knife' || kind === 'throwable' || kind === 'c4') return;
    this.right = muzzle(weapon, key === 'elite' ? 'wpn_weapon_r' : 'wpn_weapon_offset');
    if (key === 'elite') this.left = muzzle(weapon, 'wpn_weapon_l');
    if (key === 'usp_silencer' || key === 'm4a1_silencer') this.suppressor = muzzle(weapon, 'wpn_silencer');
    // Cache the receiver in the authored rest pose. A casing already in
    // flight must not jump with the next shot, reload or seek.
    if (this.right) this.model.worldToLocal(this.right.bone.getWorldPosition(this.rightPort));
    if (this.left) this.model.worldToLocal(this.left.bone.getWorldPosition(this.leftPort));
    for (const port of [this.rightPort, this.leftPort]) {
      port.x += port === this.leftPort ? -.017 : .017;
      port.y += this.pistol ? .012 : 0;
      port.z -= this.pistol ? 0 : .066;
    }
  }

  update(effects: RigEffects, silenced: boolean, flash: Vector3) {
    const equipped = this.model.getObjectByName('EquippedWeapon');
    if (this.weapon) this.weapon.visible = !equipped && !effects.hideItem;
    if (equipped) equipped.visible = !effects.hideItem;
    // Suppressor vertices share a draw call with the barrel. Hiding the
    // joint's Object3D does not remove its contribution to the skin.
    if (this.suppressor) this.suppressor.bone.scale.setScalar(silenced ? 1 : .0001);
    const tip = effects.leftFire ? this.left : silenced && this.suppressor ? this.suppressor : this.right;
    if (tip && effects.flash > 0) {
      tip.bone.localToWorld(flash.copy(tip.point));
      this.model.worldToLocal(flash);
    }
    return !!tip;
  }

  port(left: boolean) {
    return left ? this.leftPort : this.rightPort;
  }
}
