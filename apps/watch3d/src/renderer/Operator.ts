import {
  BoxGeometry, BufferGeometry, CapsuleGeometry, Color, ConeGeometry, DoubleSide, Float32BufferAttribute, Group, MathUtils, Mesh,
  MeshBasicMaterial, MeshStandardMaterial, Object3D, RingGeometry, SphereGeometry, Vector3,
} from 'three';
import { GLTFLoader } from 'three/addons/loaders/GLTFLoader.js';
import type { SandboxPlayer } from '../types/sandbox';
import type { MapTransform } from './coords';
import { HeldItem } from './HeldItem';
import { weaponName } from './weaponName';
import { LABEL_HEIGHT, type LabelAnchor } from './labelLayout';
import { disposeTree } from './resources';
import { ACTOR_SHADOW_LAYER } from './quality';
import type { RigSelection } from './viewmodel/RigSelection';
import type { WorldModel } from './viewmodel/worldMesh';
import { worldAgentLook, worldWeaponLook } from './viewmodel/lookKey';

export const TEAM = { CT: '#3b82f6', T: '#f59e0b' };
export const TEAM_LAYER = { CT: 5, T: 6 };
const OUTLINE_COLOR = { CT: new Color(TEAM.CT), T: new Color(TEAM.T) };
const SELECTED_COLOR = new Color(0xffffff);

type XYZ = [number, number, number];
interface Asset {
  path: string;
  min: XYZ;
  max: XYZ;
  dimensions: XYZ;
  hand: XYZ;
}

interface Model {
  min: XYZ;
  max: XYZ;
  dimensions: XYZ;
  hand: XYZ;
  scene: Group;
}

function prepareWorldAgent(model: WorldModel) {
  model.scene.traverse(node => {
    if (node instanceof Mesh) prepareAgent(node, model);
  });
}

// One shared relative morph for baked standing meshes. Lower the torso as a
// unit, keeping feet fixed and bending the knees forward at mid-leg height.
function crouchDelta(asset: Pick<Asset, 'min' | 'dimensions'>, y: number, out: Vector3) {
  const unit = asset.dimensions[2] / 72;
  const height = (y - asset.min[2]) / unit;
  const leg = MathUtils.clamp((height - 4) / 32, 0, 1);
  return out.set(9 * unit * Math.sin(leg * Math.PI), -18 * unit * leg, 0);
}

function prepareAgent(mesh: Mesh, asset: Pick<Asset, 'min' | 'dimensions'>) {
  const geometry = mesh.geometry;
  if (!geometry.morphAttributes.position) {
    const position = geometry.attributes.position;
    const delta = new Float32BufferAttribute(new Float32Array(position.count * 3), 3);
    const offset = new Vector3();
    for (let i = 0; i < position.count; i++) {
      crouchDelta(asset, position.getY(i), offset);
      delta.setXYZ(i, offset.x, offset.y, offset.z);
    }
    geometry.morphTargetsRelative = true;
    geometry.morphAttributes.position = [delta];
    geometry.computeBoundingBox();
    geometry.computeBoundingSphere();
  }
  mesh.updateMorphTargets();
}

// The overlay owns both templates and clones. Dispose them together so closing
// an ImageBitmap never invalidates another overlay using the same URL.
export class ActorAssets {
  private readonly loader = new GLTFLoader();
  private readonly available = new Map<string, Asset>();
  private readonly models = new Map<string, Model>();
  private disposed = false;

  constructor() {
    void this.readManifest().catch(error => console.warn('Actor manifest unavailable', error));
  }

  private async readManifest() {
    const response = await fetch('/actors/manifest.json');
    if (!response.ok) throw new Error(`HTTP ${response.status}`);
    const entries: Record<string, Asset> = await response.json();
    if (this.disposed) return;
    for (const [key, asset] of Object.entries(entries)) {
      const folder = key === 'ct' || key === 't' ? '' : 'weapons/';
      if (!/^[a-z0-9_]+$/.test(key) || asset.path !== `/actors/${folder}${key}.glb` ||
          ![asset.min, asset.max, asset.hand, asset.dimensions].every(v =>
            Array.isArray(v) && v.length === 3 && v.every(Number.isFinite)) || asset.dimensions[2] <= 0) continue;
      this.available.set(key, asset);
    }
    this.get('ct');
    this.get('t');
  }

