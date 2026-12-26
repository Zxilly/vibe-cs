import {
  DataTexture, Group, LinearFilter, LinearMipmapLinearFilter, Mesh, MeshStandardMaterial,
  Quaternion, RepeatWrapping, Vector3,
} from 'three';
import { category } from '../itemKey.ts';
import type { HandPose } from './hands.ts';
import type { WeaponMotion } from './motion.ts';
import { partition } from './partition.ts';

const inch = .0254;
const hinge = new Vector3(1, 0, 0).applyAxisAngle(new Vector3(0, 1, 0), .55);

// The actor meshes carry only a base colour. Use a microfinish for the
// close camera, packed as height (R) and roughness (G) in linear space.
export function weaponMicrotexture() {
  const size = 128, data = new Uint8Array(size * size * 4);
  let seed = 819;
  for (let y = 0; y < size; y++) {
    const brush = 14 * Math.sin(y * 21 * Math.PI / 64);
    for (let x = 0; x < size; x++) {
      seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
      const i = 4 * (x + y * size);
      const grain = seed >>> 25;
      data[i] = 58 + grain + brush;
      data[i + 1] = 220 + brush - (grain >> 1);
      data[i + 3] = 255;
    }
  }
  const finish = new DataTexture(data, size, size);
  finish.wrapS = finish.wrapT = RepeatWrapping;
  finish.repeat.set(6, 6);
  finish.generateMipmaps = true;
  finish.anisotropy = 4;
  finish.minFilter = LinearMipmapLinearFilter;
  finish.magFilter = LinearFilter;
  finish.needsUpdate = true;
  return finish;
}

type XYZ = [number, number, number];
const anchors: Record<string, XYZ> = {
  ak47: [12, 56, 3.66], awp: [12, 56.8, 3.7], ssg08: [12, 56.9, 3.62],
  m4a1_silencer: [12.1, 56.3, 3.94], m4a1: [12.1, 56.2, 3.66],
  mac10: [12.4, 56.1, 3.66], mp7: [14.4, 56.8, 3.94], mag7: [11.5, 56.2, 3.66],
  elite: [21.8, 58.65, 1.65], usp_silencer: [19.1, 55.5, 1.68],
  cz75a: [19.45, 55.35, 1.65], tec9: [19.9, 55.9, 1.65], deagle: [20, 55.7, 1.65],
  knife_butterfly: [2.22, 45.35, 12.68], knife_karambit: [2.45, 46.25, 12.08],
  knife_widowmaker: [2.45, 46.25, 12.08], knife_push: [1.86, 46.05, 12.78],
  molotov: [4.2, 47.4, 12.2], c4: [21.3, 54.3, .6],
};

export class WeaponRig {
  readonly model = new Group();
  readonly kind: HandPose['kind'];
  readonly support = new Vector3();
  readonly magazineGrip = new Vector3();
  private readonly magContact = new Vector3();
  readonly boltTarget = new Vector3();
  private readonly boltAxis = new Vector3();
  private readonly handleOffset = new Vector3();
  readonly muzzle = new Vector3();
  readonly port = new Vector3();
  private readonly magazine = new Group();
  private readonly bolt = new Group();
  private readonly suppressor = new Group();
  private readonly blade = new Group();
  private readonly handle = new Group();
  private readonly pinOffset = new Vector3();
  private readonly magPivot = new Vector3();
  private readonly barrel: number;
  private readonly bareBarrel: number;

