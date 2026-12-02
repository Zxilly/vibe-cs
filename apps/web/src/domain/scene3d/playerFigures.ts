/**
 * Player models drawn by one renderer: agents skinned to the pose of `playerPose.ts`, holding their weapons, lit by
 * the map's probes, sun and tone curve. Grenades in flight and the C4 on the ground share their weapon models. GPU
 * resources are per renderer, made once per model and shared by every player and prop showing it; the decoded arrays
 * are shared with other renderers.
 */
import {
  Bone, BufferAttribute, BufferGeometry, Data3DTexture, DetachedBindMode, Group, LinearFilter, Matrix4, Mesh, Skeleton, SkinnedMesh, Sphere, Vector3,
  type MeshBasicMaterial, type Object3D, type Texture,
} from 'three';

import type { MapActorLighting, MapLighting } from '../../data/mapSceneBinary';
import { weaponAssetKey, type AgentAssetKey } from '../../data/playerAssets';
import type { PlayerKit, SkinnedModel } from '../../data/playerAssetBinary';
import type { ReplayFrameRecord, ReplayPlayerRecord } from '../../shared/desktop/dto';
import { tonemapCurve } from './mapSceneMath';
import { createBc5Fallback, createTexture, textureExtension } from './mapSceneTextures';
import { inventoryWeaponKey, playerAgentKey, playerWeaponKey } from './playerLooks';
import { createPlayerMaterial, playerLightingUniforms, type PlayerLightingUniforms, type PlayerTextureLookup } from './playerMaterials';
import {
  bonePosition, createPoseRig, figureMotionAt, motionAt, playerMotion, PoseBuffers, posePlayer, poseTarget, skinMatrices,
  weaponMatrix, weaponMotionAt, type PlayerMotion, type PoseRig, type PoseTarget,
} from './playerPose';
import { sourcePoint } from './sceneMath';
import { skinBounds, updateSkinSphere, type SkinBounds } from './skinBounds';
import { attachWeaponDisplay, disposeWeaponDisplay, updateWeaponDisplay, type WeaponDisplay } from './weaponDisplay';

/** Without a map: a sun from above and behind the default view, no tone curve. */
const DEFAULT_SUN_DIRECTION = [-0.45, 0.35, 0.82] as const;
const DEFAULT_SUN_COLOR = [0.8, 0.78, 0.74] as const;

/** Everything a settled `usePlayerAssets` loaded; a null model failed to load. */
export interface PlayerModels {
  readonly kit: PlayerKit;
  readonly agents: ReadonlyMap<AgentAssetKey, SkinnedModel | null>;
  readonly weapons: ReadonlyMap<string, SkinnedModel | null>;
}

/** One model's upload: shared by every figure that shows it. */
interface ModelResources {
  readonly geometry: BufferGeometry;
  readonly materials: MeshBasicMaterial[];
  readonly texture: PlayerTextureLookup;
  readonly textures: readonly Texture[];
  bounds: SkinBounds | null;
}

/** Source axes (Z up) to the scene's (Y up), for a model placed inside. */
function sourceFrame(): Group {
  const frame = new Group();
  frame.rotation.x = -Math.PI / 2;
  return frame;
}

function skinned(resources: ModelResources, model: SkinnedModel): SkinnedMesh {
  const bones = model.skeleton.bones.map(() => new Bone());
  const skeleton = new Skeleton(bones, bones.map(() => new Matrix4()));
  const mesh = new SkinnedMesh(resources.geometry, resources.materials);
  mesh.bindMode = DetachedBindMode;
  mesh.bind(skeleton, new Matrix4());
  // Culling starts when the first pose supplies the dynamic bound.
  mesh.boundingSphere = new Sphere();
  mesh.frustumCulled = false;
  return mesh;
}

interface AttachedFigure {
  readonly model: SkinnedModel;
  readonly mesh: Mesh;
  readonly display: WeaponDisplay | null;
}

type HeldFigure = AttachedFigure & {
  readonly dual: {
    readonly left: number;
    readonly right: number;
    readonly sides: readonly number[];
    readonly skin: Float32Array;
    readonly bounds: SkinBounds;
  } | null;
};

