import {
  Box3, DepthTexture, DoubleSide, Euler, Group, LessEqualCompare, MathUtils, Matrix3, Matrix4, Mesh,
  LinearFilter, OrthographicCamera, PerspectiveCamera, Plane, Quaternion, Scene, SkinnedMesh, Texture,
  Triangle, UnsignedIntType, Vector3, WebGLCoordinateSystem, WebGPUCoordinateSystem,
  type Material,
} from 'three';
import { MeshBasicNodeMaterial, RenderTarget, type WebGPURenderer } from 'three/webgpu';

import type { NativePlayerKit, SkinnedModel } from '../../data/playerAssetBinary';
import type { ReplayFrameRecord, ReplayPlayerRecord } from '../../shared/desktop/dto';
import { frameIndexAtTick } from '../map/replayModel';
import { HeldWeaponFigure, PlayerModelResources, SkinnedPlayerFigure, type PlayerModels } from './playerFigures';
import { activeInventoryItem, playerAgentKey, playerWeaponKey } from './playerLooks';
import {
  viewmodelLightingUniforms, type PlayerLightingUniforms, type ViewmodelLightingUniforms,
} from './playerMaterials';
import {
  ClipSkeletonPose, createPoseRig, playerDeadAt, playerMotion, prepareViewmodelActions, setViewmodelTracks, viewmodelMotionAt, weaponMatrix,
  type PlayerMotion, type PlayerReplayEvents, type PlayerTrack, type PoseRig, type ViewmodelAction, type WeaponTracks,
} from './playerPose';
import { verticalFov } from './sceneMath';
import { skinBounds, type SkinBounds } from './skinBounds';
import { updateWeaponDisplay } from './weaponDisplay';
import { povIronsight, povIronsightOpacity } from './povOptics';

const RADIANS = Math.PI / 180;

const VIEWMODEL_CONFIG = {
  shadowEdge: 2048,
  defaultTickRate: 64,
  camera: {
    aspect: 4 / 3,
    near: 0.5,
    far: 128,
    minFov: 0,
    maxFov: 180,
  },
  bones: {
    weaponMount: 'wpn',
  },
  roles: {
    firstperson: 'firstperson',
  },
  keyPrefixPattern: /^firstperson\/(\d+)/u,
  charm: {
    swingAttachment: 'vibe_charm_swing',
    limitRadians: 28 * RADIANS,
    historySeconds: 1.4,
    springDecay: 6,
    springFrequency: 18,
    boundaryFadeSeconds: 0.25,
    maxDtSeconds: 0.25,
    maxYawRateDegPerSec: 480,
    lateralGain: 0.035,
    maxPitchRateDegPerSec: 320,
    forwardGain: 0.018,
    teleportSpeedThreshold: 900,
    accelClamp: 350,
    accelGain: 0.004,
    recoilGain: 0.48,
    protectedRingRadius: 0.35,
    mountPlaneMaxDist: 0.75,
    mountClearanceEps: 0.005,
    minGravityY: -0.4,
    clearanceBisectionSteps: 10,
  },
  shadow: {
    upPoleThreshold: 0.99,
    boundsPadding: 1,
    cameraZOffset: 1,
    cameraNear: 0.5,
    cameraFarPadding: 2,
    webGpuDepthRemap: [1, 0] as const,
    webGlDepthRemap: [0.5, 0.5] as const,
    boneMatrixStride: 16,
    positionStride: 3,
    jointStride: 4,
    axes: ['x', 'y', 'z'] as const,
  },
} as const;

function charmSpring(age: number): number {
  const { springDecay, springFrequency, historySeconds, boundaryFadeSeconds } = VIEWMODEL_CONFIG.charm;
  // Impulse response of an underdamped spring, faded at the history boundary.
  return Math.exp(-springDecay * age) * Math.sin(springFrequency * age)
    * Math.min(1, (historySeconds - age) / boundaryFadeSeconds);
}