  get(key: string) {
    const asset = this.available.get(key);
    if (asset) {
      this.available.delete(key);
      void this.load(key, asset).catch(error => console.warn(`Cannot load ${asset.path}`, error));
    }
    return this.models.get(key);
  }

  private async load(key: string, asset: Asset) {
    const { scene } = await this.loader.loadAsync(asset.path);
    if (this.disposed) return disposeTree(scene);
    if (!scene.getObjectByName('hand')) {
      disposeTree(scene);
      throw new Error('Missing hand attachment');
    }
    scene.traverse(node => {
      if (!(node instanceof Mesh)) return;
      node.castShadow = node.receiveShadow = true;
      node.layers.enable(ACTOR_SHADOW_LAYER);
      if (key === 'ct' || key === 't') prepareAgent(node, asset);
    });
    this.models.set(key, { ...asset, scene });
  }

  release() {
    this.disposed = true;
    const templates = Array.from(this.models.values(), model => model.scene);
    this.models.clear();
    this.available.clear();
    return templates;
  }
}

class AgentBody {
  readonly scene: Group;
  readonly hand = new Vector3();
  private readonly marker: Vector3;
  private readonly offset: Vector3;
  private readonly poses: number[][] = [];

  constructor(private readonly model: Model) {
    this.scene = model.scene.clone();
    this.scene.scale.setScalar(72 / model.dimensions[2]);
    this.marker = this.scene.getObjectByName('hand')!.position;
    this.offset = crouchDelta(model, model.hand[2], new Vector3());
    this.scene.traverse(node => {
      if (node instanceof Mesh && node.morphTargetInfluences) this.poses.push(node.morphTargetInfluences);
    });
  }

  pose(alive: boolean, duck: number) {
    const { min, max, hand } = this.model;
    const scale = this.scene.scale.x;
    for (const weights of this.poses) weights[0] = alive ? duck : 0;
    this.scene.rotation.z = alive ? 0 : Math.PI / 2;
    this.marker.set(hand[0], hand[2], -hand[1]).addScaledVector(this.offset, alive ? duck : 0);
    if (alive) {
      this.scene.position.set(0, -min[2] * scale, 0);
      this.hand.copy(this.marker).multiplyScalar(scale).add(this.scene.position);
    } else {
      // After rotating onto the back, local +X is vertical.
      this.scene.position.set((min[2] + max[2]) * .5 * scale, -min[0] * scale, 0);
    }
  }
}

export function ring(inner: number, outer: number) {
  const mesh = new Mesh(new RingGeometry(inner, outer, 64),
    new MeshBasicMaterial({ side: DoubleSide, transparent: true, depthWrite: false }));
  mesh.rotation.x = -Math.PI / 2;
  mesh.position.y = 3;
  return mesh;
}

class Tag extends Object3D implements LabelAnchor {
  anchorX = 0;
  anchorY = 0;
  footX = 0;
  footY = 0;
  dx = 0;
  dy = 0;
  important = false;
  placed = false;
  private readonly element = document.createElement('div');
  private readonly plate = document.createElement('div');
  private readonly marker = document.createElement('i');
  private readonly stem = document.createElement('i');
  private readonly title = document.createElement('div');
  private readonly hp = document.createElement('div');
  private readonly badge = document.createElement('span');
  private readonly level = document.createElement('span');
  private mode: 'hidden' | 'marker' | 'plate' | 'both' = 'hidden';
  private lastX = NaN;
  private lastY = NaN;
  private lastDx = NaN;
  private lastDy = NaN;
  private lastWidth = 0;
  private lastName = '';
  private lastWeapon = '';
  private lastBadge = '';
  private lastLevel = '';
  private lastTeam = '';
  private lastHealth = -1;

