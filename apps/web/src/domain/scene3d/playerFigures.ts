/**
 * Player models drawn by one renderer: agents skinned to the pose of `playerPose.ts`, holding their weapons, lit by
 * the map's probes, sun and tone curve. Grenades in flight and the C4 on the ground share their weapon models. GPU
 * resources are per renderer, made once per model and shared by every player and prop showing it; the decoded arrays
 * are shared with other renderers.
 */
import {
  Bone, BufferAttribute, BufferGeometry, Data3DTexture, DetachedBindMode, Group, LinearFilter, Matrix4, Mesh, Quaternion, Skeleton, SkinnedMesh, Sphere, Vector3,
  type MeshBasicMaterial, type Object3D, type Texture,
} from 'three';

import type { MapActorLighting, MapLighting, MapLightProbe } from '../../data/mapSceneBinary';
import { weaponAssetKey, type AgentAssetKey } from '../../data/playerAssets';
import type { ModelAttachment, NativeActionClip, NativePlayerKit, PlayerKitSkeleton, PlayerPoseTrack, PlayerSkeleton, SkinnedModel } from '../../data/playerAssetBinary';
import type { ReplayFrameRecord, ReplayPlayerRecord } from '../../shared/desktop/dto';
import { tonemapCurve } from './mapSceneMath';
import { setActorLightProbeVolume } from './mapActorProbes';
import type { DynamicPointLightUniforms } from './combatEffects';
import { createBc5Fallback, createTexture, textureExtension } from './mapSceneTextures';
import { activeInventoryItem, inventoryWeaponKey, playerAgentKey, playerWeaponKey } from './playerLooks';
import {
  createPlayerMaterial, playerLightingUniforms, type PlayerLightingUniforms, type PlayerTextureLookup, type ViewmodelLightingUniforms,
} from './playerMaterials';
import {
  bonePosition, ClipSkeletonPose, createPoseRig, figureMotionAt, FigureMotionScratch, motionAt, playerMotion, PoseBuffers, posedBoneMatrix, posePlayer,
  poseTarget, prepareCorpsePose, skinMatrices, weaponMatrix, weaponMotionAt,
  settledCorpse, type CorpsePose, type DeathEpisode, type PlayerMotion, type PlayerReplayEvents, type PoseRig,
  type PoseInput, type SkeletonPose, type WeaponActionSample, type WeaponTracks,
} from './playerPose';
import { deathGripReleaseTick, type RagdollSurfaceQuery, type SettledCorpse } from './playerRagdoll';
import { sourcePoint } from './sceneMath';
import { skinBounds, updateSkinSphere, type SkinBounds } from './skinBounds';
import { attachWeaponDisplay, disposeWeaponDisplay, updateWeaponDisplay, type WeaponDisplay } from './weaponDisplay';

/** Without a map: a sun from above and behind the default view, no tone curve. */
const DEFAULT_SUN_DIRECTION = [-0.45, 0.35, 0.82] as const;
const DEFAULT_SUN_COLOR = [0.8, 0.78, 0.74] as const;
/** Let the last live grip follow the hands through the initial recoil. */
const C4_ITEM = 49;

/** Everything a settled `usePlayerAssets` loaded; a null model failed to load. */
export interface PlayerModels {
  readonly kit: NativePlayerKit;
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

export class SkinnedPlayerFigure {
  readonly mesh: SkinnedMesh;
  readonly target;
  readonly skin: Float32Array;
  private readonly bounds: SkinBounds;

  constructor(readonly model: SkinnedModel, resources: ModelResources, rig: PoseRig | PlayerSkeleton | null) {
    this.mesh = skinned(resources, model);
    this.target = poseTarget(rig, model);
    this.skin = new Float32Array(model.skeleton.bones.length * 16);
    this.bounds = resources.bounds ??= skinBounds(model);
  }

  updateSkin(pose: SkeletonPose | null, sides?: readonly number[], transforms?: readonly Matrix4[], target = this.target): void {
    skinMatrices(pose, target, this.skin);
    const { bones } = this.mesh.skeleton;
    for (let index = 0; index < bones.length; index += 1) {
      const matrix = bones[index]!.matrixWorld.fromArray(this.skin, index * 16);
      if (sides !== undefined && transforms !== undefined) {
        matrix.premultiply(transforms[sides[index]! + 1]!);
        this.skin.set(matrix.elements, index * 16);
      }
    }
    this.mesh.frustumCulled = updateSkinSphere(this.mesh.boundingSphere!, this.bounds, this.skin);
  }