/** Effective acceleration in scene axes. Every impulse is reconstructed from replay ticks. */
export function charmInertia(frames: readonly ReplayFrameRecord[], track: Pick<PlayerTrack, 'weaponFires'>,
  player: ReplayPlayerRecord, tick: number, tickRate: number, out: Vector3): Vector3 {
  const {
    historySeconds, maxDtSeconds, maxYawRateDegPerSec, lateralGain, maxPitchRateDegPerSec,
    forwardGain, teleportSpeedThreshold, accelClamp, accelGain, recoilGain,
  } = VIEWMODEL_CONFIG.charm;
  const oldest = tick - historySeconds * tickRate;
  const sample = (index: number) => frames[index]?.players.find((entry) => entry.id === player.id);
  const equipped = (entry: ReplayPlayerRecord | undefined): entry is ReplayPlayerRecord =>
    entry?.alive === true && entry.weapon_item === player.weapon_item
    && entry.motion?.active_weapon_entity === player.motion?.active_weapon_entity
    && entry.motion?.pawn_entity === player.motion?.pawn_entity;
  const last = frameIndexAtTick(frames, tick);
  let first = last;
  out.set(0, 0, 0);
  for (let index = last; index > 0; index--) {
    const current = frames[index]!, previous = frames[index - 1]!;
    const age = (tick - current.tick) / tickRate;
    const dt = (current.tick - previous.tick) / tickRate;
    const a = sample(index - 1), b = sample(index);
    if (current.tick <= oldest || dt <= 0 || dt > maxDtSeconds || !equipped(a) || !equipped(b)) break;
    first = index - 1;
    const response = charmSpring(age);
    const yaw = b.yaw * RADIANS;
    const turn = MathUtils.euclideanModulo(b.yaw - a.yaw + 180, 360) - 180;
    const lateral = MathUtils.clamp(turn, -maxYawRateDegPerSec * dt, maxYawRateDegPerSec * dt) * lateralGain;
    const forward = MathUtils.clamp(b.pitch - a.pitch, -maxPitchRateDegPerSec * dt, maxPitchRateDegPerSec * dt) * forwardGain;
    out.x += response * (lateral * Math.sin(yaw) + forward * Math.cos(yaw));
    out.z += response * (lateral * Math.cos(yaw) - forward * Math.sin(yaw));
    const c = sample(index - 2);
    const previousDt = (previous.tick - (frames[index - 2]?.tick ?? previous.tick)) / tickRate;
    if (!equipped(c) || previousDt <= 0 || previousDt > maxDtSeconds) continue;
    const change = (axis: 0 | 1 | 2) => {
      const velocity = (b.position[axis] - a.position[axis]) / dt;
      const before = (a.position[axis] - c.position[axis]) / previousDt;
      // Ignore discontinuous position samples such as a teleport.
      if (Math.max(Math.abs(velocity), Math.abs(before)) > teleportSpeedThreshold) return 0;
      return MathUtils.clamp(velocity - before, -accelClamp, accelClamp) * accelGain * response;
    };
    out.x -= change(0);
    out.y -= change(2);
    out.z += change(1);
  }
  const since = Math.max(oldest, frames[first]?.tick ?? tick);
  for (let index = frameIndexAtTick(track.weaponFires, tick); index >= 0; index--) {
    const shot = track.weaponFires[index]!;
    if (shot.tick < since) break;
    if (shot.weapon_item !== player.weapon_item || (shot.weapon_entity !== null
      && player.motion?.active_weapon_entity != null && shot.weapon_entity !== player.motion.active_weapon_entity)) continue;
    const yaw = (sample(frameIndexAtTick(frames, shot.tick))?.yaw ?? player.yaw) * RADIANS;
    const recoil = recoilGain * charmSpring((tick - shot.tick) / tickRate);
    out.x += recoil * Math.cos(yaw);
    out.z -= recoil * Math.sin(yaw);
  }
  return out;
}

class ViewmodelCharm {
  private readonly anchor: Vector3;
  private readonly rest: Vector3;
  private readonly clearance: Plane | null;
  private readonly protectedVertices: number[];
  private readonly vertices: number[] = [];
  private readonly skin = new Matrix4();
  private readonly worldToBind = new Matrix4();
  private readonly delta = new Matrix4();
  private readonly gravity = new Vector3();
  private readonly desired = new Vector3();
  private readonly point = new Vector3();
  private readonly swing = new Quaternion();
  private readonly rotation = new Quaternion();
  private readonly staticGeometry: Mesh['geometry'] | null;
  private readonly parent: number;