/** World models of Dual Berettas have separate joints for each pistol and magazine. */
function dualGrip(model: SkinnedModel, resources: ModelResources): HeldFigure['dual'] {
  const names = model.skeleton.bones.map((name) => name.toLowerCase());
  const left = names.indexOf('weapon_hand_l');
  const right = names.indexOf('weapon_hand_r');
  if (left < 0 || right < 0) return null;
  const sides: number[] = [];
  for (let bone = 0; bone < names.length; bone += 1) {
    const parent = model.skeleton.parents[bone]!;
    const name = names[bone]!;
    sides[bone] = name.endsWith('_l') ? -1 : name.endsWith('_r') ? 1 : sides[parent] ?? 0;
  }
  return {
    left, right, sides, skin: new Float32Array(names.length * 16),
    bounds: resources.bounds ??= skinBounds(model),
  };
}

interface Mount {
  readonly bone: string;
  readonly modelBone?: string;
  readonly position: readonly [number, number, number];
  readonly pitch: number;
  readonly yaw: number;
}
const MOUNTS = {
  primary: { bone: 'spine_1', modelBone: 'jiggle_primary', position: [-3, 1, 2], pitch: -0.98, yaw: 2.6 },
  pistol: { bone: 'leg_upper_r', modelBone: 'jiggle_holster', position: [1, -5, -2], pitch: 1.46, yaw: 0.1 },
  knife: { bone: 'pelvis', position: [-3, 9, -1], pitch: 1.22, yaw: -0.5 },
  bomb: { bone: 'spine_0', position: [-9, 0, 1], pitch: 0, yaw: Math.PI },
  grenadeLeft: { bone: 'pelvis', position: [4, 8, -2], pitch: 1.35, yaw: 0 },
  grenadeCenter: { bone: 'pelvis', position: [6, 1, -2], pitch: 1.35, yaw: 0 },
  grenadeRight: { bone: 'pelvis', position: [3, -7, -3], pitch: 1.35, yaw: 0 },
} satisfies Record<string, Mount>;
type MountSlot = keyof typeof MOUNTS;

/** One player's figure: turned to the player's yaw, its model standing in Source axes inside. */
export class PlayerFigure {
  /** Turned about the vertical by the player's yaw. */
  readonly root = new Group();
  private readonly frame = sourceFrame();
  agent: {
    readonly model: SkinnedModel;
    readonly mesh: SkinnedMesh;
    readonly target: PoseTarget;
    readonly skin: Float32Array;
    readonly bounds: SkinBounds;
  } | null = null;
  weapon: HeldFigure | null = null;
  readonly mounted = new Map<MountSlot, AttachedFigure>();

  constructor(private readonly lighting: PlayerLightingUniforms) {
    this.root.add(this.frame);
  }

  wear(model: SkinnedModel, resources: ModelResources, rig: PoseRig): NonNullable<PlayerFigure['agent']> {
    if (this.agent?.model === model) return this.agent;
    this.undress();
    const mesh = skinned(resources, model);
    this.frame.add(mesh);
    this.agent = {
      model, mesh, target: poseTarget(rig, model), skin: new Float32Array(model.skeleton.bones.length * 16),
      bounds: resources.bounds ??= skinBounds(model),
    };
    return this.agent;
  }

  hold(model: SkinnedModel | null, resources: ModelResources | null): HeldFigure | null {
    if (this.weapon !== null && this.weapon.model !== model) {
      this.frame.remove(this.weapon.mesh);
      disposeWeaponDisplay(this.weapon.display);
      if (this.weapon.mesh instanceof SkinnedMesh) this.weapon.mesh.skeleton.dispose();
      this.weapon = null;
    }
    if (model === null || resources === null) return null;
    if (this.weapon === null) {
      const dual = dualGrip(model, resources);
      const mesh = dual === null ? new Mesh(resources.geometry, resources.materials) : skinned(resources, model);
      mesh.matrixAutoUpdate = false;
      this.frame.add(mesh);
      this.weapon = { model, mesh, dual, display: attachWeaponDisplay(model, mesh, resources, this.lighting) };
    }
    return this.weapon;
  }