  constructor() {
    super();
    this.element.style.cssText = 'position:absolute;top:0;left:0;width:0;height:0;pointer-events:none;user-select:none';
    this.plate.style.cssText = `position:absolute;height:${LABEL_HEIGHT}px;box-sizing:border-box;padding:3px 7px;
      color:#f1f1f1;background:rgba(16,17,20,.82);border:1px solid rgba(255,255,255,.12);
      border-radius:6px;
      font:500 10px/13px Inter,system-ui,sans-serif;white-space:nowrap;pointer-events:none;
      box-shadow:0 4px 14px rgba(0,0,0,.45)`;
    this.title.style.cssText = 'overflow:hidden;text-overflow:ellipsis';
    this.badge.style.cssText = 'float:right;color:#f87171;font-size:9px;font-weight:600;margin-left:4px';
    this.level.style.cssText = 'float:left;color:#d4d9e3;font-size:10px;margin-right:5px';
    const track = document.createElement('div');
    track.style.cssText = 'background:rgba(255,255,255,.14);height:2px;margin-top:3px;border-radius:2px;overflow:hidden';
    this.hp.style.cssText = 'background:var(--team);height:100%;transform-origin:left';
    track.append(this.hp);
    this.stem.style.cssText = 'position:absolute;transform-origin:left center;height:1px;background:rgba(255,255,255,.52)';
    this.marker.style.cssText = 'position:absolute;left:-4px;top:-4px;width:8px;height:8px;box-sizing:border-box;' +
      'border:1px solid white;border-radius:50%;background:var(--team);box-shadow:0 0 0 1.5px #13151a,0 1px 4px #000b';
    this.plate.append(this.level, this.badge, this.title, track);
    this.element.append(this.stem, this.plate, this.marker);
  }

  hide() {
    if (this.mode === 'hidden') return;
    this.mode = 'hidden';
    this.element.hidden = true;
  }

  place(container: HTMLElement, width: number, wide: boolean) {
    const { anchorX, anchorY, dx, dy, placed } = this;
    const mode = !placed ? 'marker' : wide ? 'both' : 'plate';
    if (this.mode !== mode) {
      if (this.mode === 'hidden') {
        if (!this.element.parentNode) container.append(this.element);
        this.element.hidden = false;
      }
      this.marker.hidden = mode === 'plate';
      this.plate.hidden = this.stem.hidden = !placed;
      this.mode = mode;
    }
    if (this.lastX !== anchorX || this.lastY !== anchorY) {
      this.lastX = anchorX;
      this.lastY = anchorY;
      this.element.style.transform = `translate(${anchorX}px,${anchorY}px)`;
    }
    if (!placed || (width === this.lastWidth && dx === this.lastDx && dy === this.lastDy)) return;
    this.lastDx = dx;
    this.lastDy = dy;
    if (this.lastWidth !== width) {
      this.lastWidth = width;
      this.plate.style.width = `${width}px`;
    }
    this.plate.style.transform = `translate(${dx - width / 2}px,${dy - LABEL_HEIGHT / 2}px)`;
    const edge = Math.min((width / 2) / Math.abs(dx), (LABEL_HEIGHT / 2) / Math.abs(dy));
    this.stem.style.width = `${Math.hypot(dx, dy) * (1 - edge)}px`;
    this.stem.style.transform = `rotate(${Math.atan2(dy, dx)}rad)`;
  }

