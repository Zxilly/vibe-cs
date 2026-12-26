import {
  AdditiveBlending, Color, DirectionalLight, Group, HemisphereLight, LatheGeometry, Mesh,
  MeshStandardMaterial, PerspectiveCamera, PointLight, Scene, Sprite, SpriteMaterial, Vector2, Vector3,
} from 'three';
import type { FrameTimeline } from '../../cstv/FrameTimeline';
import type { SandboxFrame, SandboxPlayer, WeaponView } from '../../types/sandbox';
import { setWeaponCamera } from './camera.ts';
import type { ActorAssets } from '../Operator';
import { itemKey } from '../itemKey.ts';
import { paintedTexture } from '../resources.ts';
import { ViewHands } from './hands.ts';
import { sampleEffects, sampleMotion, type WeaponMotion } from './motion.ts';
import { weaponMicrotexture, WeaponRig } from './weaponRig.ts';
import type { LocalRig } from './LocalRig';
import type { RigSelection } from './RigSelection.ts';
import { RigAttachments } from './rigAttachments.ts';

type Loadout = { right: WeaponRig; left?: WeaponRig };

function place(grip: Group, rig: WeaponRig, m: WeaponMotion, side: number, active: boolean) {
  const blade = rig.kind === 'knife';
  const long = rig.kind === 'rifle';
  // A shoulder-mounted rifle runs nearly parallel to the view axis. Leave
  // breathing room between the front sight and the centre of the screen.
  grip.position.set(side * (long ? .193 : blade ? .174 : .14), long ? -.212 : -.151,
    long ? -.314 : blade ? -.378 : -.393);
  grip.rotation.set(blade ? -.67 : long ? .018 : .047, side * (blade ? .27 : long ? -.004 : .125), side * (blade ? .23 : -.025));
  if (active) {
    grip.position.x += side * m.position.x;
    grip.position.y += m.position.y;
    grip.position.z += m.position.z;
    grip.rotation.x += m.rotation.x;
    grip.rotation.y += side * m.rotation.y;
    grip.rotation.z += side * m.rotation.z;
  }
}

function muzzleFlash() {
  return paintedTexture(256, 256, ctx => {
    ctx.translate(128, 128);
    ctx.globalCompositeOperation = 'lighter';
    const flame = ctx.createRadialGradient(0, 0, 0, 0, 0, 124);
    flame.addColorStop(0, '#ffffff');
    flame.addColorStop(.24, '#ffeac4c8');
    flame.addColorStop(.55, '#ffba7757');
    flame.addColorStop(1, '#ff460000');
    ctx.fillStyle = flame;
    ctx.globalAlpha = .57;
    ctx.fillRect(-128, -128, 256, 256);
    ctx.globalAlpha = 1;
    for (let i = 0; i < 9; i++) {
      ctx.rotate(2.4);
      ctx.save();
      ctx.scale(.42 + Math.sin(i * 7.6) * .26, .135 + (i % 3) * .044);
      ctx.fillRect(0, -128, 128, 256);
      ctx.restore();
    }
  });
}

/** Camera-local pass with independent depth. Pose only depends on the sampled
 * game frame, including when the template arrives while playback is paused. */
export class ViewModel {
  readonly scene = new Scene();
  readonly camera = new PerspectiveCamera(60, 1, .01, 3);
  private readonly standard = new Group();
  private readonly skin = new Group();
  private readonly local: RigSelection;
  private readonly attachments = new WeakMap<LocalRig, RigAttachments>();
  private readonly right = new Group();
  private readonly left = new Group();
  private readonly ejection = new Group();
  private readonly support = new Vector3();
  private readonly bolt = new Vector3();
  private readonly cache = new Map<string, Loadout>();
  private finish?: ReturnType<typeof weaponMicrotexture>;
  private active?: Loadout;
  private hands?: ViewHands;
  private readonly flash = new Sprite(new SpriteMaterial({ map: muzzleFlash(),
    color: new Color(4.8, 4.1, 3), blending: AdditiveBlending, depthWrite: false }));
  private readonly fireLight = new PointLight(0xffa258, 0, .92);
  private readonly cases: Mesh[] = [];

  constructor(rigs: RigSelection) {
    this.local = rigs;
    const key = new DirectionalLight(0xffedda, 2.9);
    key.position.set(-4, 6, -1);
    const edge = new DirectionalLight(0xc3d7ff, 2.05);
    edge.position.set(4, 2, -5);
    this.scene.add(new HemisphereLight(0xe4eeff, 0xc2a487, 1.43), key, edge,
      this.standard, this.skin, this.fireLight, this.flash);
    this.standard.add(this.right, this.left);
    this.left.scale.x = -1;
    // A rolled rim, extractor groove, shoulder and open case mouth.
    const profile = [[0, -16], [4.9, -16], [5, -15], [4, -14.9], [4, -14], [5, -13.5],
      [4.7, 8], [3.7, 11], [3.7, 16], [3.1, 16], [3.1, 11], [4.1, 8], [4.1, -13], [0, -13]];
    const shell = new LatheGeometry(profile.map(([r, y]) => new Vector2(r / 1000, y / 1000)), 16);
    const brass = new MeshStandardMaterial({ color: 0xdb9943, metalness: .55, roughness: .29 });
    for (let i = 0; i < 10; i++) {
      const casing = new Mesh(shell, brass);
      this.cases.push(casing);
      this.scene.add(casing);
    }
  }

  clearLocalRigs() {
    this.local.clear();
  }