  mount(slot: MountSlot, model: SkinnedModel | null, resources: ModelResources | null): AttachedFigure | null {
    let own = this.mounted.get(slot);
    if (own !== undefined && own.model !== model) {
      this.frame.remove(own.mesh);
      disposeWeaponDisplay(own.display);
      this.mounted.delete(slot);
      own = undefined;
    }
    if (model === null || resources === null) return null;
    if (own === undefined) {
      const mesh = new Mesh(resources.geometry, resources.materials);
      mesh.matrixAutoUpdate = false;
      this.frame.add(mesh);
      own = { model, mesh, display: attachWeaponDisplay(model, mesh, resources, this.lighting) };
      this.mounted.set(slot, own);
    }
    return own;
  }

  /** Drops the agent and weapon; their shared resources stay with `PlayerFigures`. */
  undress(): void {
    if (this.agent !== null) { this.frame.remove(this.agent.mesh); this.agent.mesh.skeleton.dispose(); this.agent = null; }
    this.hold(null, null);
    for (const slot of this.mounted.keys()) this.mount(slot, null, null);
  }
}

export class PlayerFigures {
  /** Sun, tone curve and actor probe texture shared by every player material. */
  readonly uniforms = playerLightingUniforms();
  private probes: MapActorLighting | null = null;
  private probeTexture: Data3DTexture | null = null;
  private models: PlayerModels | null = null;
  private rig: PoseRig | null = null;
  private buffers: PoseBuffers | null = null;
  private motion: { readonly frames: readonly ReplayFrameRecord[]; readonly table: PlayerMotion } | null = null;
  /** Null for a model this GPU cannot sample the textures of. */
  private readonly resources = new Map<SkinnedModel, ModelResources | null>();
  private readonly figures = new Set<PlayerFigure>();

  constructor(private readonly supports: (extension: string) => boolean) {
    this.setLighting(null);
  }

  setLighting(lighting: MapLighting | null, probes: MapActorLighting | null = null): void {
    const curve = lighting === null ? null : tonemapCurve(lighting.tonemap);
    this.uniforms.toneCurve.value.set(...(curve === null ? [0, 1, 0, 0] as const : [curve.p, curve.q, curve.r, curve.s] as const));
    this.uniforms.toneRange.value.set(...(curve === null ? [1, 1, 1e6, 1] as const : [curve.u, curve.scale, curve.white, curve.gain] as const));
    const direction = lighting?.sunDirection ?? DEFAULT_SUN_DIRECTION;
    this.uniforms.sunDirection.value.set(...sourcePoint(direction)).normalize();
    this.uniforms.sunColor.value.set(...(lighting?.sunColor ?? DEFAULT_SUN_COLOR));
    if (this.probes === probes) return;
    this.probes = probes;
    this.probeTexture?.dispose();
    this.probeTexture = null;
    if (probes !== null) {
      this.probeTexture = new Data3DTexture(probes.data, ...probes.dimensions);
      this.probeTexture.magFilter = this.probeTexture.minFilter = LinearFilter;
      this.probeTexture.needsUpdate = true;
      this.uniforms.probeOrigin.value.set(...probes.origin);
      const [width, height, depth] = probes.dimensions;
      this.uniforms.probeHalfTexel.value.set(0.5 / width, 0.5 / height, 0.5 / depth);
      this.uniforms.probeInvSize.value.copy(this.uniforms.probeHalfTexel.value).multiplyScalar(2 / probes.step);
    }
    this.uniforms.actorProbes.value = this.probeTexture;
    this.uniforms.hasActorProbes.value = this.probeTexture !== null;
  }