  sync(player: SandboxPlayer, floor: string, compact: boolean) {
    const badge = player.isPlanting ? 'PLANT' : player.isDefusing ? 'DEFUSE' : player.hasBomb ? 'C4' : '';
    const item = compact || (badge && floor) || (badge && /^(weapon_)?c4$/i.test(player.activeWeapon))
      ? '' : player.activeWeapon;
    if (this.lastName !== player.name || this.lastWeapon !== item) {
      this.lastName = player.name;
      this.lastWeapon = item;
      const weapon = weaponName(item);
      this.title.textContent = weapon ? `${player.name} · ${weapon}` : player.name;
    }
    this.important = !!badge;
    if (this.lastBadge !== badge) this.badge.textContent = this.lastBadge = badge;
    if (this.lastLevel !== floor) this.level.textContent = this.lastLevel = floor;
    if (this.lastTeam !== player.team) {
      this.lastTeam = player.team;
      this.element.style.setProperty('--team', TEAM[player.team]);
    }
    if (this.lastHealth !== player.health) {
      this.lastHealth = player.health;
      this.hp.style.transform = `scaleX(${MathUtils.clamp(player.health / 100, 0, 1)})`;
    }
  }
}

export class Operator extends Group {
  readonly tag = new Tag();
  private readonly suit = new MeshStandardMaterial({ roughness: .84 });
  private readonly gear = new MeshStandardMaterial({ roughness: .73 });
  private readonly standing = new Group();
  private readonly upper = new Group();
  private readonly ct = new Group();
  private readonly t = new Group();
  private readonly aim = new Group();
  private readonly item = new HeldItem();
  private readonly legs: { thigh: Mesh; shin: Mesh; x: number }[] = [];
  private readonly bodies = new Map<string, AgentBody>();
  private customBody?: { key: string; model: WorldModel; body: AgentBody };
  private silhouette?: Group;
  private maskLayer = 0;
  private selected = false;
  private lastDuck = 0;
  private readonly pulse = ring(43, 50);
  private readonly base = ring(28, 35);
  private readonly vision = new Mesh(new ConeGeometry(1, 1, 24, 1, true)
    .translate(0, -0.5, 0).rotateZ(Math.PI / 2), new MeshBasicMaterial({
      transparent: true, depthWrite: false, side: DoubleSide,
    }));

  constructor() {
    super();
    const dark = new MeshStandardMaterial({ color: 0x222832, roughness: .68 });
    const lens = new MeshStandardMaterial({ color: 0x668793, roughness: .24 });
    const cloth = new MeshStandardMaterial({ color: 0xb87b4e, roughness: .93 });
    const part = (parent: Group, geometry: BufferGeometry, material: MeshStandardMaterial,
      x: number, y: number, z: number) => {
      const mesh = new Mesh(geometry, material);
      mesh.position.set(x, y, z);
      mesh.castShadow = mesh.receiveShadow = true;
      parent.add(mesh);
      return mesh;
    };
    this.standing.add(this.upper);
    this.upper.add(this.ct, this.t, this.aim);
    // Upper-body origin is the eye. Head and helmet both top out at eye + 8.
    part(this.upper, new CapsuleGeometry(8, 12, 4, 10).scale(.83, 1, 1.2), this.suit, 0, -20, 0);
    part(this.upper, new BoxGeometry(14, 15, 18), this.gear, 0, -19, 0);
    part(this.upper, new BoxGeometry(14, 4, 18), dark, 0, -29, 0);
    part(this.upper, new SphereGeometry(8, 16, 12).scale(.86, 1, .82), dark, 2, 0, 0);
    part(this.ct, new SphereGeometry(8, 16, 8, 0, 2 * Math.PI, 0, Math.PI / 2), this.gear, 1, 0, 0);
    part(this.ct, new BoxGeometry(3, 3.6, 12), lens, 8, 0, 0);
    part(this.ct, new BoxGeometry(5, 17, 14), this.gear, -9, -18, 0);
    part(this.t, new BoxGeometry(2, 2.7, 9), cloth, 8, 0, 0);
    part(this.t, new SphereGeometry(8, 12, 8).scale(1, .48, 1.07), cloth, 1, -7, 0);
    for (const sign of [-1, 1]) {
      const x = sign * 4, z = sign * 5;
      part(this.standing, new BoxGeometry(11, 5, 7), dark, x, 2.5, z);
      const shin = part(this.standing, new BoxGeometry(7, 1, 7), this.gear, x, 0, z);
      const thigh = part(this.standing, new BoxGeometry(8, 1, 8), this.suit, x, 0, z);
      this.legs.push({ thigh, shin, x });
      part(this.upper, new SphereGeometry(4, 10, 8), this.suit, 1, -13, sign * 10);
      part(this.aim, new CapsuleGeometry(3.4, 8, 3, 8).rotateZ(.7), this.suit, 4, -5, sign * 9);
      const reach = sign > 0 ? 13 : 17;
      const arm = part(this.aim, new BoxGeometry(5, 1, 5), this.gear, 0, 0, 0);
      const hand = new Vector3(reach, -3, sign > 0 ? 5 : 2);
      const elbow = new Vector3(7, -8, sign * 9);
      arm.position.lerpVectors(elbow, hand, .5);
      arm.scale.y = elbow.distanceTo(hand);
      arm.quaternion.setFromUnitVectors(new Vector3(0, 1, 0), hand.clone().sub(elbow).normalize());
      part(this.aim, new SphereGeometry(2.8, 8, 6), dark, hand.x, hand.y, hand.z);
    }
    this.add(this.standing, this.base, this.pulse, this.vision, this.tag, this.item);
  }