  update(assets: ActorAssets, aspect: number, frame: SandboxFrame, p: SandboxPlayer,
    view: Exclude<WeaponView, 'hidden'>, timeline?: FrameTimeline) {
    const key = itemKey(p.activeWeapon, p.weaponDefIndex);
    const rig = this.local.select(key, p.team);
    // Never flash a different set of arms during a first-time GLB decode.
    if (!rig && this.local.loading) return false;
    // Entering a POV mid-scope skips the third-person actor. Start its
    // weapon request now so the first unscoped shot can show the bolt cycle.
    if (p.isScoped) {
      if (!rig) assets.get(key);
      return false;
    }
    this.scene.scale.x = setWeaponCamera(this.camera, aspect, view, p.viewmodel);
    this.standard.visible = !rig;
    if (this.skin.children[0] !== rig?.model) {
      this.skin.clear();
      if (rig) this.skin.add(rig.model);
    }
    if (rig) {
      let sockets = this.attachments.get(rig);
      if (!sockets) {
        sockets = new RigAttachments(key, rig);
        this.attachments.set(rig, sockets);
      }
      rig.pose(frame, p, timeline);
      this.effects(sockets, sampleEffects(frame, p, timeline), frame, p);
      return true;
    }
    let loadout = this.cache.get(key);
    if (!loadout) {
      const asset = assets.get(key);
      if (!asset) return false;
      const finish = this.finish ??= weaponMicrotexture();
      const right = new WeaponRig(key, asset.scene, finish);
      const left = key === 'elite' || key === 'knife_push' ? new WeaponRig(key, asset.scene, finish) : undefined;
      this.right.add(right.model);
      if (left) this.left.add(left.model);
      loadout = { right, left };
      this.cache.set(key, loadout);
    }
    if (this.active !== loadout) {
      if (this.active) {
        this.active.right.model.visible = false;
        if (this.active.left) this.active.left.model.visible = false;
      }
      this.active = loadout;
    }
    if (!this.hands) {
      this.hands = new ViewHands();
      this.standard.add(this.hands.group);
    }
    const { right, left } = loadout;
    const m = sampleMotion(frame, p, timeline);
    const dualShot = left && m.action === 'fire';
    place(this.right, right, m, 1, !dualShot || !m.leftFire);
    right.pose(m, p.silenced ?? true, !dualShot || !m.leftFire);
    if (left) {
      place(this.left, left, m, -1, !dualShot || m.leftFire);
      left.pose(m, true, !dualShot || m.leftFire);
    }
    this.bolt.copy(right.boltTarget);
    this.bolt.z += m.bolt;
    this.support.copy(right.support).multiplyScalar(1 - m.grip - m.charge)
      .addScaledVector(right.magazineGrip, m.grip).addScaledVector(this.bolt, m.charge).add(m.support);
    this.hands.pose(this.right, {
      team: p.team, kind: right.kind, support: this.support,
      gripMix: (key === 'p90' || key === 'bizon' ? 0 : m.grip) + m.charge,
      supportPitch: m.grip * m.magazineTilt,
      release: right.kind === 'grenade' ? 1 : m.release, trigger: m.trigger, rightBolt: m.rightBolt,
      boltTarget: this.bolt, leftGrip: left ? this.left : undefined, leftFire: m.leftFire,
      rightRelease: m.hideItem ? 1 : right.kind === 'grenade' && m.action === 'fire' ? m.release : 0,
    });
    this.effects(right, m, frame, p, timeline);
    return true;
  }

  private effects(rig: WeaponRig | RigAttachments, m: WeaponMotion, frame: SandboxFrame, p: SandboxPlayer,
    timeline?: FrameTimeline) {
    const imported = rig instanceof RigAttachments;
    const armed = !imported || rig.update(m, p.silenced ?? true, this.flash.position);
    const pistol = imported ? rig.pistol : rig.kind === 'pistol';
    this.flash.visible = armed && m.flash > 0;
    this.fireLight.intensity = armed ? m.flash * .49 : 0;
    if (this.flash.visible && !imported) {
      const grip = m.leftFire ? this.left : this.right;
      this.flash.position.copy(rig.muzzle);
      this.flash.position.z -= .036;
      this.flash.position.applyQuaternion(grip.quaternion).add(grip.position);
    }
    if (this.flash.visible) {
      this.fireLight.position.copy(this.flash.position);
      // Light scatters back over the front sight from the expanding gas,
      // above and beside the bore rather than behind the muzzle cap.
      this.fireLight.position.x -= m.leftFire ? -.034 : .034;
      this.fireLight.position.y += .028;
      this.flash.material.rotation = (p.weaponAction?.startTick ?? 0) * .71;
      this.flash.scale.setScalar(.07 + .15 * m.flash);
      this.flash.material.opacity = m.flash;
    }
    for (const [i, casing] of this.cases.entries()) {
      const shot = armed && m.shots[i];
      casing.visible = !!shot;
      if (!shot) continue;
      const { age, seed, left } = shot;
      // Anchor at ejection, so a shell in flight does not follow a reload.
      const side = left ? -1 : 1;
      const variation = Math.sin(seed * 42.13);
      if (imported) {
        casing.position.copy(rig.port(left));
      } else {
        const launch = timeline?.atTime(frame.matchTimeSec - age);
        const owner = launch?.players.find(v => v.id === p.id);
        const wrist = this.ejection;
        place(wrist, rig, launch && owner ? sampleMotion(launch, owner) : m, side, true);
        casing.position.copy(rig.port);
        casing.position.x *= side;
        casing.position.applyQuaternion(wrist.quaternion).add(wrist.position);
      }
      casing.position.x += side * age * (1.52 + .29 * variation);
      casing.position.y += age * ((pistol ? 1.24 : 1.42) + .37 * variation - age * 4.905);
      casing.position.z += age * (.16 + .34 * variation);
      casing.scale.y = pistol ? .65 : 1.28;
      casing.rotation.set(1.3 + age * 34, age * 18, variation + age * 22);
    }
  }
}
