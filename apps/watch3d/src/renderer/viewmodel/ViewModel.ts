import {
  AdditiveBlending, Color, DirectionalLight, Group, HemisphereLight, LatheGeometry, Mesh,
  MeshStandardMaterial, PerspectiveCamera, PointLight, Quaternion, Scene, Sprite, SpriteMaterial, Vector2,
} from 'three';
import type { FrameTimeline } from '../../cstv/FrameTimeline';
import { sampleWeaponProbe, type ActorProbes } from '../actorProbes.ts';
import type { MapLighting, SandboxFrame, SandboxPlayer, WeaponView } from '../../types/sandbox';
import { setWeaponCamera } from './camera.ts';
import { category, itemKey } from '../itemKey.ts';
import { disposeTree, paintedTexture } from '../resources.ts';
import { sampleEffects, type RigEffects } from './rigEffects.ts';
import type { LocalRig } from './LocalRig';
import type { RigSelection } from './RigSelection.ts';
import { stickerSunView } from './stickerFinish.ts';
import { sunRoughness } from './equipmentLighting.ts';
import { RigAttachments } from './rigAttachments.ts';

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
  private readonly skin = new Group();
  private readonly local: RigSelection;
  private readonly attachments = new WeakMap<LocalRig, RigAttachments>();
  private readonly flash = new Sprite(new SpriteMaterial({ map: muzzleFlash(),
    color: new Color(4.8, 4.1, 3), blending: AdditiveBlending, depthWrite: false }));
  private readonly fireLight = new PointLight(0xffa258, 0, .92);
  private readonly cases: Mesh[] = [];
  private readonly sunlight = new DirectionalLight(0xffedda, 2.9);
  private readonly edge = new DirectionalLight(0xc3d7ff, 1.75);
  private readonly ambient = new Color();
  private reflection = 1;
  private readonly sky = new HemisphereLight(0xe4eeff, 0xc2a487, 1.43);
  private readonly toView = new Quaternion();

  constructor(rigs: RigSelection) {
    this.local = rigs;
    const key = this.sunlight;
    key.position.set(-4, 6, -1);
    this.edge.position.set(4, 2, -5);
    this.scene.add(this.sky, key, this.edge,
      this.skin, this.fireLight, this.flash);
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

  // The viewmodel stays in camera space. Transform the map light and the
  // reflection probe as the player turns without moving the animated hands.
  lightFromMap(camera: PerspectiveCamera, sun: DirectionalLight, scene: Scene, light: MapLighting | undefined,
    viewer: SandboxPlayer, probes?: ActorProbes) {
    this.toView.copy(camera.quaternion).invert();
    this.sunlight.position.copy(sun.position).normalize().applyQuaternion(this.toView);
    stickerSunView.copy(this.sunlight.position);
    this.sunlight.color.copy(sun.color);
    this.sunlight.intensity = Math.min(sun.intensity * .46, 5);
    sunRoughness.value = light?.sunShadow.min_roughness ?? 0;
    this.sky.position.set(0, 1, 0).applyQuaternion(this.toView);
    this.sky.intensity = 1.43;
    this.edge.intensity = 1.75;
    this.edge.color.set(0xc3d7ff);
    this.reflection = 1;
    if (light) {
      // Use the map's sky and ground chromaticities. Their raw irradiance
      // belongs to the HDR world pass, while the viewmodel is composed later.
      this.sky.color.fromArray(light.skyColor);
      this.sky.groundColor.fromArray(light.groundColor);
      const max = Math.max(...light.skyColor, ...light.groundColor, .001);
      this.sky.color.multiplyScalar(1 / max);
      this.sky.groundColor.multiplyScalar(1 / max);
      const probe = sampleWeaponProbe(probes, viewer);
      if (probe) {
        // The moving player samples the map's diffuse field, not the
        // background sky. Retain a small directional component outdoors.
        this.ambient.fromArray(probe.rgb).multiplyScalar(light.exposure);
        const luma = this.ambient.r * .2126 + this.ambient.g * .7152 + this.ambient.b * .0722;
        const energy = Math.min(1.4, Math.max(.04, luma));
        const direction = .25 * probe.sun;
        this.sky.color.multiplyScalar(energy).lerp(this.ambient, 1 - direction);
        this.sky.groundColor.multiplyScalar(energy).lerp(this.ambient, 1 - direction);
        this.sky.intensity = Math.PI;
        this.sunlight.intensity *= probe.sun;
        this.edge.color.copy(this.ambient);
        this.reflection = Math.min(1.6, energy * 2);
      }
    } else {
      this.sky.color.set(0xe4eeff);
      this.sky.groundColor.set(0xc2a487);
    }
    this.scene.environment = scene.environment;
    this.scene.environmentRotation.setFromQuaternion(this.toView);
  }

  dispose() {
    this.local.clear();
    disposeTree(this.scene);
  }

  update(aspect: number, frame: SandboxFrame, p: SandboxPlayer,
    view: Exclude<WeaponView, 'hidden'>, timeline?: FrameTimeline) {
    const key = itemKey(p.activeWeapon, p.weaponDefIndex);
    // Keep loading while scoped. A missing or pending rig never borrows
    // a previous weapon or the third-person actor's world model.
    const rig = this.local.select(key, p.team, p);
    if (rig && timeline) this.local.prepareNext(p, frame.matchTimeSec, timeline);
    if (this.skin.children[0] !== rig?.model) {
      this.skin.clear();
      if (rig) this.skin.add(rig.model);
    }
    if (!rig || p.isScoped) return false;
    this.scene.scale.x = setWeaponCamera(this.camera, aspect, view, p.viewmodel);
    // This camera-space pass bypasses world exposure. Polished knife
    // blades depend on the probe for most of their visible highlights.
    this.scene.environmentIntensity = (category(key) === 'knife' ? .26 : .06) * this.reflection;
    // Mirror the hands, not the world light or the sticker's incident ray.
    this.sunlight.position.x = stickerSunView.x * this.scene.scale.x;
    let sockets = this.attachments.get(rig);
    if (!sockets) {
      sockets = new RigAttachments(key, rig);
      this.attachments.set(rig, sockets);
    }
    rig.pose(frame, p, timeline);
    this.local.charm?.pose(frame, p, this.toView, timeline);
    this.effects(sockets, sampleEffects(frame, p, timeline), p);
    return true;
  }

  private effects(rig: RigAttachments, m: RigEffects, p: SandboxPlayer) {
    const armed = rig.update(m, p.silenced ?? true, this.flash.position);
    const pistol = rig.pistol;
    this.flash.visible = armed && m.flash > 0;
    this.fireLight.intensity = armed ? m.flash * .28 : 0;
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
      casing.position.copy(rig.port(left));
      casing.position.x += side * age * (1.52 + .29 * variation);
      casing.position.y += age * ((pistol ? 1.24 : 1.42) + .37 * variation - age * 4.905);
      casing.position.z += age * (.16 + .34 * variation);
      casing.scale.y = pistol ? .65 : 1.28;
      casing.rotation.set(1.3 + age * 34, age * 18, variation + age * 22);
    }
  }
}