  /** Null while assets load or when they are unavailable: then no figure is drawn. */
  setModels(models: PlayerModels | null): void {
    if (models?.kit !== this.models?.kit) {
      this.rig = models === null ? null : createPoseRig(models.kit);
      this.buffers = this.rig === null ? null : new PoseBuffers(this.rig);
      this.motion = null;
      this.calibrateGrips();
      for (const figure of this.figures) figure.undress();
    }
    this.models = models;
    const kept = new Set<SkinnedModel>();
    for (const model of [...models?.agents.values() ?? [], ...models?.weapons.values() ?? []]) if (model !== null) kept.add(model);
    for (const figure of this.figures) {
      if (figure.agent !== null && !kept.has(figure.agent.model)) figure.undress();
      if (figure.weapon !== null && !kept.has(figure.weapon.model)) figure.hold(null, null);
      for (const [slot, { model }] of figure.mounted) if (!kept.has(model)) figure.mount(slot, null, null);
    }
    for (const [model, resources] of this.resources) {
      if (kept.has(model)) continue;
      this.release(resources);
      this.resources.delete(model);
    }
  }

  createFigure(): PlayerFigure {
    const figure = new PlayerFigure(this.uniforms);
    this.figures.add(figure);
    return figure;
  }

  /** Poses a player's figure at `tick`; hides it when the player has no drawable model. */
  update(figure: PlayerFigure, player: ReplayPlayerRecord, frames: readonly ReplayFrameRecord[], tickRate: number, tick: number): void {
    const character = playerAgentKey(player);
    const agent = character === null ? null : this.models?.agents.get(character) ?? null;
    const agentResources = agent === null ? null : this.upload(agent);
    if (this.rig === null || this.buffers === null || agent === null || agentResources === null) {
      figure.root.visible = false;
      figure.undress();
      return;
    }
    if (this.motion?.frames !== frames) this.motion = { frames, table: playerMotion(this.rig, frames, tickRate) };
    const motion = figureMotionAt(this.motion.table, frames, player.id, tick, tickRate, player.yaw);
    figure.root.visible = player.alive || motion.corpsePosition !== null && this.rig.actions.has('knife/death');
    if (!figure.root.visible) return;
    figure.root.position.set(0, 0, 0);
    if (!player.alive && motion.corpsePosition !== null) {
      const [x, y, z] = player.position;
      figure.root.position.set(...sourcePoint([motion.corpsePosition[0]! - x, motion.corpsePosition[1]! - y, motion.corpsePosition[2]! - z]));
    }
    figure.root.rotation.y = (motion.bodyYaw * Math.PI) / 180;
    posePlayer(this.buffers, { item: player.weapon_item, duck: player.duck, yaw: motion.bodyYaw,
      aimPitch: player.pitch, aimYaw: player.yaw, action: motion.action, motion: motionAt(this.motion.table, frames, player.id, tick),
      weaponAction: weaponMotionAt(this.rig, this.motion.table, player.id, tick, tickRate, player.weapon_item) });

    const dressed = figure.wear(agent, agentResources, this.rig);
    skinMatrices(this.buffers, dressed.target, dressed.skin);
    dressed.mesh.skeleton.bones.forEach((bone, index) => bone.matrixWorld.fromArray(dressed.skin, index * 16));
    dressed.mesh.frustumCulled = updateSkinSphere(dressed.mesh.boundingSphere!, dressed.bounds, dressed.skin);

    const key = player.alive ? playerWeaponKey(player) : null;
    const weapon = key === null ? null : this.models?.weapons.get(key) ?? null;
    const held = figure.hold(weapon, weapon === null ? null : this.upload(weapon));
    if (held !== null) {
      this.placeHeld(held);
      updateWeaponDisplay(held.display, player.inventory?.weapons.find((item) => item.active));
    }
    this.updateMounts(figure, player);
  }

  /**
   * The unskinned weapon `item` as a prop in its model's orientation: its origin at the middle of the model's bounds,
   * or at the middle of their underside for `base`. Null when that weapon is not loaded, failed or this GPU cannot draw
   * it. Its resources are shared and released by `setModels`: drop the prop when the models change.
   */
  prop(item: number, anchor: 'centre' | 'base'): Object3D | null {
    const model = this.models?.weapons.get(weaponAssetKey(item, null)) ?? null;
    const resources = model === null ? null : this.upload(model);
    if (resources === null) return null;
    const mesh = new Mesh(resources.geometry, resources.materials);
    if (resources.geometry.boundingBox === null) resources.geometry.computeBoundingBox();
    const bounds = resources.geometry.boundingBox!;
    bounds.getCenter(mesh.position).negate();
    if (anchor === 'base') mesh.position.z = -bounds.min.z;
    const frame = sourceFrame();
    frame.add(mesh);
    const root = new Group();
    root.add(frame);
    return root;
  }