  constructor(private readonly weapon: HeldWeaponFigure, private readonly bone: number) {
    const { boneMatrixStride, jointStride, positionStride } = VIEWMODEL_CONFIG.shadow;
    const { protectedRingRadius } = VIEWMODEL_CONFIG.charm;
    const { model, mesh } = weapon;
    this.parent = model.skeleton.parents[bone]!;
    const bind = new Matrix4().fromArray(model.inverseBinds, bone * boneMatrixStride).invert();
    this.anchor = new Vector3().setFromMatrixPosition(bind);
    this.rest = new Vector3(0, 0, -1).transformDirection(bind);
    for (let vertex = 0; vertex < model.vertexCount; vertex++) {
      if (model.joints[vertex * jointStride] === bone) this.vertices.push(vertex);
    }
    this.clearance = this.mountPlane(model);
    // The root ring meets the mount. Only the chain and pendant outboard
    // of the ring must stay clear of the receiver side of the mount plane.
    this.protectedVertices = this.vertices.filter((vertex) => {
      this.point.fromArray(model.positions, vertex * positionStride);
      return this.point.distanceToSquared(this.anchor) > protectedRingRadius ** 2;
    });
    // Animated weapons share geometry and move the charm joint. Rigid
    // weapons have no Three skeleton and use the same transform on the vertices.
    this.staticGeometry = mesh instanceof SkinnedMesh ? null : mesh.geometry.clone();
    if (this.staticGeometry !== null) {
      mesh.geometry = this.staticGeometry;
      mesh.geometry.computeBoundingBox();
      const radius = this.vertices.reduce((max, vertex) =>
        Math.max(max, this.point.fromArray(model.positions, vertex * positionStride).distanceTo(this.anchor)), 0);
      mesh.geometry.boundingBox!.expandByPoint(this.point.copy(this.anchor).addScalar(radius));
      mesh.geometry.boundingBox!.expandByPoint(this.point.copy(this.anchor).addScalar(-radius));
    }
  }

  private mountPlane(model: SkinnedModel): Plane | null {
    const { mountPlaneMaxDist } = VIEWMODEL_CONFIG.charm;
    const { jointStride, positionStride } = VIEWMODEL_CONFIG.shadow;
    const maxDistSq = mountPlaneMaxDist ** 2;
    const triangle = new Triangle();
    const hit = new Vector3();
    const normal = new Vector3();
    const plane = new Plane();
    let nearest = maxDistSq;
    for (let index = 0; index < model.indices.length; index += positionStride) {
      const vertex = model.indices[index]!;
      if (model.joints[vertex * jointStride] === this.bone) continue;
      triangle.a.fromArray(model.positions, vertex * positionStride);
      triangle.b.fromArray(model.positions, model.indices[index + 1]! * positionStride);
      triangle.c.fromArray(model.positions, model.indices[index + 2]! * positionStride);
      triangle.getNormal(normal);
      if (normal.lengthSq() === 0) continue;
      triangle.closestPointToPoint(this.anchor, hit);
      const distance = hit.distanceToSquared(this.anchor);
      if (distance >= nearest) continue;
      nearest = distance;
      plane.setFromNormalAndCoplanarPoint(normal, hit);
    }
    return nearest < maxDistSq ? plane : null;
  }

  private clearsMount(rotation: Quaternion): boolean {
    const { mountClearanceEps } = VIEWMODEL_CONFIG.charm;
    const { positionStride } = VIEWMODEL_CONFIG.shadow;
    const plane = this.clearance!;
    const { positions } = this.weapon.model;
    for (const vertex of this.protectedVertices) {
      this.point.fromArray(positions, vertex * positionStride);
      const bindDistance = plane.distanceToPoint(this.point);
      this.point.sub(this.anchor).applyQuaternion(rotation).add(this.anchor);
      if (plane.distanceToPoint(this.point) < Math.min(bindDistance, 0) - mountClearanceEps) return false;
    }
    return true;
  }

  update(cameraToWorld: Matrix4, inertia: Vector3): void {
    const { limitRadians, minGravityY, clearanceBisectionSteps } = VIEWMODEL_CONFIG.charm;
    const { positionStride } = VIEWMODEL_CONFIG.shadow;
    const { mesh, model } = this.weapon;
    mesh.updateWorldMatrix(true, false);
    if (mesh instanceof SkinnedMesh) this.skin.copy(mesh.skeleton.bones[this.parent]!.matrixWorld);
    this.worldToBind.copy(cameraToWorld).multiply(mesh.matrixWorld).multiply(this.skin).invert();
    this.gravity.copy(inertia);
    this.gravity.y = Math.min(minGravityY, this.gravity.y - 1);
    this.desired.copy(this.gravity).transformDirection(this.worldToBind);
    this.swing.setFromUnitVectors(this.rest, this.desired);
    const angle = this.swing.angleTo(this.rotation.identity());
    if (angle > limitRadians) this.swing.slerp(this.rotation, 1 - limitRadians / angle);
    if (this.clearance !== null && !this.clearsMount(this.swing)) {
      let lo = 0, hi = 1;
      for (let iteration = 0; iteration < clearanceBisectionSteps; iteration++) {
        const mid = (lo + hi) * 0.5;
        if (this.clearsMount(this.rotation.identity().slerp(this.swing, mid))) lo = mid;
        else hi = mid;
      }
      this.swing.slerp(this.rotation.identity(), 1 - lo);
    }
    this.delta.makeRotationFromQuaternion(this.swing);
    this.delta.setPosition(this.point.copy(this.anchor).sub(this.desired.copy(this.anchor).applyQuaternion(this.swing)));
    if (mesh instanceof SkinnedMesh) {
      mesh.skeleton.bones[this.bone]!.matrixWorld.multiplyMatrices(this.skin, this.delta);
    } else {
      const positions = mesh.geometry.getAttribute('position');
      const normals = mesh.geometry.getAttribute('normal');
      for (const vertex of this.vertices) {
        this.point.fromArray(model.positions, vertex * positionStride).applyMatrix4(this.delta);
        positions.setXYZ(vertex, this.point.x, this.point.y, this.point.z);
        this.point.fromArray(model.normals, vertex * positionStride).applyQuaternion(this.swing);
        normals.setXYZ(vertex, this.point.x, this.point.y, this.point.z);
      }
      positions.needsUpdate = normals.needsUpdate = true;
    }
    mesh.frustumCulled = false;
  }