  get usesModel() { return !this.standing.visible; }

  updatePlayer(assets: ActorAssets, player: SandboxPlayer,
    transform: MapTransform, time: number, labels: boolean, sightlines: boolean, floor: string, compact: boolean,
    selected: boolean, pov: boolean, rigs?: RigSelection) {
    const { alive, isDucking, isPlanting, isDefusing, hasBomb } = player;
    const { x, y, z } = this.position;
    const yaw = this.rotation.y, previousPitch = this.item.rotation.z;
    const previousItem = this.item.displayedMesh;
    transform.source2ToSandbox(player.position, this.position);
    this.scale.setScalar(transform.scale);
    this.rotation.y = MathUtils.degToRad(player.yaw);
    const duck = Number(alive && isDucking);
    const key = player.team === 'CT' ? 'ct' : 't';
    const customAgentKey = rigs ? worldAgentLook(player) : undefined;
    const customAgentModel = customAgentKey ? rigs!.worldModel(customAgentKey, prepareWorldAgent) : undefined;
    let body: AgentBody | undefined;
    if (customAgentKey && customAgentModel) {
      if (this.customBody?.key !== customAgentKey || this.customBody.model !== customAgentModel) {
        if (this.customBody) this.remove(this.customBody.body.scene);
        const built = new AgentBody(customAgentModel);
        this.customBody = { key: customAgentKey, model: customAgentModel, body: built };
        this.add(built.scene);
      }
      body = this.customBody.body;
    } else {
      if (this.customBody) {
        this.remove(this.customBody.body.scene);
        this.customBody = undefined;
      }
      body = this.bodies.get(key);
      if (!body) {
        const model = assets.get(key);
        if (model) {
          body = new AgentBody(model);
          this.bodies.set(key, body);
          this.add(body.scene);
        }
      }
    }
    for (const candidate of this.bodies.values()) candidate.scene.visible = candidate === body;
    if (this.customBody) this.customBody.body.scene.visible = this.customBody.body === body;
    body?.pose(alive, duck);
    this.standing.visible = !body;
    const silhouette = body?.scene ?? this.standing;
    const layer = alive ? TEAM_LAYER[player.team] : 0;
    const changedBody = this.silhouette !== silhouette || this.maskLayer !== layer;
    if (changedBody || selected !== this.selected) {
      this.selected = selected;
      this.silhouette = silhouette;
      this.maskLayer = layer;
      silhouette.traverse(node => {
        if (!(node instanceof Mesh)) return;
        node.layers.set(0);
        node.layers.enable(ACTOR_SHADOW_LAYER);
        node.layers.enable(layer);
        node.userData.outlineColor = selected ? SELECTED_COLOR : OUTLINE_COLOR[player.team];
      });
    }
    this.base.visible = alive && !pov;
    const color = TEAM[player.team];
    // scene/primitives.rs and replay_store/cadence.rs: 72/54 hull, 64/46 eye.
    const eye = 64 - 18 * duck;
    this.base.material.color.set(color).multiplyScalar(2.2);
    this.pulse.visible = alive && !pov && (isPlanting || isDefusing || hasBomb);
    this.pulse.material.color.set(isDefusing ? 0x55ffcf : isPlanting ? 0xff4638 : 0xffbc45).multiplyScalar(2);
    const phase = time * (isPlanting || isDefusing ? 2.4 : 1.2) % 1;
    this.pulse.scale.setScalar(1 + phase * 0.65);
    this.pulse.material.opacity = 1 - phase;

    this.vision.visible = alive && sightlines && !pov;
    const scoped = player.isScoped || /^(weapon_)?awp$/i.test(player.activeWeapon);
    this.vision.position.y = eye;
    // Local +X is forward. Positive Source pitch looks down before yaw about +Y.
    const pitch = -MathUtils.degToRad(player.pitch);
    this.item.rotation.z = this.vision.rotation.z = pitch;
    if (body) this.item.position.copy(body.hand);
    else this.poseFallback(key === 'ct', alive, eye, duck, pitch);
    this.item.visible = alive;
    if (alive) {
      const customWeaponKey = rigs ? worldWeaponLook(player) : undefined;
      const customWeaponModel = customWeaponKey ? rigs!.worldModel(customWeaponKey) : undefined;
      this.item.sync(assets, player.activeWeapon, player.isShooting, time, player.weaponDefIndex,
        customWeaponKey, customWeaponModel);
    }
    this.vision.scale.set(scoped ? 1500 : 520, scoped ? 14 : 40, scoped ? 32 : 245);
    this.vision.material.color.set(scoped ? 0x2cdfff : color).multiplyScalar(scoped ? 2.5 : 1.2);
    this.vision.material.opacity = scoped ? 0.36 : 0.105;
    this.tag.visible = alive && labels && !pov;
    this.tag.position.y = eye + 19;
    if (this.tag.visible) this.tag.sync(player, floor, compact);
    const changed = changedBody || duck !== this.lastDuck || yaw !== this.rotation.y ||
      x !== this.position.x || y !== this.position.y || z !== this.position.z ||
      (alive && (previousPitch !== pitch || previousItem !== this.item.displayedMesh));
    this.lastDuck = duck;
    return changed;
  }