  dispose(): void {
    this.mesh.removeFromParent();
    this.mesh.skeleton.dispose();
  }
}

interface AttachedFigure {
  readonly model: SkinnedModel;
  readonly mesh: Mesh;
  readonly display: WeaponDisplay | null;
}

interface DualGrip {
  readonly left: number;
  readonly right: number;
  readonly sides: readonly number[];
}

/** World models of Dual Berettas have separate joints for each pistol and magazine. */
function dualGrip(model: SkinnedModel): DualGrip | null {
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
  return { left, right, sides };
}

export interface WeaponAttachments {
  readonly muzzleFlash: Matrix4 | null;
  readonly muzzleFlash2: Matrix4 | null;
  readonly shellEject: Matrix4 | null;
}

interface WeaponAttachment {
  readonly bone: number;
  readonly local: Matrix4;
  readonly posed: Matrix4;
}

function prepareAttachment(source: ModelAttachment | undefined): WeaponAttachment | null {
  if (source === undefined) return null;
  return { bone: source.boneIndex, posed: new Matrix4(), local: new Matrix4().compose(
    new Vector3().fromArray(source.localPosition), new Quaternion().fromArray(source.localRotation), new Vector3(1, 1, 1),
  ) };
}

/** A weapon with its own rig and posed attachments, shared by both viewpoints. */
export class HeldWeaponFigure {
  readonly mesh: Mesh;
  readonly dual: DualGrip | null;
  readonly display: WeaponDisplay | null;
  private readonly skinned: SkinnedPlayerFigure | null;
  private readonly target;
  private readonly pose: ClipSkeletonPose | null;
  private readonly sharedGrenade: { readonly pose: ClipSkeletonPose; readonly target: ReturnType<typeof poseTarget> } | null;
  private bindApplied = false;
  private readonly attachmentList: readonly WeaponAttachment[];
  readonly attachments: WeaponAttachments;

  constructor(readonly model: SkinnedModel, resources: ModelResources, kit: NativePlayerKit, lighting: PlayerLightingUniforms,
    viewmodel?: ViewmodelLightingUniforms) {
    const rig = animatedWeaponRig(kit, model);
    const shared = sharedGrenadeRig(kit, model);
    this.dual = viewmodel === undefined ? dualGrip(model) : null;
    this.pose = rig === null ? null : new ClipSkeletonPose(rig);
    this.sharedGrenade = shared === null ? null : { pose: new ClipSkeletonPose(shared), target: poseTarget(shared, model) };
    this.skinned = rig !== null || shared !== null || this.dual !== null ? new SkinnedPlayerFigure(model, resources, rig) : null;
    this.mesh = this.skinned?.mesh ?? new Mesh(resources.geometry, resources.materials);
    this.target = this.skinned?.target ?? poseTarget(null, model);
    if (this.skinned === null) skinMatrices(null, this.target, new Float32Array(model.skeleton.bones.length * 16));
    this.mesh.matrixAutoUpdate = false;
    this.display = attachWeaponDisplay(model, this.mesh, resources, lighting, viewmodel);
    const muzzle = prepareAttachment(model.attachments.get('muzzle_flash'));
    const muzzle2 = prepareAttachment(model.attachments.get('muzzle_flash2'));
    const shell = prepareAttachment(model.attachments.get('shell_eject'));
    this.attachmentList = [muzzle, muzzle2, shell].filter((attachment) => attachment !== null);
    this.attachments = { muzzleFlash: muzzle?.posed ?? null, muzzleFlash2: muzzle2?.posed ?? null, shellEject: shell?.posed ?? null };
  }

  mountBone(skeleton: PlayerKitSkeleton, fallback: number): number {
    return this.pose === null ? fallback : skeleton.secondaryMounts.get(this.pose.rig.id) ?? fallback;
  }