  dispose(): void { this.staticGeometry?.dispose(); }
}

export interface ViewmodelProfile {
  /** Horizontal field of view at 4:3, in degrees. */
  readonly fov: number;
  /** Right, forward and up in the view camera's basis, in Source units. */
  readonly offsetX: number;
  readonly offsetY: number;
  readonly offsetZ: number;
}

export const CLASSIC_VIEWMODEL_PROFILE: ViewmodelProfile = { fov: 68, offsetX: 2.5, offsetY: 0, offsetZ: -1.5 };

export interface ViewmodelFrame {
  readonly player: ReplayPlayerRecord | null;
  readonly tick: number;
  /** The resolved in-eye camera's world matrix. Its translation stays in the world pass. */
  readonly cameraToWorld: Matrix4;
  readonly hideViewModel?: boolean;
  readonly leftHanded?: boolean;
  /** Explicit profile for this view. Without one, replay FOV overrides the Classic default. */
  readonly profile?: ViewmodelProfile;
  /** An optional camera-local transform evaluated at the same replay tick. */
  readonly bobSway?: Matrix4;
}

/** Owns the depth-separated in-eye pass and borrows the world figures' map lighting. */
export class FirstPersonViewmodelRenderer {
  readonly scene = new Scene();
  readonly camera = new PerspectiveCamera(
    verticalFov(CLASSIC_VIEWMODEL_PROFILE.fov),
    VIEWMODEL_CONFIG.camera.aspect,
    VIEWMODEL_CONFIG.camera.near,
    VIEWMODEL_CONFIG.camera.far,
  );
  readonly lighting = viewmodelLightingUniforms();

  private readonly mirror = new Group();
  private readonly sway = new Group();
  private readonly source = new Group();
  private readonly viewPunch = new Euler();
  private readonly profileOffset = new Vector3();
  private readonly resources: PlayerModelResources;
  private readonly shadows = new ViewmodelSunShadow(this.lighting);
  private readonly placement = new Float32Array(VIEWMODEL_CONFIG.shadow.boneMatrixStride);
  private readonly inertialAcceleration = new Vector3();
  private readonly action: ViewmodelAction = { clip: null, idle: null, age: 0, idleAge: 0 };
  private readonly tracks: WeaponTracks = { first: null, second: null, phase: 0, secondPhase: 0, weight: 0, secondWeight: 0 };
  private readonly preparedItems = new Set<number>();
  private models: PlayerModels | null = null;
  private kit: NativePlayerKit | null = null;
  private rig: PoseRig | null = null;
  private primary: ClipSkeletonPose | null = null;
  private wpn = -1;
  private arms: SkinnedPlayerFigure | null = null;
  private weapon: HeldWeaponFigure | null = null;
  private charm: ViewmodelCharm | null = null;
  private frames: readonly ReplayFrameRecord[] = [];
  private tickRate: number = VIEWMODEL_CONFIG.defaultTickRate;
  private events: PlayerReplayEvents | undefined;
  private motion: PlayerMotion | null = null;
  private visible = false;

  get isVisible(): boolean { return this.visible; }

  constructor(supports: (extension: string) => boolean, private readonly worldLighting: PlayerLightingUniforms) {
    this.resources = new PlayerModelResources(supports, worldLighting, this.lighting);
    // The native pose is right-handed. Source +X forward, +Y left, +Z up
    // becomes -Z, -X, +Y in eye space.
    this.source.matrixAutoUpdate = false;
    this.source.matrix.set(
      0, -1, 0, 0,
      0, 0, 1, 0,
      -1, 0, 0, 0,
      0, 0, 0, 1,
    );
    this.sway.matrixAutoUpdate = false;
    this.sway.add(this.source);
    // Three reverses rasterizer winding for a negative model determinant.
    // Lighting and effect attachments use the same reflected model matrix.
    this.mirror.add(this.sway);
    this.scene.add(this.mirror);
  }

