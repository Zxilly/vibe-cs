/**
 * Player models drawn by one renderer: agents skinned to the pose of `playerPose.ts`, holding their weapons, lit by
 * the map's probes, sun and tone curve. Grenades in flight and the C4 on the ground share their weapon models. GPU
 * resources are per renderer, made once per model and shared by every player and prop showing it; the decoded arrays
 * are shared with other renderers.
 */
import {
  Bone, BoxGeometry, BufferAttribute, BufferGeometry, Data3DTexture, DataArrayTexture, DetachedBindMode, DynamicDrawUsage, Group,
  InstancedBufferAttribute, InstancedMesh, LinearFilter, LinearMipmapLinearFilter, Matrix4, Mesh, Quaternion,
  RepeatWrapping, Skeleton, SkinnedMesh, Sphere, SRGBColorSpace, Vector3,
  type Object3D, type Texture,
} from 'three';
import { Fn, attribute, instancedBufferAttribute, positionGeometry, vec3, vec4 } from 'three/tsl';
import { MeshBasicNodeMaterial } from 'three/webgpu';

import type { MapActorLighting, MapLighting, MapLightProbe } from '../../data/mapSceneBinary';
import { weaponAssetKey, type AgentAssetKey } from '../../data/playerAssets';
import type { ModelAttachment, NativeActionClip, NativePlayerKit, PlayerKitSkeleton, PlayerPoseTrack, PlayerSkeleton, SkinnedModel } from '../../data/playerAssetBinary';
import type { ReplayFrameRecord, ReplayPlayerRecord } from '../../shared/desktop/dto';
import { interpolateReplayFrame } from '../map/replayModel';
import { tonemapCurve } from './mapSceneMath';
import { setActorLightProbeVolume } from './mapActorProbes';
import type { DynamicPointLightUniforms } from './combatEffects';
import { createBc5Fallback, createTexture, textureExtension } from './mapSceneTextures';
import { activeInventoryItem, C4_ITEM, inventoryWeaponKey, playerAgentKey, playerWeaponKey } from './playerLooks';
import {
  createPlayerMaterial, playerEyeRig, playerLightingUniforms, type PlayerLightingUniforms, type PlayerNodeMaterial,
  type PlayerStickerFinish, type PlayerStickerLayers, type PlayerTextureLookup, type ViewmodelLightingUniforms,
} from './playerMaterials';
import {
  bonePosition, ClipSkeletonPose, createPoseRig, figureMotionAt, FigureMotionScratch, latestMagazineDrop, MAGAZINE_LIFETIME, motionAt, playerMotion, PoseBuffers, posedBoneMatrix, posePlayer,
  poseTarget, prepareCorpsePose, skinMatrices, weaponMatrix, weaponMotionAt,
  settledCorpse, type CorpsePose, type DeathEpisode, type PlayerMotion, type PlayerReplayEvents, type PoseRig,
  type MagazineDrop, type MagazineKind, type PoseInput, type SkeletonPose, type WeaponActionSample, type WeaponTracks,
} from './playerPose';
import { deathGripReleaseTick, type RagdollSurfaceQuery, type SettledCorpse } from './playerRagdoll';
import { sourcePoint } from './sceneMath';
import { skinBounds, updateSkinSphere, type SkinBounds } from './skinBounds';
import { attachWeaponDisplay, disposeWeaponDisplay, updateWeaponDisplay, type WeaponDisplay } from './weaponDisplay';

const PLAYER_FIGURES_CONFIG = {
  /** Without a map: a sun from above and behind the default view, no tone curve. */
  defaultSunDirection: [-0.45, 0.35, 0.82] as const,
  defaultSunColor: [0.8, 0.78, 0.74] as const,
  identityToneCurve: [0, 1, 0, 0] as const,
  identityToneRange: [1, 1, 1e6, 1] as const,
  matrixStride: 16,
  corpseObstacleMaxHorizDist: 256,
  corpseObstacleMaxVertDist: 96,
  corpseLaunchTickEpsilon: 0.0001,
  minMagazinePoolCapacity: 4,
  dualBerettasItemId: 2,
  grenadeItemRange: { min: 43, max: 48 },
  rgtcExtension: 'EXT_texture_compression_rgtc',
  magazineStyleAttribute: 'magazineStyle',
  magazineBonePattern: /^(clip|magazine|ammobox|mag_drop)(_[lr])?$/,
  c4WeaponName: 'weapon_c4',
  bayonetWeaponName: 'weapon_bayonet',
  knifeNameFragment: 'knife',
} as const;

const PLAYER_BONES = {
  weaponHandL: 'weapon_hand_l',
  weaponHandR: 'weapon_hand_r',
  wpnHandL: 'wpnhand_l',
  wpnHandR: 'wpnhand_r',
  handL: 'hand_l',
  spine0: 'spine_0',
  spine1: 'spine_1',
  legUpperR: 'leg_upper_r',
  pelvis: 'pelvis',
  jigglePrimary: 'jiggle_primary',
  jiggleHolster: 'jiggle_holster',
} as const;

const WEAPON_ATTACHMENT_NAMES = {
  muzzleFlash: 'muzzle_flash',
  muzzleFlash2: 'muzzle_flash2',
  shellEject: 'shell_eject',
} as const;

