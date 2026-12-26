import {
  Euler, Group, Matrix4, Mesh, MeshStandardMaterial, Quaternion, Vector3,
  type Object3D,
} from 'three';
import type { TeamSide } from '../../types/sandbox';
import { clothTexture, cuffGeometry, gloveGeometry, sleeveGeometry } from './handsGeometry.ts';

export interface HandPose {
  team: TeamSide;
  kind: 'pistol' | 'rifle' | 'knife' | 'grenade' | 'bomb';
  /** Support contact in weapon-local metres, including magazine travel. */
  support: Vector3;
  gripMix?: number;
  supportPitch?: number;
  release?: number;
  trigger?: number;
  rightBolt?: number;
  boltTarget?: Vector3;
  leftGrip?: Object3D;
  leftFire?: boolean;
  rightRelease?: number;
}

const rear = new Vector3(0, 0, 1);
const pitchAxis = new Vector3(1, 0, 0);
const foregrip = new Quaternion().setFromRotationMatrix(new Matrix4().makeBasis(
  new Vector3(0, 1, 0), new Vector3(0, 0, -1), new Vector3(-1, 0, 0)));
const vertical = new Quaternion();
const guard = new Quaternion().setFromEuler(new Euler(.09, -.53, .62));
const bolt = new Quaternion().setFromEuler(new Euler(-.32, .2, -1.04));

class Arm {
  readonly hand: Mesh;
  private readonly cuff: Mesh;
  private readonly sleeve: Mesh;
  private readonly upperSleeve: Mesh;
  private readonly shoulder: Vector3;
  private readonly pole: Vector3;
  private readonly wrist: Vector3;
  private readonly elbow = new Vector3();
  private readonly axis = new Vector3();
  private readonly bend = new Vector3();

  constructor(side: number, group: Group, glove: Mesh, cuff: Mesh, sleeve: Mesh) {
    this.hand = glove;
    this.hand.name = side > 0 ? 'right-hand' : 'left-hand';
    this.hand.scale.x = side;
    this.cuff = cuff;
    this.sleeve = sleeve;
    this.shoulder = new Vector3(side * .185, -.245, .03);
    this.pole = new Vector3(side > 0 ? .76 : -.35, -1, 0);
    this.wrist = new Vector3(side * .018, -.018, .046);
    this.upperSleeve = sleeve.clone();
    sleeve.name = side > 0 ? 'right-forearm' : 'left-forearm';
    group.add(this.hand, cuff, sleeve, this.upperSleeve);
  }

  solve(brace = 0) {
    const { axis, bend, shoulder, elbow, hand, cuff, sleeve } = this;
    const wrist = cuff.position.copy(this.wrist).applyQuaternion(hand.quaternion).add(hand.position);
    // A shouldered rifle turns the torso and brings the support shoulder
    // forward. Without this the long reach locks the elbow in extension.
    if (hand.scale.x < 0) shoulder.set(-.185 + .065 * brace, -.245, .03 - .095 * brace);
    // Two-bone solution with an outward elbow pole. Preserve the hand contact
    // even at full extension on a long rifle or during a magazine change.
    axis.subVectors(shoulder, wrist);
    const length = Math.max(.041, axis.length());
    axis.normalize();
    const forearm = Math.max(.30, length * .47);
    const upper = Math.max(.34, length * .53);
    const reach = (length * length + forearm * forearm - upper * upper) / (2 * length);
    const offset = Math.sqrt(Math.max(0, forearm * forearm - reach * reach));
    // Tuck the support elbow below the rifle. Release it gradually as the
    // hand leaves the forend, including on a backwards seek into the reload.
    bend.copy(this.pole);
    bend.x += .35 * brace;
    bend.addScaledVector(axis, -axis.dot(bend)).normalize();
    elbow.copy(wrist).addScaledVector(axis, reach).addScaledVector(bend, offset);
    axis.subVectors(elbow, wrist);
    cuff.quaternion.setFromUnitVectors(rear, axis.normalize());
    sleeve.position.copy(wrist);
    sleeve.quaternion.copy(cuff.quaternion);
    sleeve.scale.set(.93, .94, forearm / .30);
    // The elbow is in view when a rifle is lifted to inspect its receiver.
    // Continue the fabric all the way back to the shoulder in those poses.
    const upperSleeve = this.upperSleeve;
    upperSleeve.position.copy(shoulder);
    upperSleeve.quaternion.setFromUnitVectors(rear, axis.subVectors(elbow, shoulder).normalize());
    upperSleeve.scale.set(1.1, 1.1, upper / .30);
  }
}