  setReplay(frames: readonly ReplayFrameRecord[], tickRate: number, events?: PlayerReplayEvents): void {
    if (frames === this.frames && tickRate === this.tickRate && events === this.events) return;
    this.frames = frames;
    this.tickRate = tickRate;
    this.events = events;
    this.motion = this.rig === null ? null : playerMotion(this.rig, frames, tickRate, events);
    this.visible = false;
  }

  setModels(models: PlayerModels | null): void {
    if (models === this.models) return;
    this.models = models;
    const kit = models?.kit ?? null;
    if (kit !== this.kit) {
      this.dropArms();
      this.dropWeapon();
      this.kit = kit;
      this.rig = kit === null ? null : createPoseRig(kit);
      this.primary = kit === null ? null : new ClipSkeletonPose(kit.viewmodelSkeleton);
      this.wpn = kit?.viewmodelSkeleton.bones.findIndex((name) => name.toLowerCase() === VIEWMODEL_CONFIG.bones.weaponMount) ?? -1;
      this.preparedItems.clear();
      this.motion = this.rig === null ? null : playerMotion(this.rig, this.frames, this.tickRate, this.events);
    }
    const kept = new Set<SkinnedModel>();
    for (const model of models?.agents.values() ?? []) if (model?.role === VIEWMODEL_CONFIG.roles.firstperson) kept.add(model);
    for (const model of models?.weapons.values() ?? []) if (model?.role === VIEWMODEL_CONFIG.roles.firstperson) kept.add(model);
    if (this.arms !== null && !kept.has(this.arms.model)) this.dropArms();
    if (this.weapon !== null && !kept.has(this.weapon.model)) this.dropWeapon();
    this.resources.retain(kept);
    this.prewarm();
    this.visible = false;
  }

  /** Poses the observed subject. Returns false if the requested appearance cannot be drawn. */
  update(frame: ViewmodelFrame): boolean {
    const { player, tick } = frame;
    this.visible = false;
    const { rig, primary, kit, models, motion } = this;
    if (player === null || !player.alive || frame.hideViewModel) return true;
    if (rig === null || primary === null || kit === null || models === null || motion === null) return false;
    if (playerDeadAt(motion, this.frames, player.id, tick)) return true;
    const firstperson = VIEWMODEL_CONFIG.roles.firstperson;
    const agentKey = playerAgentKey(player, firstperson);
    const weaponKey = playerWeaponKey(player, firstperson);
    const arms = agentKey === null ? null : models.agents.get(agentKey) ?? null;
    const held = weaponKey === null ? null : models.weapons.get(weaponKey) ?? null;
    if (this.arms?.model !== arms) {
      this.dropArms();
      if (arms?.role === firstperson) {
        const resources = this.resources.upload(arms);
        if (resources !== null) {
          this.arms = new SkinnedPlayerFigure(arms, resources, kit.viewmodelSkeleton);
          this.source.add(this.arms.mesh);
        }
      }
    }
    if (this.weapon?.model !== held) {
      this.dropWeapon();
      if (held?.role === firstperson) {
        const resources = this.resources.upload(held);
        if (resources !== null) {
          this.weapon = new HeldWeaponFigure(held, resources, kit, this.worldLighting, this.lighting);
          const anchor = held.attachments.get(VIEWMODEL_CONFIG.charm.swingAttachment);
          if (anchor !== undefined) this.charm = new ViewmodelCharm(this.weapon, anchor.boneIndex);
          this.source.add(this.weapon.mesh);
        }
      }
    }
    if (this.arms === null || weaponKey !== null && this.weapon === null) return false;

    const [x, y, z] = player.position;
    this.lighting.viewmodelWorldAnchor.value.set(x, z, -y);
    this.lighting.viewmodelToWorld.value.setFromMatrix4(frame.cameraToWorld);
    this.lighting.viewmodelEye.value.setFromMatrixPosition(frame.cameraToWorld);
    const leftHanded = frame.leftHanded ?? player.motion?.left_handed ?? false;
    const sign = leftHanded ? -1 : 1;
    const profile = frame.profile ?? CLASSIC_VIEWMODEL_PROFILE;
    this.mirror.scale.x = sign;
    // Use the recorded camera-services kick in eye space. The resolved world
    // camera already consumed the aim-punch fields.
    const punch = player.motion?.view_punch;
    if (punch == null) this.sway.matrix.identity();
    else this.sway.matrix.makeRotationFromEuler(this.viewPunch.set(
      -punch[0] * RADIANS, sign * punch[1] * RADIANS, -sign * punch[2] * RADIANS, 'YXZ',
    ));
    // Offsets follow the punched view axes. Bob and sway compose locally after
    // that placement, so they do not orbit the user's profile translation.
    this.profileOffset.set(profile.offsetX, profile.offsetZ, -profile.offsetY).applyMatrix4(this.sway.matrix);
    this.sway.matrix.setPosition(this.profileOffset);
    if (frame.bobSway !== undefined) this.sway.matrix.multiply(frame.bobSway);
    this.sway.matrixWorldNeedsUpdate = true;
    // Weapon attachments sample the chain before Three traverses the scene.
    this.source.matrixWorldNeedsUpdate = true;
    const horizontal = frame.profile?.fov ?? player.motion?.viewmodel_fov ?? profile.fov;
    const { minFov, maxFov } = VIEWMODEL_CONFIG.camera;
    const fov = verticalFov(horizontal > minFov && horizontal < maxFov ? horizontal : CLASSIC_VIEWMODEL_PROFILE.fov);
    if (fov !== this.camera.fov) {
      this.camera.fov = fov;
      this.camera.updateProjectionMatrix();
    }
    viewmodelMotionAt(rig, motion, player, tick, this.tickRate, this.action);
    if (player.weapon_item !== null && this.action.clip === null) return false;
    primary.sample(this.action.clip, this.action.age, this.action.idle, this.action.idleAge);
    this.arms.updateSkin(primary);
    const weapon = this.weapon;
    if (weapon !== null) {
      setViewmodelTracks(this.tracks, this.action);
      const mount = weapon.mountBone(kit.viewmodelSkeleton, this.wpn);
      if (!weaponMatrix(primary, weapon.model.attach!, this.placement, mount)) return false;
      weapon.mesh.matrix.fromArray(this.placement);
      weapon.mesh.matrixWorldNeedsUpdate = true;
      weapon.evaluate(this.tracks, this.action.idle, this.action.idleAge);
      const track = motion.get(player.id);
      if (this.charm !== null && track !== undefined) {
        charmInertia(this.frames, track, player, tick, this.tickRate, this.inertialAcceleration);
        this.charm.update(frame.cameraToWorld, this.inertialAcceleration);
      }
      updateWeaponDisplay(weapon.display, activeInventoryItem(player));
      const materials = Array.isArray(weapon.mesh.material) ? weapon.mesh.material : [weapon.mesh.material];
      const ironsight = povIronsight(this.frames, player, tick, this.tickRate);
      for (const [index, source] of weapon.model.materials.entries()) {
        if (source.opacity !== undefined && source.opacity.mode !== 'constant') {
          materials[index]!.opacity = povIronsightOpacity(source.opacity, ironsight);
        }
      }
    }
    this.visible = true;
    return true;
  }