  constructor(key: string, template: Group, finish?: DataTexture) {
    const item = category(key);
    this.kind = item === 'pistol' || item === 'knife' ? item
      : item === 'c4' ? 'bomb' : item === 'throwable' ? 'grenade' : 'rifle';
    const pistol = this.kind === 'pistol';
    const knife = this.kind === 'knife';
    const [x, y, z] = anchors[key] ?? (pistol ? [19.8, 55.6, 1.65]
      : knife ? [1.7, 45.6, 12.48] : this.kind === 'grenade' ? [2.35, 46.2, 12.32] : [12.25, 56.25, 3.7]);
    // +X forward in the export becomes -Z in the camera. Place the grip
    // between the middle two fingers, independently of the actor hand tag.
    const rotation = new Quaternion().setFromAxisAngle(new Vector3(0, 1, 0), Math.PI / 2);
    if (knife || this.kind === 'grenade') {
      const reverse = key === 'knife_karambit' || key === 'knife_widowmaker';
      const shaft = reverse ? new Vector3(-.08, .68, -.73) : new Vector3(-.25, .77, -.59);
      const vertical = new Vector3(0, reverse ? -1 : 1, 0);
      rotation.premultiply(new Quaternion().setFromUnitVectors(shaft.normalize(), vertical));
      if (knife) rotation.premultiply(new Quaternion().setFromAxisAngle(new Vector3(0, 1, 0), .55));
    }
    const point = (a: number, b: number, c: number) =>
      new Vector3(a - x, b - y, c - z).multiplyScalar(inch).applyQuaternion(rotation);
    this.blade.position.copy(point(4.04, 47.94, 11.93));
    this.handle.position.copy(point(3.3, 47.94, 11.85));
    this.pinOffset.subVectors(this.handle.position, this.blade.position);
    const parents = { body: this.model, magazine: this.magazine, bolt: this.bolt,
      suppressor: this.suppressor, blade: this.blade, handle: this.handle };
    let first = true;
    const muzzle = new Vector3();
    let barrel = 0;
    template.traverse(node => {
      if (!(node instanceof Mesh)) return;
      const parts = partition(first ? key : '', node.geometry);
      let material = node.material;
      if (finish && material instanceof MeshStandardMaterial && !material.transparent
          && (pistol || knife || this.kind === 'rifle')) {
        material = material.clone();
        material.metalness = knife ? .38 : .23;
        material.roughness = knife ? .54 : .69;
        material.roughnessMap = material.bumpMap = finish;
        material.bumpScale = .00011;
      }
      for (const [name, geometry] of parts) {
        const parent = parents[name];
        const mesh = new Mesh(geometry, material);
        mesh.scale.setScalar(inch);
        mesh.quaternion.copy(rotation);
        if (first && !knife) {
          const p = geometry.getAttribute('position'), idx = geometry.index!;
          let front = -Infinity, bottom = Infinity, top = -Infinity;
          for (let i = 0; i < idx.count; i++) {
            const j = idx.getX(i);
            if (p.getX(j) > front) {
              front = p.getX(j);
              if (front > muzzle.x) muzzle.fromBufferAttribute(p, j);
            }
            bottom = Math.min(bottom, p.getY(j));
            top = Math.max(top, p.getY(j));
          }
          if (name !== 'suppressor') barrel = Math.max(front, barrel);
          if (name === 'magazine') {
            // Grip the exposed end. Tilt an AK box around the feed lips.
            let sum = 0, count = 0;
            for (let i = 0; i < idx.count; i++) {
              const j = idx.getX(i);
              if (p.getY(j) < bottom + 1.8) { sum += p.getX(j); count++; }
            }
            if (key === 'p90') {
              this.magContact.copy(point(9.5, 60.2, z));
              this.magPivot.copy(point(front, 59.9, z));
            } else {
              this.magContact.copy(point(sum / count, bottom + (pistol ? -.72 : 1.2), z));
              this.magPivot.copy(point(sum / count, top, z));
            }
            parent.position.copy(this.magPivot);
          }
        }
        mesh.position.copy(point(0, 0, 0)).sub(parent.position);
        parent.add(mesh);
      }
      first = false;
    });
    this.model.add(this.magazine, this.bolt, this.suppressor, this.blade, this.handle);
    this.muzzle.copy(point(muzzle.x, muzzle.y, z));
    this.barrel = this.muzzle.z;
    this.bareBarrel = (x - barrel) * inch;
    this.port.set(.024, this.muzzle.y, pistol ? -.029 : -.108);
    if (key === 'awp' || key === 'ssg08') {
      this.boltAxis.copy(point(0, key === 'awp' ? 60.3 : 60.45, z));
      this.boltAxis.z = 0;
      this.handleOffset.set(.065, -.028, -.071);
    } else if (key === 'ak47') {
      // The projecting knob is forward of the ejection port on the carrier.
      this.handleOffset.set(.044, .101, -.223);
    } else this.handleOffset.set(.028, this.muzzle.y, -.11);
    this.boltTarget.addVectors(this.boltAxis, this.handleOffset);
    if (this.kind === 'rifle') {
      const pump = key === 'nova' || key === 'sawedoff';
      this.support.set(0, pump ? .046 : key === 'ak47' ? .071 : .06,
        pump ? -.326 : Math.max(-.277, this.barrel + .085));
      if (pump || key === 'xm1014') this.magContact.set(0, .01, -.088);
    }
    if (this.kind === 'bomb') this.support.set(-.148, 0, 0);
    if (this.kind === 'grenade') this.support.set(-.102, .023, -.088);
    this.magazineGrip.copy(this.magContact);
  }

  pose(m: WeaponMotion, silenced: boolean, firingSide = true) {
    this.model.visible = !m.hideItem;
    this.suppressor.visible = silenced;
    this.muzzle.z = silenced ? this.barrel : this.bareBarrel;
    const travel = firingSide ? m.bolt : 0;
    // Lift and unlock a manual action about the bore before drawing it
    // back. The wrist follows the same arc as the knob.
    this.bolt.rotation.z = this.boltAxis.y ? .86 * Math.min(1, travel / .016) : 0;
    this.bolt.position.copy(this.boltAxis).applyQuaternion(this.bolt.quaternion).negate().add(this.boltAxis);
    this.bolt.position.z = travel;
    this.boltTarget.copy(this.handleOffset).applyQuaternion(this.bolt.quaternion).add(this.boltAxis);
    this.magazine.position.copy(this.magPivot).add(m.magazine);
    this.magazine.rotation.x = m.magazineTilt;
    // The sampled support-hand path already contains the slide translation.
    this.magazineGrip.subVectors(this.magContact, this.magPivot)
      .applyQuaternion(this.magazine.quaternion).add(this.magPivot);
    // The free handle swings around the tang while the blade rolls over
    // the knuckles. Both pivots return to the open pose after a full cycle.
    const turn = Math.PI * 2 * m.butterfly;
    this.blade.quaternion.setFromAxisAngle(hinge, turn);
    this.handle.position.copy(this.pinOffset).applyQuaternion(this.blade.quaternion).add(this.blade.position);
    this.handle.quaternion.setFromAxisAngle(hinge, turn * 2);
  }
}