const WEAPON_RIG_PATHS = {
  molotov: 'animation/skeletons/weapons/molotov.vnmskel',
  heGrenade: 'animation/skeletons/weapons/hegrenade.vnmskel',
  sharedGrenades: new Set(
    ['flashbang', 'smokegrenade', 'molotov', 'decoy', 'incendiary'].map((name) => `animation/skeletons/weapons/${name}.vnmskel`),
  ),
} as const;

const MAGAZINE_PHYSICS_CONFIG = {
  hz: 120,
  stride: 7,
  clearance: 0.002,
  terminalFallSpeed: 420,
  gravity: 800,
  outwardSpeed: 36,
  inheritVelocityScale: 0.45,
  initialDropSpeed: -42,
  initialSpinAxis: [1, 0.82, 0.3] as const,
  initialSpinSpeed: 8,
  speedPadding: 7,
  collisionPasses: 3,
  bounceThreshold: -24,
  bounceRestitution: 0.28,
  velocityDamping: 0.69,
  spinDamping: 0.64,
  spinTorqueScale: 0.027,
  spinTorqueMax: 2,
  supportNormalZ: 0.65,
  quietFrames: 5,
  quietSpeedSq: 36,
  settlePasses: 6,
  forwardEpsSq: 1e-5,
  meshColor: 0x464950,
  shadeBase: 0.58,
  shadeWeight: 0.42,
  shadeLightDir: [0.45, 0.7, 0.3] as const,
  boxDepthSegments: 4,
} as const;

const STICKER_FINISH_CONFIG = {
  descriptorWidth: 8,
  maxFinishes: 10,
  kindHolo: 0,
  kindGlitter: 1,
  glitterScaleFirstperson: 2.5,
  glitterScaleThirdperson: 1.75,
  textureAnisotropy: 16,
  bytesPerFloat: 4,
  rgbaChannels: 4,
} as const;

/** Everything a settled `usePlayerAssets` loaded; a null model failed to load. */
export interface PlayerModels {
  readonly kit: NativePlayerKit;
  readonly agents: ReadonlyMap<AgentAssetKey, SkinnedModel | null>;
  readonly weapons: ReadonlyMap<string, SkinnedModel | null>;
}

/** One model's upload: shared by every figure that shows it. */
interface ModelResources {
  readonly geometry: BufferGeometry;
  readonly materials: PlayerNodeMaterial[];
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
    this.mesh.frustumCulled = updateSkinSphere(this.mesh.boundingSphere, this.bounds, this.skin);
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
  const left = names.indexOf(PLAYER_BONES.weaponHandL);
  const right = names.indexOf(PLAYER_BONES.weaponHandR);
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
  private readonly magazineBones: ReadonlyMap<string, number>;
  readonly attachments: WeaponAttachments;

  constructor(readonly model: SkinnedModel, resources: ModelResources, kit: NativePlayerKit, lighting: PlayerLightingUniforms,
    viewmodel?: ViewmodelLightingUniforms) {
    const world = viewmodel === undefined;
    const rig = animatedWeaponRig(kit, model, world);
    const shared = world ? sharedGrenadeRig(kit, model) : null;
    this.dual = viewmodel === undefined ? dualGrip(model) : null;
    this.pose = rig === null ? null : new ClipSkeletonPose(rig);
    this.sharedGrenade = shared === null ? null : { pose: new ClipSkeletonPose(shared), target: poseTarget(shared, model) };
    this.skinned = rig !== null || shared !== null || this.dual !== null ? new SkinnedPlayerFigure(model, resources, rig) : null;
    this.mesh = this.skinned?.mesh ?? new Mesh(resources.geometry, resources.materials);
    this.target = this.skinned?.target ?? poseTarget(null, model);
    if (this.skinned === null) skinMatrices(null, this.target, new Float32Array(model.skeleton.bones.length * 16));
    this.mesh.matrixAutoUpdate = false;
    this.display = attachWeaponDisplay(model, this.mesh, resources, lighting, viewmodel);
    const muzzle = prepareAttachment(model.attachments.get(WEAPON_ATTACHMENT_NAMES.muzzleFlash));
    const muzzle2 = prepareAttachment(model.attachments.get(WEAPON_ATTACHMENT_NAMES.muzzleFlash2));
    const shell = prepareAttachment(model.attachments.get(WEAPON_ATTACHMENT_NAMES.shellEject));
    this.attachmentList = [muzzle, muzzle2, shell].filter((attachment) => attachment !== null);
    this.attachments = { muzzleFlash: muzzle?.posed ?? null, muzzleFlash2: muzzle2?.posed ?? null, shellEject: shell?.posed ?? null };
    this.magazineBones = new Map(model.skeleton.bones.flatMap((name, index) =>
      PLAYER_FIGURES_CONFIG.magazineBonePattern.test(name.toLowerCase()) ? [[name.toLowerCase(), index]] : []));
  }

  mountBone(skeleton: PlayerKitSkeleton, fallback: number): number {
    return this.pose === null ? fallback : skeleton.secondaryMounts.get(this.pose.rig.id) ?? fallback;
  }