  /** The world pass already bound the aperture and the linear color target. */
  render(renderer: WebGPURenderer, width: number, height: number): void {
    if (!this.visible) return;
    const aspect = width / height;
    if (this.camera.aspect !== aspect) {
      this.camera.aspect = aspect;
      this.camera.updateProjectionMatrix();
    }
    this.shadows.render(renderer, this.arms!, this.weapon, this.worldLighting);
    renderer.clearDepth();
    renderer.render(this.scene, this.camera);
  }

  /** Reused pose matrix in the dedicated camera's coordinates. */
  getMuzzleAttachment(second = false): Matrix4 | null {
    if (!this.visible || this.weapon === null) return null;
    return second ? this.weapon.attachments.muzzleFlash2 : this.weapon.attachments.muzzleFlash;
  }

  getShellEjectAttachment(): Matrix4 | null {
    return this.visible ? this.weapon?.attachments.shellEject ?? null : null;
  }

  dispose(): void {
    this.shadows.dispose();
    this.setModels(null);
    this.resources.dispose();
    this.setReplay([], VIEWMODEL_CONFIG.defaultTickRate);
  }

  private prewarm(): void {
    if (this.rig === null || this.models === null) return;
    for (const [key, model] of this.models.weapons) {
      if (model?.role !== VIEWMODEL_CONFIG.roles.firstperson) continue;
      // First-person keys prefix the item definition before economy fields.
      const item = Number(VIEWMODEL_CONFIG.keyPrefixPattern.exec(key)?.[1]);
      if (!Number.isInteger(item) || this.preparedItems.has(item)) continue;
      prepareViewmodelActions(this.rig, item);
      this.preparedItems.add(item);
    }
  }

  private dropArms(): void {
    this.arms?.dispose();
    this.arms = null;
  }

  private dropWeapon(): void {
    this.charm?.dispose();
    this.charm = null;
    this.weapon?.dispose();
    this.weapon = null;
  }
}

type ShadowFigure = SkinnedPlayerFigure | HeldWeaponFigure;