  private readonly placement = new Float32Array(16);
  private readonly itemTransform = new Matrix4();
  private readonly sideTransform = [new Matrix4(), new Matrix4(), new Matrix4()] as const;
  private readonly unit = new Matrix4().elements;
  private readonly gripAdjustment = [new Matrix4(), new Matrix4()] as const;
  private readonly translation = new Vector3();
  private readonly turn = new Matrix4();

  private calibrateGrips(): void {
    const buffers = this.buffers;
    if (buffers === null || !buffers.rig.kit.weapons.has(2)) return;
    posePlayer(buffers, { item: 2, duck: 0, yaw: 0, motion: { vx: 0, vy: 0, cycles: 0 } });
    weaponMatrix(buffers, this.unit, this.placement);
    const facing = new Matrix4().extractRotation(this.itemTransform.fromArray(this.placement));
    for (const [index, name] of ['wpnhand_l', 'wpnhand_r'].entries()) {
      const grip = buffers.rig.index.get(name);
      const adjustment = this.gripAdjustment[index]!;
      adjustment.identity();
      if (grip === undefined) continue;
      weaponMatrix(buffers, this.unit, this.placement, grip);
      // The two hold bones use palm axes. Keep both pistols aligned to
      // the installed neutral aiming pose while allowing either hand to turn.
      adjustment.extractRotation(this.itemTransform.fromArray(this.placement)).invert().multiply(facing);
    }
  }

  private placeHeld(held: HeldFigure): void {
    const { mesh, model, dual } = held;
    const buffers = this.buffers!;
    mesh.visible = weaponMatrix(buffers, model.attach!, this.placement);
    if (!mesh.visible) return;
    if (dual === null || !(mesh instanceof SkinnedMesh)) {
      mesh.matrix.fromArray(this.placement);
      mesh.matrixWorldNeedsUpdate = true;
      return;
    }
    const [left, body, right] = this.sideTransform;
    body.fromArray(this.placement);
    left.copy(body);
    right.copy(body);
    const placeHand = (attach: number, name: string, adjustment: Matrix4, out: Matrix4) => {
      const index = buffers.rig.index.get(name);
      if (index === undefined) return;
      const inverse = model.inverseBinds.subarray(attach * 16, (attach + 1) * 16);
      weaponMatrix(buffers, this.unit, this.placement, index);
      out.fromArray(this.placement).multiply(adjustment).multiply(this.itemTransform.fromArray(inverse));
    };
    placeHand(dual.left, 'wpnhand_l', this.gripAdjustment[0], left);
    placeHand(dual.right, 'wpnhand_r', this.gripAdjustment[1], right);
    mesh.skeleton.bones.forEach((bone, index) => {
      const matrix = this.sideTransform[dual.sides[index]! + 1]!;
      bone.matrixWorld.copy(matrix);
      dual.skin.set(matrix.elements, index * 16);
    });
    mesh.frustumCulled = updateSkinSphere(mesh.boundingSphere!, dual.bounds, dual.skin);
  }