  evaluate(tracks: WeaponTracks, idle: NativeActionClip | null = null, idleAge = 0, transforms?: readonly Matrix4[]): void {
    const shared = this.sharedGrenade;
    let pose = this.pose?.sampleWeapon(tracks, idle, idleAge) === true ? this.pose : null;
    let target = this.target;
    if (pose === null && shared?.pose.sampleWeapon(tracks, idle, idleAge) === true) {
      pose = shared.pose;
      target = shared.target;
    }
    if (pose !== null || !this.bindApplied || this.dual !== null) this.skinned?.updateSkin(pose, this.dual?.sides, transforms, target);
    this.bindApplied = pose === null;
    if (this.attachmentList.length === 0) return;
    this.mesh.updateWorldMatrix(true, false);
    for (const attachment of this.attachmentList) {
      posedBoneMatrix(target, attachment.bone, target.matrix);
      attachment.posed.fromArray(target.matrix).multiply(attachment.local);
      if (transforms !== undefined && this.dual !== null) {
        attachment.posed.premultiply(transforms[this.dual.sides[attachment.bone]! + 1]!);
      }
      attachment.posed.premultiply(this.mesh.matrixWorld);
    }
  }

  dispose(): void {
    disposeWeaponDisplay(this.display);
    if (this.skinned === null) this.mesh.removeFromParent();
    else this.skinned.dispose();
  }
}

const animatedRigs = new WeakMap<NativePlayerKit, readonly [ReadonlySet<number>, ReadonlySet<number>]>();

function collectSecondaryRigs(track: PlayerPoseTrack, rigs: Set<number>): void {
  for (const child of track.secondary) {
    rigs.add(child.skeletonId);
    collectSecondaryRigs(child, rigs);
  }
}

function animatedWeaponRig(kit: NativePlayerKit, model: SkinnedModel): PlayerKitSkeleton | null {
  if (model.rig === null) return null;
  let roles = animatedRigs.get(kit);
  if (roles === undefined) {
    const world = new Set<number>(), view = new Set<number>();
    for (const clip of kit.actionClips) collectSecondaryRigs(clip, clip.skeletonId === 0 ? world : view);
    roles = [world, view];
    animatedRigs.set(kit, roles);
  }
  const world = model.role === 'thirdperson';
  const rigs = roles[world ? 0 : 1];
  return kit.skeletons.find((skeleton) => skeleton.path === model.rig
    && (rigs.has(skeleton.id) || world && model.rig === MOLOTOV_RIG && roles[1].has(skeleton.id))) ?? null;
}

const MOLOTOV_RIG = 'animation/skeletons/weapons/molotov.vnmskel';
const SHARED_GRENADE_RIGS = new Set(['flashbang', 'smokegrenade', 'molotov', 'decoy', 'incendiary']
  .map((name) => `animation/skeletons/weapons/${name}.vnmskel`));

function sharedGrenadeRig(kit: NativePlayerKit, model: SkinnedModel): PlayerKitSkeleton | null {
  if (model.role !== 'thirdperson' || model.rig === null || !SHARED_GRENADE_RIGS.has(model.rig)) return null;
  // Shared world throws are authored against the HE rig. Retarget common
  // bones by name, leaving model-only bones on their bind hierarchy.
  return kit.skeletons.find((rig) => rig.path === 'animation/skeletons/weapons/hegrenade.vnmskel') ?? null;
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
const GRENADE_MOUNTS = ['grenadeLeft', 'grenadeCenter', 'grenadeRight'] as const;

/** One player's figure: turned to the player's yaw, its model standing in Source axes inside. */
export class PlayerFigure {
  /** Turned about the vertical by the player's yaw. */
  readonly root = new Group();
  private readonly frame = sourceFrame();
  agent: SkinnedPlayerFigure | null = null;
  weapon: HeldWeaponFigure | null = null;
  readonly mounted = new Map<MountSlot, AttachedFigure>();

  constructor(private readonly lighting: PlayerLightingUniforms) {
    this.root.add(this.frame);
  }

  wear(model: SkinnedModel, resources: ModelResources, rig: PoseRig): NonNullable<PlayerFigure['agent']> {
    if (this.agent?.model === model) return this.agent;
    this.undress();
    this.agent = new SkinnedPlayerFigure(model, resources, rig);
    this.frame.add(this.agent.mesh);
    return this.agent;
  }

  hold(model: SkinnedModel | null, resources: ModelResources | null, kit?: NativePlayerKit): HeldWeaponFigure | null {
    if (this.weapon !== null && this.weapon.model !== model) {
      this.weapon.dispose();
      this.weapon = null;
    }
    if (model === null || resources === null) return null;
    if (this.weapon === null) {
      this.weapon = new HeldWeaponFigure(model, resources, kit!, this.lighting);
      this.frame.add(this.weapon.mesh);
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
    if (this.agent !== null) { this.agent.dispose(); this.agent = null; }
    this.hold(null, null);
    for (const slot of this.mounted.keys()) this.mount(slot, null, null);
  }
}

export class PlayerFigures {
  /** Sun, tone curve and actor probe texture shared by every player material. */
  readonly uniforms: PlayerLightingUniforms;
  private probes: MapActorLighting | null = null;
  private probeTexture: Data3DTexture | null = null;
  private models: PlayerModels | null = null;
  private rig: PoseRig | null = null;
  private buffers: PoseBuffers | null = null;
  private motion: { readonly frames: readonly ReplayFrameRecord[]; readonly tickRate: number;
    readonly events: PlayerReplayEvents | undefined; readonly table: PlayerMotion; readonly deaths: readonly DeathEpisode[] } | null = null;
  private readonly resources: PlayerModelResources;
  private readonly figures = new Set<PlayerFigure>();
  private readonly actors = new Map<string, PlayerFigure>();
  private sample: { root: Group; figure: PlayerFigure } | null = null;
  private readonly figureMotion = new FigureMotionScratch();
  private readonly corpses = new Map<DeathEpisode, CorpsePose>();
  private readonly weaponMotion: WeaponActionSample = { kind: 'fire', age: 0 };
  private readonly poseInput: { -readonly [Key in keyof PoseInput]: PoseInput[Key] } = {
    item: null, duck: 0, yaw: 0, motion: { vx: 0, vy: 0, cycles: 0 },
  };

  constructor(supports: (extension: string) => boolean, pointLights?: DynamicPointLightUniforms,
    private surfaceQuery?: RagdollSurfaceQuery) {
    this.uniforms = playerLightingUniforms(pointLights);
    this.resources = new PlayerModelResources(supports, this.uniforms);
    this.setLighting(null);
  }

  /** Replace the static collision provider when the map changes. */
  setSurfaceQuery(surface?: RagdollSurfaceQuery): void {
    if (surface === this.surfaceQuery) return;
    this.surfaceQuery = surface;
    this.corpses.clear();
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

  setLightProbeVolume(probes: readonly MapLightProbe[] | null): void {
    setActorLightProbeVolume(this.uniforms, probes);
  }

  /** Null while assets load or when they are unavailable: then no figure is drawn. */
  setModels(models: PlayerModels | null): void {
    if (models?.kit !== this.models?.kit) {
      this.rig = models === null ? null : createPoseRig(models.kit);
      this.buffers = this.rig === null ? null : new PoseBuffers(this.rig);
      this.motion = null;
      this.corpses.clear();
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
    this.resources.retain(kept);
  }

  createFigure(): PlayerFigure {
    const figure = new PlayerFigure(this.uniforms);
    this.figures.add(figure);
    return figure;
  }

  /** Poses a player's figure at `tick`; hides it when the player has no drawable model. */
  update(figure: PlayerFigure, player: ReplayPlayerRecord, frames: readonly ReplayFrameRecord[], tickRate: number, tick: number,
    events?: PlayerReplayEvents): void {
    this.actors.set(player.id, figure);
    this.pose(figure, player, frames, tickRate, tick, events);
  }

  /** Sample an event pose with the same rig and resources, outside the color graph. */
  sampleShellEjectAttachment(player: ReplayPlayerRecord, frames: readonly ReplayFrameRecord[], tickRate: number, tick: number,
    events?: PlayerReplayEvents): Matrix4 | null {
    if (this.sample === null) {
      const figure = this.createFigure();
      this.sample = { root: new Group().add(figure.root), figure };
    }
    const { root, figure } = this.sample;
    root.position.fromArray(sourcePoint(player.position));
    this.pose(figure, player, frames, tickRate, tick, events);
    const weapon = figure.weapon;
    return figure.root.visible && weapon?.mesh.visible ? weapon.attachments.shellEject : null;
  }

  private pose(figure: PlayerFigure, player: ReplayPlayerRecord, frames: readonly ReplayFrameRecord[], tickRate: number, tick: number,
    events?: PlayerReplayEvents): void {
    if (this.rig === null || this.buffers === null) {
      figure.root.visible = false;
      figure.undress();
      return;
    }
    if (this.motion?.frames !== frames || this.motion.tickRate !== tickRate || this.motion.events !== events) {
      const table = playerMotion(this.rig, frames, tickRate, events);
      const deaths = [...table.values()].flatMap((track) => track.deaths).sort((a, b) => a.tick - b.tick || a.player.id.localeCompare(b.player.id));
      this.motion = { frames, tickRate, events, table, deaths };
      this.corpses.clear();
    }
    const motion = figureMotionAt(this.motion.table, frames, player.id, tick, tickRate, player.yaw, this.figureMotion);
    const alive = player.alive && motion.action?.kind !== 'death';
    const death = motion.death;
    const character = playerAgentKey(death?.player ?? player);
    const agent = character === null ? null : this.models?.agents.get(character) ?? null;
    const agentResources = agent === null ? null : this.resources.upload(agent);
    if (agent === null || agentResources === null || !alive && death === undefined) {
      figure.root.visible = false;
      figure.undress();
      return;
    }
    figure.root.visible = true;
    const corpse = death === undefined ? undefined : this.corpsePose(death, this.motion);
    figure.root.position.set(0, 0, 0);
    if (corpse !== undefined) {
      const [x, y, z] = player.position;
      figure.root.position.set(corpse.origin[0] - x, corpse.origin[2] - z, y - corpse.origin[1]);
    }
    figure.root.rotation.y = ((corpse?.yaw ?? motion.bodyYaw) * Math.PI) / 180;
    const input = this.poseInput;
    input.item = player.weapon_item;
    input.duck = player.duck;
    input.yaw = motion.bodyYaw;
    input.aimPitch = player.pitch;
    input.aimYaw = player.yaw;
    input.action = motion.action;
    input.flinch = motion.flinch;
    input.corpse = corpse;
    motionAt(this.motion.table, frames, player.id, tick, input.motion);
    input.weaponAction = weaponMotionAt(this.rig, this.motion.table, player.id, tick, tickRate, player.weapon_item, player.duck, this.weaponMotion);
    posePlayer(this.buffers, input);

    const dressed = figure.wear(agent, agentResources, this.rig);
    dressed.updateSkin(this.buffers);

    const holder = alive ? player : death !== undefined && tick < deathGripReleaseTick(death.tick, tickRate) ? death.player : null;
    const key = holder === null ? null : playerWeaponKey(holder);
    const weapon = key === null ? null : this.models?.weapons.get(key) ?? null;
    const held = figure.hold(weapon, weapon === null ? null : this.resources.upload(weapon), this.rig.kit);
    if (held !== null) {
      this.placeHeld(held);
      updateWeaponDisplay(held.display, activeInventoryItem(holder!));
    }
    this.updateMounts(figure, player, alive);
  }

  private corpsePose(death: DeathEpisode, replay: NonNullable<PlayerFigures['motion']>): CorpsePose {
    const cached = this.corpses.get(death);
    if (cached !== undefined) return cached;
    const { frames, tickRate, table } = replay;
    const { player, launchFrame, origin, impulse, velocityZ, ragdoll } = death;
    const rig = this.rig!;
    const launchTick = Math.min(frames[launchFrame]!.tick, death.tick - 0.0001);
    const live = figureMotionAt(table, frames, player.id, launchTick, tickRate, player.yaw);
    const motion = motionAt(table, frames, player.id, frames[launchFrame]!.tick);
    const track = table.get(player.id)!;
    // Gait interpolation stops at a death edge. The body still inherits the
    // velocity measured on the final live interval.
    motion.vx = track.vx[launchFrame]!;
    motion.vy = track.vy[launchFrame]!;
    const obstacles: SettledCorpse[] = [];
    for (const previous of replay.deaths) {
      if (previous === death) break;
      if (previous.player.id === player.id || table.get(previous.player.id)!.episodeStart[launchFrame]! > previous.tick) continue;
      const [x, y, z] = previous.origin;
      if (Math.hypot(x - origin[0], y - origin[1]) > 256 || Math.abs(z - origin[2]) > 96) continue;
      // Only earlier bakes can supply obstacles, so a direct seek and drawing the round in order agree.
      const obstacle = settledCorpse(this.corpsePose(previous, replay), (death.tick - previous.tick) / tickRate);
      if (obstacle !== null) obstacles.push(obstacle);
    }
    const corpse = prepareCorpsePose(rig, {
      item: player.weapon_item, duck: player.duck, yaw: track.bodyYaw[launchFrame]!, aimPitch: player.pitch, aimYaw: player.yaw,
      action: live.action?.kind === 'death' ? null : live.action, flinch: live.flinch, motion,
      weaponAction: weaponMotionAt(rig, table, player.id, launchTick, tickRate, player.weapon_item, player.duck),
      ragdoll, ragdollOrigin: origin, ragdollImpulse: impulse, ragdollVelocity: [motion.vx, motion.vy, velocityZ],
    }, death.groundZ, death.hitZone, this.surfaceQuery, obstacles);
    this.corpses.set(death, corpse);
    return corpse;
  }

  /** Reused matrices in scene world coordinates, including the actor group's placement. */
  getActorWeaponAttachments(playerId: string, hiddenRoot?: Object3D): WeaponAttachments | null {
    const figure = this.actors.get(playerId);
    const weapon = figure?.weapon;
    if (!weapon?.mesh.visible) return null;
    for (let parent = weapon.mesh.parent; parent !== null; parent = parent.parent) {
      if (!parent.visible && parent !== hiddenRoot) return null;
    }
    return weapon.attachments;
  }

  /**
   * A world prop anchored at the centre, or on its underside for `base`.
   * Dropped guns rest on their side. Null when the weapon is not loaded, failed or this GPU cannot draw
   * it. Its resources are shared and released by `setModels`: drop the prop when the models change.
   */
  prop(item: number, anchor: 'centre' | 'base', key = weaponAssetKey(item, null)): Object3D | null {
    const model = this.models?.weapons.get(key) ?? null;
    const resources = model === null ? null : this.resources.upload(model);
    if (resources === null) return null;
    const mesh = new Mesh(resources.geometry, resources.materials);
    if (resources.geometry.boundingBox === null) resources.geometry.computeBoundingBox();
    let bounds = resources.geometry.boundingBox!;
    if (anchor === 'base' && item !== C4_ITEM) {
      mesh.rotation.x = Math.PI / 2;
      mesh.updateMatrix();
      bounds = bounds.clone().applyMatrix4(mesh.matrix);
    }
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

  private placeHeld(held: HeldWeaponFigure): void {
    const { mesh, model, dual } = held;
    const buffers = this.buffers!;
    mesh.visible = weaponMatrix(buffers, model.attach!, this.placement, held.mountBone(buffers.rig.kit.skeleton, buffers.rig.wpn));
    if (!mesh.visible) return;
    mesh.matrixWorldNeedsUpdate = true;
    if (dual === null) {
      mesh.matrix.fromArray(this.placement);
      held.evaluate(buffers.weaponTracks);
      return;
    }
    const [left, body, right] = this.sideTransform;
    body.fromArray(this.placement);
    left.copy(body);
    right.copy(body);
    this.placeHand(dual.left, 'wpnhand_l', this.gripAdjustment[0], model.inverseBinds, left);
    this.placeHand(dual.right, 'wpnhand_r', this.gripAdjustment[1], model.inverseBinds, right);
    held.evaluate(buffers.weaponTracks, null, 0, this.sideTransform);
  }

  private placeHand(attach: number, name: string, adjustment: Matrix4, inverse: Float32Array, out: Matrix4): void {
    const buffers = this.buffers!;
    const index = buffers.rig.index.get(name);
    if (index === undefined) return;
    weaponMatrix(buffers, this.unit, this.placement, index);
    out.fromArray(this.placement).multiply(adjustment).multiply(this.itemTransform.fromArray(inverse, attach * 16));
  }

  private readonly usedMounts = new Set<MountSlot>();
  private readonly mountPosition = new Float64Array(3);

  private updateMounts(figure: PlayerFigure, player: ReplayPlayerRecord, alive: boolean): void {
    const used = this.usedMounts;
    used.clear();
    if (alive && player.inventory !== undefined) {
      for (const item of player.inventory.weapons) {
        if (item.active) continue;
        const weapon = this.rig!.kit.weapons.get(item.item);
        if (weapon === undefined) continue;
        let slot: MountSlot | undefined;
        if (weapon.name === 'weapon_c4') slot = 'bomb';
        else if (item.item >= 43 && item.item <= 48) {
          for (const key of GRENADE_MOUNTS) if (!used.has(key)) { slot = key; break; }
        } else if (weapon.poseClass === 'rifle') slot = 'primary';
        else if (weapon.poseClass === 'pistol') slot = 'pistol';
        else if (weapon.name.includes('knife') || weapon.name === 'weapon_bayonet') slot = 'knife';
        if (slot === undefined || used.has(slot)) continue;
        const model = this.models?.weapons.get(inventoryWeaponKey(item)) ?? null;
        if (model === null) continue;
        const attached = figure.mount(slot, model, this.resources.upload(model));
        if (attached === null) continue;
        const { mesh, display } = attached;
        updateWeaponDisplay(display, item);
        used.add(slot);
        const mount: Mount = MOUNTS[slot];
        bonePosition(this.buffers!, mount.bone, figure.agent!.target, mount.modelBone, this.mountPosition);
        this.translation.set(this.mountPosition[0]! + mount.position[0], this.mountPosition[1]! + mount.position[1], this.mountPosition[2]! + mount.position[2]);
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
    this.setLightProbeVolume(null);
    for (const figure of this.figures) figure.undress();
    this.figures.clear();
    this.actors.clear();
    this.sample = null;
    this.resources.dispose();
    this.models = null;
    this.rig = null;
    this.buffers = null;
    this.motion = null;
    this.corpses.clear();
  }
}

/** GPU upload and texture ownership for a set of player models. */
export class PlayerModelResources {
  private readonly resources = new Map<SkinnedModel, ModelResources | null>();

  constructor(private readonly supports: (extension: string) => boolean, private readonly uniforms: PlayerLightingUniforms,
    private readonly viewmodel?: ViewmodelLightingUniforms) {}

  retain(kept: ReadonlySet<SkinnedModel>): void {
    for (const [model, resources] of this.resources) {
      if (kept.has(model)) continue;
      this.release(resources);
      this.resources.delete(model);
    }
  }

  dispose(): void {
    for (const resources of this.resources.values()) this.release(resources);
    this.resources.clear();
  }

  private release(resources: ModelResources | null): void {
    if (resources === null) return;
    resources.geometry.dispose();
    for (const material of resources.materials) material.dispose();
    for (const texture of resources.textures) texture.dispose();
  }

  /** The model's upload, made on first use; null when this GPU cannot sample one of its textures. */
  upload(model: SkinnedModel): ModelResources | null {
    const existing = this.resources.get(model);
    if (existing !== undefined) return existing;
    const color = new Set<number>();
    const linear = new Set<number>();
    for (const material of model.materials) {
      if (material.texture !== null) color.add(material.texture);
      if (material.skinScattering !== undefined) color.add(material.skinScattering.diffuseFalloff);
      for (const index of [material.normal, material.roughnessMetalness, material.occlusion,
        material.anisotropicGloss, material.skinScattering?.mask]) {
        if (index != null) linear.add(index);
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
      const materials = model.materials.map((material) =>
        createPlayerMaterial(material, texture, this.uniforms, undefined, this.viewmodel, model.attach !== null));
      resources = { geometry, materials, texture, textures: [...colorViews.values(), ...linearViews.values()], bounds: null };
    }
    this.resources.set(model, resources);
    return resources;
  }
}