type ViewmodelCaster =
  | {
    readonly kind: 'skinned';
    readonly source: SkinnedMesh;
    readonly proxy: SkinnedMesh;
    readonly bounds: SkinBounds;
    readonly materials: readonly MeshBasicNodeMaterial[];
  }
  | {
    readonly kind: 'rigid';
    readonly source: Mesh;
    readonly proxy: Mesh;
    readonly bounds: null;
    readonly materials: readonly MeshBasicNodeMaterial[];
  };

function materialMap(material: Material): Texture | null {
  return 'map' in material && material.map instanceof Texture ? material.map : null;
}

class ViewmodelSunShadow {
  private readonly camera = new OrthographicCamera();
  private readonly scene = new Scene();
  private readonly depth = new DepthTexture(VIEWMODEL_CONFIG.shadowEdge, VIEWMODEL_CONFIG.shadowEdge, UnsignedIntType);
  private readonly target = new RenderTarget(VIEWMODEL_CONFIG.shadowEdge, VIEWMODEL_CONFIG.shadowEdge, { depthTexture: this.depth });
  private readonly opaque = new MeshBasicNodeMaterial({ colorWrite: false, side: DoubleSide });
  private arms: ViewmodelCaster | null = null;
  private weapon: ViewmodelCaster | null = null;
  private readonly worldToEye = new Matrix3();
  private readonly sun = new Vector3();
  private readonly right = new Vector3();
  private readonly up = new Vector3();
  private readonly size = new Vector3();
  private readonly translation = new Vector3();
  private readonly lightToEye = new Matrix4();
  private readonly eyeToLight = new Matrix4();
  private readonly modelToLight = new Matrix4();
  private readonly boneToLight = new Matrix4();
  private readonly bounds = new Box3();
  private readonly meshBounds = new Box3();
  private readonly jointBox = new Box3();

  constructor(private readonly lighting: ViewmodelLightingUniforms) {
    this.depth.compareFunction = LessEqualCompare;
    this.depth.minFilter = this.depth.magFilter = LinearFilter;
    this.lighting.viewmodelSunShadow.value = this.depth;
  }

  private caster(existing: ViewmodelCaster | null, figure: ShadowFigure | null): ViewmodelCaster | null {
    if (existing?.source === figure?.mesh) return existing;
    existing?.proxy.removeFromParent();
    for (const material of existing?.materials ?? []) material.dispose();
    if (figure === null) return null;

    const source = figure.mesh;
    const materials: MeshBasicNodeMaterial[] = [];
    const depthMaterial = (material: Material): MeshBasicNodeMaterial => {
      if (!material.transparent && material.alphaTest === 0) return this.opaque;
      const depth = new MeshBasicNodeMaterial({
        colorWrite: false,
        side: DoubleSide,
        map: materialMap(material),
        alphaTest: material.alphaTest,
      });
      depth.visible = !material.transparent;
      materials.push(depth);
      return depth;
    };
    const depths = Array.isArray(source.material) ? source.material.map(depthMaterial) : [depthMaterial(source.material)];
    const material = depths.every((depth) => depth === this.opaque) ? this.opaque : depths;
    if (source instanceof SkinnedMesh) {
      const proxy = new SkinnedMesh(source.geometry, material);
      proxy.bindMode = source.bindMode;
      proxy.bind(source.skeleton, source.bindMatrix);
      proxy.matrixWorldAutoUpdate = false;
      proxy.frustumCulled = false;
      this.scene.add(proxy);
      return { kind: 'skinned', source, proxy, materials, bounds: skinBounds(figure.model) };
    }
    const proxy = new Mesh(source.geometry, material);
    if (source.geometry.boundingBox === null) source.geometry.computeBoundingBox();
    proxy.matrixWorldAutoUpdate = false;
    proxy.frustumCulled = false;
    this.scene.add(proxy);
    return { kind: 'rigid', source, proxy, materials, bounds: null };
  }