/** Camera-space rig. Its group and the weapon grip have the same parent. */
export class ViewHands {
  readonly group = new Group();
  private readonly left: Arm;
  private readonly right: Arm;
  private readonly cloth: MeshStandardMaterial;
  private readonly leather: MeshStandardMaterial;
  private readonly hold = new Vector3();
  private readonly guardPoint = new Vector3();
  private readonly poseRotation = new Quaternion();

  constructor() {
    const grain = clothTexture(true), twill = clothTexture();
    const leather = this.leather = new MeshStandardMaterial({ vertexColors: true, map: grain, roughness: .56,
      bumpMap: grain, bumpScale: .00028 });
    this.cloth = new MeshStandardMaterial({ vertexColors: true, map: twill, roughness: .87,
      bumpMap: twill, bumpScale: .00034 });
    const hand = new Mesh(gloveGeometry(), leather);
    const cuff = new Mesh(cuffGeometry(), leather);
    const sleeve = new Mesh(sleeveGeometry(), this.cloth);
    this.right = new Arm(1, this.group, hand, cuff, sleeve);
    this.left = new Arm(-1, this.group, hand.clone(), cuff.clone(), sleeve.clone());
  }

  pose(grip: Object3D, options: HandPose) {
    const { kind, team, trigger = 0, gripMix = 0, release = 0, support, rightBolt = 0, boltTarget,
      leftGrip, leftFire, rightRelease = 0 } = options;
    this.cloth.color.setHex(team === 'CT' ? 0x757b8d : 0x9b8462);
    this.leather.color.setHex(team === 'CT' ? 0xcac6ff : 0xffe69f);
    const gun = kind === 'rifle' || kind === 'pistol';
    const r = this.right.hand, l = this.left.hand;
    r.position.copy(grip.position);
    r.quaternion.copy(grip.quaternion);
    if (rightBolt && boltTarget) {
      r.position.addScaledVector(this.hold.copy(boltTarget).applyQuaternion(grip.quaternion), rightBolt);
      r.quaternion.multiply(this.poseRotation.identity().slerp(bolt, rightBolt));
    }
    const squeeze = leftFire && leftGrip ? 0 : trigger;
    const weights = r.morphTargetInfluences!;
    const onTrigger = gun ? (1 - rightBolt) * (1 - rightRelease) : 0;
    weights[0] = onTrigger * (1 - squeeze);
    weights[1] = onTrigger * squeeze;
    weights[2] = rightRelease;
    this.right.solve();
    const left = l.morphTargetInfluences!;
    left[0] = leftGrip && gun ? (leftFire ? 1 - trigger : 1) : 0;
    left[1] = leftGrip && gun && leftFire ? trigger : 0;
    if (leftGrip) {
      l.position.copy(leftGrip.position);
      l.quaternion.copy(leftGrip.quaternion);
      left[2] = 0;
      this.left.solve();
      return;
    }
    const open = kind === 'knife' ? 1 : release;
    this.hold.copy(support);
    if (kind === 'pistol') {
      // The second hand cups the outside of the firing hand on a pistol.
      this.hold.x -= .011 * (1 - gripMix);
      this.hold.y -= .013 * (1 - gripMix);
      this.hold.z -= .018 * (1 - gripMix);
    }
    l.position.copy(this.hold).applyQuaternion(grip.quaternion).add(grip.position);
    l.quaternion.copy(kind === 'rifle' ? foregrip : vertical).slerp(vertical, gripMix);
    if (options.supportPitch) {
      l.quaternion.premultiply(this.poseRotation.setFromAxisAngle(pitchAxis, options.supportPitch));
    }
    l.quaternion.premultiply(grip.quaternion);
    if (kind === 'knife') {
      // Let the knife guard follow body motion without following blade flips.
      this.guardPoint.set(-.168, -.164, -.408).addScaledVector(grip.position, .12);
      l.position.copy(this.guardPoint);
    }
    l.quaternion.slerp(guard, open);
    // Open the fingers around the thicker handguard so the fingertips stay
    // on the far side of the receiver. Tighten again around a magazine.
    const brace = kind === 'rifle' ? (1 - gripMix) * (1 - open) : 0;
    left[2] = open + .26 * brace;
    this.left.solve(brace);
  }
}