  magazineMatrix(name: string | undefined, out: Matrix4): boolean {
    const bone = (name === undefined ? undefined : this.magazineBones.get(name)) ?? this.magazineBones.values().next().value;
    if (bone === undefined || !this.mesh.visible) return false;
    posedBoneMatrix(this.target, bone, this.target.matrix);
    out.fromArray(this.target.matrix);
    if (this.dual !== null && this.skinned !== null) {
      // The composite skin matrix already includes the independent pistol grip.
      const bind = new Matrix4().fromArray(this.model.inverseBinds, bone * 16).invert();
      out.fromArray(this.skinned.skin, bone * 16).multiply(bind);
    }
    this.mesh.updateWorldMatrix(true, false);
    out.premultiply(this.mesh.matrixWorld);
    return true;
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

function animatedWeaponRig(kit: NativePlayerKit, model: SkinnedModel, world: boolean): PlayerKitSkeleton | null {
  if (model.rig === null) return null;
  let roles = animatedRigs.get(kit);
  if (roles === undefined) {
    const world = new Set<number>(), view = new Set<number>();
    for (const clip of kit.actionClips) collectSecondaryRigs(clip, clip.skeletonId === 0 ? world : view);
    roles = [world, view];
    animatedRigs.set(kit, roles);
  }
  const rigs = roles[world ? 0 : 1];
  return kit.skeletons.find((skeleton) => skeleton.path === model.rig
    && (rigs.has(skeleton.id) || world && model.rig === WEAPON_RIG_PATHS.molotov && roles[1].has(skeleton.id))) ?? null;
}

function sharedGrenadeRig(kit: NativePlayerKit, model: SkinnedModel): PlayerKitSkeleton | null {
  if (model.rig === null || !WEAPON_RIG_PATHS.sharedGrenades.has(model.rig)) return null;
  // Shared world throws are authored against the HE rig. Retarget common
  // bones by name, leaving model-only bones on their bind hierarchy.
  return kit.skeletons.find((rig) => rig.path === WEAPON_RIG_PATHS.heGrenade) ?? null;
}

interface Mount {
  readonly bone: string;
  readonly modelBone?: string;
  readonly position: readonly [number, number, number];
  readonly pitch: number;
  readonly yaw: number;
}
const MOUNTS = {
  primary: { bone: PLAYER_BONES.spine1, modelBone: PLAYER_BONES.jigglePrimary, position: [-3, 1, 2], pitch: -0.98, yaw: 2.6 },
  pistol: { bone: PLAYER_BONES.legUpperR, modelBone: PLAYER_BONES.jiggleHolster, position: [1, -5, -2], pitch: 1.46, yaw: 0.1 },
  knife: { bone: PLAYER_BONES.pelvis, position: [-3, 9, -1], pitch: 1.22, yaw: -0.5 },
  bomb: { bone: PLAYER_BONES.spine0, position: [-9, 0, 1], pitch: 0, yaw: Math.PI },
  grenadeLeft: { bone: PLAYER_BONES.pelvis, position: [4, 8, -2], pitch: 1.35, yaw: 0 },
  grenadeCenter: { bone: PLAYER_BONES.pelvis, position: [6, 1, -2], pitch: 1.35, yaw: 0 },
  grenadeRight: { bone: PLAYER_BONES.pelvis, position: [3, -7, -3], pitch: 1.35, yaw: 0 },
} as const satisfies Record<string, Mount>;
type MountSlot = keyof typeof MOUNTS;
const GRENADE_MOUNTS = ['grenadeLeft', 'grenadeCenter', 'grenadeRight'] as const;

const MAGAZINE_SHAPES = {
  rifle: [2.55, 1.05, 5.7, 0.47],
  pistol: [1.3, 0.85, 3.7, 0],
  smg: [1.4, 1, 5.4, 0],
  sniper: [3.1, 1.25, 2.8, 0],
  box: [4.3, 3.3, 3.9, 0],
  p90: [1.65, 0.95, 9, 0],
} as const satisfies Record<MagazineKind, readonly [width: number, thickness: number, length: number, curve: number]>;

interface MagazinePath {
  readonly frames: Float32Array;
  readonly last: number;
}

function bakeMagazine(drop: MagazineDrop, position: Vector3, rotation: Quaternion, outward: Vector3,
  vx: number, vy: number, floor: number, surface: RagdollSurfaceQuery | undefined, tickRate: number): MagazinePath {
  const cfg = MAGAZINE_PHYSICS_CONFIG;
  const [width, thickness, length, curve] = MAGAZINE_SHAPES[drop.kind];
  const radius = Math.min(width, thickness, length) / 2;
  const probes: Vector3[] = [];
  for (const z of [radius - length / 2, 0, length / 2 - radius]) {
    const bend = width * curve * (z / length + 0.5) ** 2;
    for (const side of [-1, 1]) probes.push(new Vector3(bend + side * (width / 2 - radius), 0, z));
  }
  const velocity = outward.multiplyScalar(cfg.outwardSpeed)
    .add(new Vector3(vx * cfg.inheritVelocityScale, vy * cfg.inheritVelocityScale, cfg.initialDropSpeed));
  const spin = new Vector3(...cfg.initialSpinAxis).applyQuaternion(rotation).normalize().multiplyScalar(cfg.initialSpinSpeed);
  const offset = new Vector3(), lever = new Vector3(), forward = new Vector3(), right = new Vector3(), normal = new Vector3();
  const turn = new Quaternion(), basis = new Matrix4();
  const point: [number, number, number] = [0, 0, 0];
  let depth = 0, plane = 0;
  const collide = (travel: number, tick: number) => {
    depth = 0;
    for (const local of probes) {
      offset.copy(local).applyQuaternion(rotation);
      point[0] = position.x + offset.x; point[1] = position.y + offset.y; point[2] = position.z + offset.z;
      const hit = surface?.resolveCollision?.(point, radius, tick);
      if (hit != null) {
        if (hit.depth <= depth) continue;
        depth = hit.depth;
        normal.fromArray(hit.normal);
        lever.copy(offset);
        plane = normal.dot(position) + normal.dot(offset) - radius - depth;
        continue;
      }
      // Supply support for height-only maps and recover floor crossings.
      const support = surface === undefined ? floor : surface.sampleGround(point[0], point[1], point[2] + travel, tick);
      if (support === null || support > point[2] + travel) continue;
      const penetration = support + radius - point[2];
      if (penetration <= depth) continue;
      depth = penetration;
      normal.set(0, 0, 1);
      lever.copy(offset);
      plane = support;
    }
  };
  const end = cfg.hz * MAGAZINE_LIFETIME;
  const frames = new Float32Array((end + 1) * cfg.stride);
  let quiet = 0;
  const save = (frame: number) => {
    const at = frame * cfg.stride;
    position.toArray(frames, at);
    rotation.toArray(frames, at + 3);
  };
  save(0);
  for (let frame = 1; frame <= end; frame++) {
    // Bound travel by the contact radius to retain thin walls and stair risers.
    const speed = velocity.length() + spin.length() * length / 2 + cfg.speedPadding;
    const steps = Math.ceil(speed / (cfg.hz * radius));
    const dt = 1 / (cfg.hz * steps);
    let supported = false;
    for (let step = 0; step < steps; step++) {
      const tick = drop.tick + ((frame - 1) / cfg.hz + (step + 1) * dt) * tickRate;
      velocity.z = Math.max(-cfg.terminalFallSpeed, velocity.z - cfg.gravity * dt);
      position.addScaledVector(velocity, dt);
      const angularSpeed = spin.length();
      if (angularSpeed > 0) rotation.premultiply(turn.setFromAxisAngle(forward.copy(spin).divideScalar(angularSpeed), angularSpeed * dt)).normalize();
      const travel = speed * dt;
      for (let pass = 0; pass < cfg.collisionPasses; pass++) {
        collide(travel, tick);
        if (depth === 0) break;
        position.addScaledVector(normal, depth + cfg.clearance);
        const inward = velocity.dot(normal);
        if (inward < 0) {
          const bounce = inward < cfg.bounceThreshold ? cfg.bounceRestitution : 0;
          velocity.addScaledVector(normal, -inward).multiplyScalar(cfg.velocityDamping).addScaledVector(normal, -inward * bounce);
          spin.multiplyScalar(cfg.spinDamping).addScaledVector(lever.cross(normal), Math.min(cfg.spinTorqueMax, -inward * cfg.spinTorqueScale) / length);
        }
        if (normal.z <= cfg.supportNormalZ) continue;
        supported = true;
        if (quiet < cfg.quietFrames || velocity.lengthSq() >= cfg.quietSpeedSq) continue;
        // Lay the broad face onto the contact plane and retain its heading.
        forward.set(0, 0, 1).applyQuaternion(rotation).addScaledVector(normal, -forward.dot(normal));
        if (forward.lengthSq() < cfg.forwardEpsSq) forward.set(1, 0, 0).applyQuaternion(rotation).addScaledVector(normal, -forward.dot(normal));
        forward.normalize();
        right.crossVectors(normal, forward);
        rotation.setFromRotationMatrix(basis.makeBasis(right, normal, forward));
        position.addScaledVector(normal, plane + thickness / 2 + cfg.clearance - position.dot(normal));
        for (let settle = 0; settle < cfg.settlePasses; settle++) {
          collide(travel, tick);
          if (depth === 0) break;
          position.addScaledVector(normal, depth + cfg.clearance);
        }
        save(frame);
        return { frames: frames.slice(0, (frame + 1) * cfg.stride), last: frame };
      }
    }
    quiet = supported && velocity.lengthSq() < cfg.quietSpeedSq ? quiet + 1 : 0;
    save(frame);
  }
  return { frames, last: end };
}

function magazineInstances(capacity: number, material: MeshBasicNodeMaterial): InstancedMesh {
  const { boxDepthSegments, shadeBase, shadeWeight, shadeLightDir } = MAGAZINE_PHYSICS_CONFIG;
  const geometry = new BoxGeometry(1, 1, 1, 1, 1, boxDepthSegments);
  const normals = geometry.getAttribute('normal');
  const colors = new Float32Array(normals.count * 3);
  for (let vertex = 0; vertex < normals.count; vertex++) {
    const shade = shadeBase + shadeWeight * Math.max(
      0,
      normals.getY(vertex) * shadeLightDir[1] + normals.getZ(vertex) * shadeLightDir[2] + normals.getX(vertex) * shadeLightDir[0],
    );
    colors.fill(shade, vertex * 3, vertex * 3 + 3);
  }
  geometry.setAttribute('color', new BufferAttribute(colors, 3));
  geometry.setAttribute(
    PLAYER_FIGURES_CONFIG.magazineStyleAttribute,
    new InstancedBufferAttribute(new Float32Array(capacity * 2), 2).setUsage(DynamicDrawUsage),
  );
  const mesh = new InstancedMesh(geometry, material, capacity);
  mesh.name = 'Discarded reload magazines';
  mesh.instanceMatrix.setUsage(DynamicDrawUsage);
  mesh.frustumCulled = false;
  mesh.count = 0;
  return mesh;
}

export function createMagazineMaterial(): MeshBasicNodeMaterial {
  const material = new MeshBasicNodeMaterial({ color: MAGAZINE_PHYSICS_CONFIG.meshColor, vertexColors: true, alphaHash: true });
  const style = attribute(PLAYER_FIGURES_CONFIG.magazineStyleAttribute, 'vec2');
  material.positionNode = Fn((builder) => {
    const t = positionGeometry.z.add(0.5);
    const bent = vec3(positionGeometry.x.add(style.x.mul(t).mul(t)), positionGeometry.y, positionGeometry.z);
    const object = builder.object;
    if (object instanceof InstancedMesh) {
      return instancedBufferAttribute<'mat4'>(object.instanceMatrix, 'mat4').mul(vec4(bent, 1.0)).xyz;
    }
    return bent;
  })();
  material.opacityNode = style.y;
  return material;
}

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
  private readonly defaultActorProbes: Texture;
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
  private readonly magazinePaths = new Map<MagazineDrop, MagazinePath | null>();
  private readonly magazinePools = new Map<PlayerFigure, InstancedMesh>();
  private readonly magazineGroup = new Group();
  private magazineTick = NaN;
  private magazineReplay: PlayerFigures['motion'] = null;
  private readonly magazineMaterial = createMagazineMaterial();
  private readonly magazineMatrix = new Matrix4();
  private readonly magazineParent = new Matrix4();
  private readonly magazinePosition = new Vector3();
  private readonly magazineRotation = new Quaternion();
  private readonly magazineNextRotation = new Quaternion();
  private readonly magazineScale = new Vector3();
  private readonly fromSource = new Matrix4().makeRotationX(-Math.PI / 2);
  private readonly toSource = new Matrix4().makeRotationX(Math.PI / 2);
  private readonly weaponMotion: WeaponActionSample = { kind: 'fire', age: 0 };
  private readonly poseInput: { -readonly [Key in keyof PoseInput]: PoseInput[Key] } = {
    item: null, duck: 0, yaw: 0, motion: { vx: 0, vy: 0, cycles: 0 },
  };

  constructor(supports: (extension: string) => boolean, pointLights?: DynamicPointLightUniforms,
    private surfaceQuery?: RagdollSurfaceQuery) {
    this.uniforms = playerLightingUniforms(pointLights);
    this.defaultActorProbes = this.uniforms.actorProbes.value;
    this.resources = new PlayerModelResources(supports, this.uniforms);
    this.magazineGroup.name = 'World reload magazines';
    this.setLighting(null);
  }

  /** Replace the collision provider when the map changes. */
  setSurfaceQuery(surface?: RagdollSurfaceQuery): void {
    if (surface === this.surfaceQuery) return;
    this.surfaceQuery = surface;
    this.clearPhysicsPaths();
  }

  clearPhysicsPaths(): void {
    this.corpses.clear();
    this.magazinePaths.clear();
    this.clearDroppedMagazines();
  }

  clearDroppedMagazines(): void {
    this.magazineTick = NaN;
    for (const pool of this.magazinePools.values()) this.hideMagazinePool(pool);
  }

  setLighting(lighting: MapLighting | null, probes: MapActorLighting | null = null): void {
    const curve = lighting === null ? null : tonemapCurve(lighting.tonemap);
    this.uniforms.toneCurve.value.set(
      ...(curve === null ? PLAYER_FIGURES_CONFIG.identityToneCurve : [curve.p, curve.q, curve.r, curve.s] as const),
    );
    this.uniforms.toneRange.value.set(
      ...(curve === null ? PLAYER_FIGURES_CONFIG.identityToneRange : [curve.u, curve.scale, curve.white, curve.gain] as const),
    );
    const direction = lighting?.sunDirection ?? PLAYER_FIGURES_CONFIG.defaultSunDirection;
    this.uniforms.sunDirection.value.set(...sourcePoint(direction)).normalize();
    this.uniforms.sunColor.value.set(...(lighting?.sunColor ?? PLAYER_FIGURES_CONFIG.defaultSunColor));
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
    this.uniforms.actorProbes.value = this.probeTexture ?? this.defaultActorProbes;
    this.uniforms.hasActorProbes.value = this.probeTexture !== null;
  }

  setLightProbeVolume(probes: readonly MapLightProbe[] | null): void {
    setActorLightProbeVolume(this.uniforms, probes);
  }

  /** Null while assets load or when they are unavailable: then no figure is drawn. */
  setModels(models: PlayerModels | null): void {
    if (models !== this.models) {
      this.magazinePaths.clear();
      for (const pool of this.magazinePools.values()) this.hideMagazinePool(pool);
    }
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
    this.updateMagazines(figure, player.id, tick);
  }

  private sampleAt(player: ReplayPlayerRecord, frames: readonly ReplayFrameRecord[], tickRate: number, tick: number,
    events: PlayerReplayEvents | undefined): PlayerFigure {
    if (this.sample === null) {
      const figure = this.createFigure();
      this.sample = { root: new Group().add(figure.root), figure };
    }
    const { root, figure } = this.sample;
    root.position.fromArray(sourcePoint(player.position));
    this.pose(figure, player, frames, tickRate, tick, events);
    return figure;
  }

  /** Sample an event pose with the same rig and resources, outside the color graph. */
  sampleShellEjectAttachment(player: ReplayPlayerRecord, frames: readonly ReplayFrameRecord[], tickRate: number, tick: number,
    events?: PlayerReplayEvents): Matrix4 | null {
    const figure = this.sampleAt(player, frames, tickRate, tick, events);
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
      const deaths = [...table.values()].flatMap((track) => track.deaths).toSorted((a, b) => a.tick - b.tick || a.player.id.localeCompare(b.player.id));
      this.motion = { frames, tickRate, events, table, deaths };
      this.corpses.clear();
      this.magazinePaths.clear();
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

  private magazinePath(drop: MagazineDrop, playerId: string, replay: NonNullable<PlayerFigures['motion']>): MagazinePath | null {
    const { frames, tickRate, events, table } = replay;
    const player = interpolateReplayFrame(frames, drop.tick, tickRate)?.players.find((entry) => entry.id === playerId);
    if (player === undefined) return null;
    const sample = this.sampleAt(player, frames, tickRate, drop.tick, events);
    if (!sample.root.visible) return null;
    const grip = new Matrix4();
    if (sample.weapon?.magazineMatrix(drop.bone, grip) !== true) {
      const buffers = this.buffers!;
      const hand = buffers.rig.index.get(PLAYER_BONES.handL) ?? buffers.rig.wpn;
      if (!weaponMatrix(buffers, this.unit, this.placement, hand)) return null;
      sample.root.updateWorldMatrix(true, false);
      grip.fromArray(this.placement).premultiply(this.fromSource).premultiply(sample.root.matrixWorld);
    }
    grip.premultiply(this.toSource);
    const position = new Vector3(), rotation = new Quaternion();
    grip.decompose(position, rotation, new Vector3());
    const away = new Vector3(position.x - player.position[0], position.y - player.position[1], 0).normalize();
    const { vx, vy } = motionAt(table, frames, playerId, drop.tick);
    return bakeMagazine(drop, position, rotation, away, vx, vy, player.position[2], this.surfaceQuery, tickRate);
  }

  private updateMagazines(figure: PlayerFigure, playerId: string, tick: number): void {
    const replay = this.motion;
    if (this.magazineTick !== tick || this.magazineReplay !== replay) {
      this.magazineTick = tick;
      this.magazineReplay = replay;
      for (const pool of this.magazinePools.values()) this.hideMagazinePool(pool);
    }
    const drops = replay?.table.get(playerId)?.magazineDrops;
    let pool = this.magazinePools.get(figure);
    if (pool !== undefined) this.hideMagazinePool(pool);
    if (replay === null || drops === undefined || drops.length === 0) return;
    const { tickRate } = replay;
    const first = latestMagazineDrop(drops, tick - MAGAZINE_LIFETIME * tickRate) + 1;
    const last = latestMagazineDrop(drops, tick);
    if (last < first) return;
    // The viewer hides the actor parent in eye mode. Attach to its world instead.
    const world = figure.root.parent?.parent;
    if (world == null) return;
    if (this.magazineGroup.parent !== world) world.add(this.magazineGroup);
    if (pool === undefined || pool.instanceMatrix.count < last - first + 1) {
      if (pool !== undefined) {
        pool.removeFromParent();
        pool.geometry.dispose();
        pool.dispose();
      }
      pool = magazineInstances(
        Math.min(drops.length, Math.max(PLAYER_FIGURES_CONFIG.minMagazinePoolCapacity, last - first + 1)),
        this.magazineMaterial,
      );
      this.magazinePools.set(figure, pool);
      this.magazineGroup.add(pool);
    }
    this.magazineGroup.updateWorldMatrix(true, false);
    this.magazineParent.copy(this.magazineGroup.matrixWorld).invert().multiply(this.fromSource);
    const style = pool.geometry.getAttribute(PLAYER_FIGURES_CONFIG.magazineStyleAttribute);
    for (let i = first; i <= last; i++) {
      const drop = drops[i]!;
      let path = this.magazinePaths.get(drop);
      if (path === undefined) {
        path = this.magazinePath(drop, playerId, replay);
        this.magazinePaths.set(drop, path);
      }
      if (path === null) continue;
      const age = (tick - drop.tick) / tickRate;
      const phase = Math.min(age * MAGAZINE_PHYSICS_CONFIG.hz, path.last);
      const frame = Math.floor(phase);
      const a = frame * MAGAZINE_PHYSICS_CONFIG.stride;
      const b = Math.min(frame + 1, path.last) * MAGAZINE_PHYSICS_CONFIG.stride;
      const { frames } = path, mix = phase - frame;
      this.magazinePosition.set(
        frames[a]! + (frames[b]! - frames[a]!) * mix,
        frames[a + 1]! + (frames[b + 1]! - frames[a + 1]!) * mix,
        frames[a + 2]! + (frames[b + 2]! - frames[a + 2]!) * mix,
      );
      this.magazineRotation.fromArray(frames, a + 3)
        .slerp(this.magazineNextRotation.fromArray(frames, b + 3), mix).normalize();
      const [width, thickness, length, curve] = MAGAZINE_SHAPES[drop.kind];
      this.magazineScale.set(width, thickness, length);
      this.magazineMatrix.compose(this.magazinePosition, this.magazineRotation, this.magazineScale).premultiply(this.magazineParent);
      const slot = pool.count++;
      pool.setMatrixAt(slot, this.magazineMatrix);
      style.setXY(slot, curve, Math.min(1, MAGAZINE_LIFETIME - age));
    }
    pool.visible = pool.count > 0;
    if (!pool.visible) return;
    pool.instanceMatrix.needsUpdate = true;
    style.needsUpdate = true;
  }

  private hideMagazinePool(pool: InstancedMesh): void {
    pool.count = 0;
    pool.visible = false;
  }

  private corpsePose(death: DeathEpisode, replay: NonNullable<PlayerFigures['motion']>): CorpsePose {
    const cached = this.corpses.get(death);
    if (cached !== undefined) return cached;
    const { frames, tickRate, table } = replay;
    const { player, launchFrame, origin, impulse, velocityZ, ragdoll } = death;
    const rig = this.rig!;
    const launchTick = Math.min(frames[launchFrame]!.tick, death.tick - PLAYER_FIGURES_CONFIG.corpseLaunchTickEpsilon);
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
      if (
        Math.hypot(x - origin[0], y - origin[1]) > PLAYER_FIGURES_CONFIG.corpseObstacleMaxHorizDist
        || Math.abs(z - origin[2]) > PLAYER_FIGURES_CONFIG.corpseObstacleMaxVertDist
      ) continue;
      // Only earlier bakes can supply obstacles, so a direct seek and drawing the round in order agree.
      const obstacle = settledCorpse(this.corpsePose(previous, replay), (death.tick - previous.tick) / tickRate);
      if (obstacle !== null) obstacles.push(obstacle);
    }
    const corpse = prepareCorpsePose(rig, {
      item: player.weapon_item, duck: player.duck, yaw: track.bodyYaw[launchFrame]!, aimPitch: player.pitch, aimYaw: player.yaw,
      action: live.action?.kind === 'death' ? null : live.action, flinch: live.flinch, motion,
      weaponAction: weaponMotionAt(rig, table, player.id, launchTick, tickRate, player.weapon_item, player.duck),
      ragdoll, ragdollOrigin: origin, ragdollImpulse: impulse, ragdollVelocity: [motion.vx, motion.vy, velocityZ],
    }, death.groundZ, death.hitZone, this.surfaceQuery, obstacles, { startTick: death.tick, tickRate });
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
    const dualItem = PLAYER_FIGURES_CONFIG.dualBerettasItemId;
    if (buffers === null || !buffers.rig.kit.weapons.has(dualItem)) return;
    posePlayer(buffers, { item: dualItem, duck: 0, yaw: 0, motion: { vx: 0, vy: 0, cycles: 0 } });
    weaponMatrix(buffers, this.unit, this.placement);
    const facing = new Matrix4().extractRotation(this.itemTransform.fromArray(this.placement));
    for (const [index, name] of [PLAYER_BONES.wpnHandL, PLAYER_BONES.wpnHandR].entries()) {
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
    this.placeHand(dual.left, PLAYER_BONES.wpnHandL, this.gripAdjustment[0], model.inverseBinds, left);
    this.placeHand(dual.right, PLAYER_BONES.wpnHandR, this.gripAdjustment[1], model.inverseBinds, right);
    held.evaluate(buffers.weaponTracks, null, 0, this.sideTransform);
  }

  private placeHand(attach: number, name: string, adjustment: Matrix4, inverse: Float32Array, out: Matrix4): void {
    const buffers = this.buffers!;
    const index = buffers.rig.index.get(name);
    if (index === undefined) return;
    weaponMatrix(buffers, this.unit, this.placement, index);
    out.fromArray(this.placement).multiply(adjustment).multiply(this.itemTransform.fromArray(inverse, attach * PLAYER_FIGURES_CONFIG.matrixStride));
  }

  private readonly usedMounts = new Set<MountSlot>();
  private readonly mountPosition = new Float64Array(3);

  private updateMounts(figure: PlayerFigure, player: ReplayPlayerRecord, alive: boolean): void {
    const { c4WeaponName, grenadeItemRange, knifeNameFragment, bayonetWeaponName } = PLAYER_FIGURES_CONFIG;
    const used = this.usedMounts;
    used.clear();
    if (alive && player.inventory !== undefined) {
      for (const item of player.inventory.weapons) {
        if (item.active) continue;
        const weapon = this.rig!.kit.weapons.get(item.item);
        if (weapon === undefined) continue;
        let slot: MountSlot | undefined;
        if (weapon.name === c4WeaponName) slot = 'bomb';
        else if (item.item >= grenadeItemRange.min && item.item <= grenadeItemRange.max) {
          for (const key of GRENADE_MOUNTS) if (!used.has(key)) { slot = key; break; }
        } else if (weapon.poseClass === 'rifle') slot = 'primary';
        else if (weapon.poseClass === 'pistol') slot = 'pistol';
        else if (weapon.name.includes(knifeNameFragment) || weapon.name === bayonetWeaponName) slot = 'knife';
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
    this.magazineReplay = null;
    this.corpses.clear();
    this.magazinePaths.clear();
    for (const pool of this.magazinePools.values()) {
      pool.removeFromParent();
      pool.geometry.dispose();
      pool.dispose();
    }
    this.magazinePools.clear();
    this.magazineGroup.removeFromParent();
    this.magazineMaterial.dispose();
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
      if (material.eyes !== undefined) color.add(material.eyes.albedo);
      for (const index of [material.normal, material.roughnessMetalness, material.occlusion,
        material.anisotropicGloss, material.skinScattering?.mask, material.eyes?.mask]) {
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
        const view = source.encoding === 'bc5' && !this.supports(PLAYER_FIGURES_CONFIG.rgtcExtension)
          ? createBc5Fallback(source) : createTexture(source, false);
        linearViews.set(index, view);
      }
      const texture: PlayerTextureLookup = (index, srgb) => (srgb ? colorViews : linearViews).get(index)!;
      const stickerTextures: Texture[] = [];
      const eyeRig = playerEyeRig(model);
      const materials = model.materials.map((material) => {
        const index = material.stickerFinishMaskIndex;
        const source = index === undefined ? material : {
          ...material, stickerLayers: uploadStickerLayers(model, index, stickerTextures),
        };
        return createPlayerMaterial(source, texture, this.uniforms, undefined, this.viewmodel, model.attach !== null, eyeRig);
      });
      resources = {
        geometry, materials, texture, textures: [...colorViews.values(), ...linearViews.values(), ...stickerTextures], bounds: null,
      };
    }
    this.resources.set(model, resources);
    return resources;
  }
}

type StickerMip = SkinnedModel['textures'][number]['mips'][number];

function uploadStickerLayers(model: SkinnedModel, descriptor: number, textures: Texture[]): PlayerStickerLayers {
  const cfg = STICKER_FINISH_CONFIG;
  const { data, width, height } = model.textures[descriptor]!.mips[0]!;
  if (width !== cfg.descriptorWidth || height > cfg.maxFinishes) throw new Error('Invalid VSKM sticker finish descriptor');
  const parameters = new DataView(data.buffer, data.byteOffset, data.byteLength);
  let index = descriptor + 1;
  const nextLevel = (): StickerMip => {
    const source = model.textures[index++];
    if (source?.encoding !== 'rgba8') throw new Error('Missing VSKM sticker finish texture');
    return source.mips[0]!;
  };
  const projections: StickerMip[] = [], colours: StickerMip[] = [], flakes: StickerMip[] = [];
  const finishes = Array.from({ length: height }, (_, row): PlayerStickerFinish => {
    const read = (lane: number) => parameters.getFloat32((row * width + lane) * cfg.bytesPerFloat, true);
    const kind = read(0);
    const boost = read(1), lo = read(2), exponent = read(3), hi = read(4);
    const levelsBoost = [lo, exponent, hi, boost] as const;
    projections.push(nextLevel());
    const authored = nextLevel();
    if (kind === cfg.kindHolo) {
      colours.push(authored);
      return { kind: 'holo', levelsBoost, sizeAndFit: [authored.width, authored.height, 1 / read(5), read(6)] };
    }
    if (kind === cfg.kindGlitter) {
      const colour = nextLevel();
      const flakeLayer = height + flakes.length;
      flakes.push(authored);
      colours.push(colour);
      const glitterScale = model.role === 'firstperson' ? cfg.glitterScaleFirstperson : cfg.glitterScaleThirdperson;
      return {
        kind: 'glitter', flakeLayer, levelsBoost, colourSize: [colour.width, colour.height],
        sizeAndFit: [authored.width, authored.height, glitterScale * read(6), read(7)],
      };
    }
    throw new Error('Unknown VSKM sticker finish type');
  });
  const masks = stickerTextureArray([...projections, ...flakes]);
  const colour = stickerTextureArray(colours);
  colour.colorSpace = SRGBColorSpace;
  textures.push(masks, colour);
  return { data: masks, colour, finishes, projectionSize: [projections[0]!.width, projections[0]!.height] };
}

// Preserve source texels and repeat a shorter layer into its padding. The
// shader scales each lookup to the authored extent, including its derivatives.
function stickerTextureArray(layers: readonly StickerMip[]): DataArrayTexture {
  const { rgbaChannels, textureAnisotropy } = STICKER_FINISH_CONFIG;
  const width = Math.max(...layers.map((layer) => layer.width));
  const height = Math.max(...layers.map((layer) => layer.height));
  const data = new Uint8Array(width * height * layers.length * rgbaChannels);
  layers.forEach((layer, index) => {
    for (let y = 0; y < height; y++) {
      const row = (y % layer.height) * layer.width * rgbaChannels;
      for (let x = 0; x < width; x += layer.width) {
        const length = Math.min(layer.width, width - x) * rgbaChannels;
        data.set(layer.data.subarray(row, row + length), ((index * height + y) * width + x) * rgbaChannels);
      }
    }
  });
  const texture = new DataArrayTexture(data, width, height, layers.length);
  texture.wrapS = texture.wrapT = RepeatWrapping;
  texture.magFilter = LinearFilter;
  texture.minFilter = LinearMipmapLinearFilter;
  texture.anisotropy = textureAnisotropy;
  texture.generateMipmaps = true;
  texture.needsUpdate = true;
  return texture;
}