  private poseFallback(ct: boolean, alive: boolean, eye: number, duck: number, pitch: number) {
    this.ct.visible = ct;
    this.t.visible = !ct;
    this.suit.color.set(ct ? 0x426890 : 0xd49a4c);
    this.gear.color.set(ct ? 0x26384b : 0x604536);
    this.standing.rotation.z = alive ? 0 : Math.PI / 2;
    this.standing.position.set(alive ? 0 : 36, alive ? 0 : ct ? 11.5 : 9.5, 0);
    this.upper.position.y = eye;
    this.aim.position.y = -8;
    this.aim.rotation.z = alive ? pitch : 0;
    this.item.position.set(13, -3, 5).applyQuaternion(this.aim.quaternion);
    this.item.position.y += eye - 8;
    const hip = eye - 31, knee = (hip + 4) / 2;
    for (const { thigh, shin, x } of this.legs) {
      const bend = x / 2 + duck * 11;
      shin.position.setX((x + bend) / 2).setY((knee + 4) / 2);
      shin.scale.y = Math.hypot(bend - x, knee - 4) + 2;
      shin.rotation.z = Math.atan2(x - bend, knee - 4);
      thigh.position.setX(bend / 2).setY((knee + hip) / 2);
      thigh.scale.y = Math.hypot(bend, hip - knee) + 2;
      thigh.rotation.z = Math.atan2(bend, hip - knee);
    }
  }
}