  private updateMounts(figure: PlayerFigure, player: ReplayPlayerRecord): void {
    const used = new Set<MountSlot>();
    if (player.alive) {
      for (const item of player.inventory?.weapons ?? []) {
        if (item.active) continue;
        const weapon = this.rig!.kit.weapons.get(item.item);
        if (weapon === undefined) continue;
        let slot: MountSlot | undefined;
        if (weapon.name === 'weapon_c4') slot = 'bomb';
        else if (item.item >= 43 && item.item <= 48) {
          const grenadeSlots = ['grenadeLeft', 'grenadeCenter', 'grenadeRight'] as const;
          slot = grenadeSlots.find((key) => !used.has(key));
        } else if (weapon.poseClass === 'rifle') slot = 'primary';
        else if (weapon.poseClass === 'pistol') slot = 'pistol';
        else if (weapon.name.includes('knife') || weapon.name === 'weapon_bayonet') slot = 'knife';
        if (slot === undefined || used.has(slot)) continue;
        const model = this.models?.weapons.get(inventoryWeaponKey(item)) ?? null;
        if (model === null) continue;
        const attached = figure.mount(slot, model, this.upload(model));
        if (attached === null) continue;
        const { mesh, display } = attached;
        updateWeaponDisplay(display, item);
        used.add(slot);
        const mount: Mount = MOUNTS[slot];
        const [x, y, z] = bonePosition(this.buffers!, mount.bone, figure.agent!.model, mount.modelBone);
        this.translation.set(x + mount.position[0], y + mount.position[1], z + mount.position[2]);
        mesh.matrix.makeRotationZ(mount.yaw)
          .multiply(this.turn.makeRotationY(mount.pitch))
          .setPosition(this.translation)
          .multiply(this.itemTransform.fromArray(model.attach!));
        mesh.matrixWorldNeedsUpdate = true;
      }
    }
    for (const slot of figure.mounted.keys()) if (!used.has(slot)) figure.mount(slot, null, null);
  }

  dispose(): void {
    this.setLighting(null);
    for (const figure of this.figures) figure.undress();
    this.figures.clear();
    for (const resources of this.resources.values()) this.release(resources);
    this.resources.clear();
    this.models = null;
    this.rig = null;
    this.buffers = null;
    this.motion = null;
  }

  private release(resources: ModelResources | null): void {
    if (resources === null) return;
    resources.geometry.dispose();
    for (const material of resources.materials) material.dispose();
    for (const texture of resources.textures) texture.dispose();
  }

  /** The model's upload, made on first use; null when this GPU cannot sample one of its textures. */
  private upload(model: SkinnedModel): ModelResources | null {
    const existing = this.resources.get(model);
    if (existing !== undefined) return existing;
    const color = new Set<number>();
    const linear = new Set<number>();
    for (const material of model.materials) {
      if (material.texture !== null) color.add(material.texture);
      for (const index of [material.normal, material.roughnessMetalness, material.occlusion]) {
        if (index !== null) linear.add(index);
      }
    }
    const supported = (index: number, srgb: boolean) => {
      const encoding = model.textures[index]!.encoding;
      const extension = textureExtension(encoding, srgb);
      return encoding === 'bc5' || extension === null || this.supports(extension);
    };
    const drawable = [...color].every((index) => supported(index, true)) && [...linear].every((index) => supported(index, false));
    let resources: ModelResources | null = null;
    if (drawable) {
      const geometry = new BufferGeometry()
        .setAttribute('position', new BufferAttribute(model.positions, 3))
        .setAttribute('normal', new BufferAttribute(model.normals, 3))
        .setAttribute('uv', new BufferAttribute(model.uvs, 2))
        .setAttribute('skinIndex', new BufferAttribute(model.joints, 4))
        .setAttribute('skinWeight', new BufferAttribute(model.weights, 4, true))
        .setIndex(new BufferAttribute(model.indices, 1));
      for (const draw of model.draws) geometry.addGroup(draw.first, draw.count, draw.material);
      const colorViews = new Map<number, Texture>();
      const linearViews = new Map<number, Texture>();
      for (const index of color) colorViews.set(index, createTexture(model.textures[index]!, true));
      for (const index of linear) {
        const source = model.textures[index]!;
        const view = source.encoding === 'bc5' && !this.supports('EXT_texture_compression_rgtc')
          ? createBc5Fallback(source) : createTexture(source, false);
        linearViews.set(index, view);
      }
      const texture: PlayerTextureLookup = (index, srgb) => (srgb ? colorViews : linearViews).get(index)!;
      const materials = model.materials.map((material) => createPlayerMaterial(material, texture, this.uniforms));
      resources = { geometry, materials, texture, textures: [...colorViews.values(), ...linearViews.values()], bounds: null };
    }
    this.resources.set(model, resources);
    return resources;
  }
}