  private includeCaster(caster: ViewmodelCaster): void {
    const { boneMatrixStride, axes } = VIEWMODEL_CONFIG.shadow;
    caster.source.updateWorldMatrix(true, false);
    caster.proxy.matrixWorld.copy(caster.source.matrixWorld);
    const transform = this.modelToLight.multiplyMatrices(this.eyeToLight, caster.source.matrixWorld);
    if (caster.kind === 'rigid') {
      this.bounds.union(this.meshBounds.copy(caster.source.geometry.boundingBox!).applyMatrix4(transform));
      return;
    }
    const { source: skinned, bounds } = caster;
    // Joint support boxes bound weighted vertices without deforming the mesh on the CPU.
    this.meshBounds.makeEmpty();
    this.translation.setFromMatrixPosition(transform);
    transform.setPosition(0, 0, 0);
    for (const { offset, centre, halfSize } of bounds.support) {
      this.boneToLight.multiplyMatrices(transform, skinned.skeleton.bones[offset / boneMatrixStride]!.matrixWorld);
      this.jointBox.min.copy(centre).sub(halfSize);
      this.jointBox.max.copy(centre).add(halfSize);
      this.meshBounds.union(this.jointBox.applyMatrix4(this.boneToLight));
    }
    const { min, max } = this.meshBounds;
    for (const axis of axes) {
      min[axis] *= min[axis] < 0 ? bounds.maximumWeight : bounds.minimumWeight;
      max[axis] *= max[axis] > 0 ? bounds.maximumWeight : bounds.minimumWeight;
    }
    this.bounds.union(this.meshBounds.translate(this.translation));
  }

  render(renderer: WebGPURenderer, arms: SkinnedPlayerFigure, weapon: HeldWeaponFigure | null, world: PlayerLightingUniforms): void {
    const { shadowEdge, shadow: shadowCfg } = VIEWMODEL_CONFIG;
    this.lighting.hasViewmodelSunShadow.value = false;
    if (world.sunDirection.value.lengthSq() === 0 || world.sunColor.value.lengthSq() === 0) return;
    this.arms = this.caster(this.arms, arms);
    this.weapon = this.caster(this.weapon, weapon);
    this.worldToEye.copy(this.lighting.viewmodelToWorld.value).transpose();
    this.sun.copy(world.sunDirection.value).applyMatrix3(this.worldToEye).normalize();
    this.right.set(0, 1, 0);
    if (Math.abs(this.sun.y) > shadowCfg.upPoleThreshold) this.right.set(1, 0, 0);
    this.right.cross(this.sun).normalize();
    this.up.crossVectors(this.sun, this.right);
    this.lightToEye.makeBasis(this.right, this.up, this.sun);
    this.eyeToLight.copy(this.lightToEye).transpose();
    this.bounds.makeEmpty();
    this.includeCaster(this.arms!);
    if (this.weapon !== null) this.includeCaster(this.weapon);

    const { min, max } = this.bounds;
    const camera = this.camera;
    const coordinateSystem = renderer.coordinateSystem ?? WebGLCoordinateSystem;
    camera.coordinateSystem = coordinateSystem;
    // Quantize the extent and snap origin in the fixed light basis.
    const { x: width, y: height } = this.bounds.getSize(this.size).addScalar(shadowCfg.boundsPadding).ceil();
    const texelX = width / shadowEdge, texelY = height / shadowEdge;
    const x = Math.round((min.x + max.x) * 0.5 / texelX) * texelX;
    const y = Math.round((min.y + max.y) * 0.5 / texelY) * texelY;
    camera.position.set(x, y, max.z + shadowCfg.cameraZOffset).applyMatrix4(this.lightToEye);
    camera.quaternion.setFromRotationMatrix(this.lightToEye);
    camera.left = -width * 0.5;
    camera.right = width * 0.5;
    camera.bottom = -height * 0.5;
    camera.top = height * 0.5;
    camera.near = shadowCfg.cameraNear;
    camera.far = max.z - min.z + shadowCfg.cameraFarPadding;
    camera.updateProjectionMatrix();
    camera.updateMatrixWorld();
    this.lighting.viewmodelSunMatrix.value.multiplyMatrices(camera.projectionMatrix, camera.matrixWorldInverse);
    this.lighting.viewmodelSunBias.value = Math.max(texelX, texelY) / (camera.far - camera.near);
    if (coordinateSystem === WebGPUCoordinateSystem) this.lighting.viewmodelSunDepthRemap.value.set(...shadowCfg.webGpuDepthRemap);
    else this.lighting.viewmodelSunDepthRemap.value.set(...shadowCfg.webGlDepthRemap);

    const previous = renderer.getRenderTarget();
    const face = renderer.getActiveCubeFace();
    const mip = renderer.getActiveMipmapLevel();
    const autoClear = renderer.autoClear;
    renderer.autoClear = false;
    try {
      renderer.setRenderTarget(this.target);
      renderer.clearDepth();
      renderer.render(this.scene, camera);
    } finally {
      renderer.setRenderTarget(previous, face, mip);
      renderer.autoClear = autoClear;
    }
    this.lighting.hasViewmodelSunShadow.value = true;
  }

  dispose(): void {
    this.arms = this.caster(this.arms, null);
    this.weapon = this.caster(this.weapon, null);
    this.target.dispose();
    this.opaque.dispose();
    this.lighting.viewmodelSunShadow.value = null;
    this.lighting.hasViewmodelSunShadow.value = false;
  }
}
