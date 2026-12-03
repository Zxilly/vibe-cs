import {
  Box3, DepthTexture, DoubleSide, Euler, Group, LessEqualCompare, Matrix3, Matrix4, Mesh, MeshBasicMaterial,
  MeshDepthMaterial, NearestFilter, OrthographicCamera, PerspectiveCamera, Scene, SkinnedMesh, UnsignedIntType, Vector3, WebGLRenderTarget,
  type Material, type WebGLRenderer,
} from 'three';

import type { NativePlayerKit, SkinnedModel } from '../../data/playerAssetBinary';
import type { ReplayFrameRecord, ReplayPlayerRecord } from '../../shared/desktop/dto';
import { HeldWeaponFigure, PlayerModelResources, SkinnedPlayerFigure, type PlayerModels } from './playerFigures';
import { activeInventoryItem, playerAgentKey, playerWeaponKey } from './playerLooks';
import { viewmodelLightingUniforms, type PlayerLightingUniforms, type ViewmodelLightingUniforms } from './playerMaterials';
import {
  ClipSkeletonPose, createPoseRig, playerDeadAt, playerMotion, prepareViewmodelActions, setViewmodelTracks, viewmodelMotionAt, weaponMatrix,
  type PlayerMotion, type PlayerReplayEvents, type PoseRig, type ViewmodelAction, type WeaponTracks,
} from './playerPose';
import { verticalFov } from './sceneMath';
import { skinBounds, type SkinBounds } from './skinBounds';
import { updateWeaponDisplay } from './weaponDisplay';

const SHADOW_EDGE = 512;
const RADIANS = Math.PI / 180;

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
  readonly camera = new PerspectiveCamera(verticalFov(CLASSIC_VIEWMODEL_PROFILE.fov), 4 / 3, 0.5, 128);
  readonly lighting = viewmodelLightingUniforms();

  private readonly mirror = new Group();
  private readonly sway = new Group();
  private readonly source = new Group();
  private readonly viewPunch = new Euler();
  private readonly profileOffset = new Vector3();
  private readonly resources: PlayerModelResources;
  private readonly shadows = new ViewmodelSunShadow(this.lighting);
  private readonly placement = new Float32Array(16);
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
  private frames: readonly ReplayFrameRecord[] = [];
  private tickRate = 64;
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
      this.wpn = kit?.viewmodelSkeleton.bones.findIndex((name) => name.toLowerCase() === 'wpn') ?? -1;
      this.preparedItems.clear();
      this.motion = this.rig === null ? null : playerMotion(this.rig, this.frames, this.tickRate, this.events);
    }
    const kept = new Set<SkinnedModel>();
    for (const model of models?.agents.values() ?? []) if (model?.role === 'firstperson') kept.add(model);
    for (const model of models?.weapons.values() ?? []) if (model?.role === 'firstperson') kept.add(model);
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
    const agentKey = playerAgentKey(player, 'firstperson');
    const weaponKey = playerWeaponKey(player, 'firstperson');
    const arms = agentKey === null ? null : models.agents.get(agentKey) ?? null;
    const held = weaponKey === null ? null : models.weapons.get(weaponKey) ?? null;
    if (this.arms?.model !== arms) {
      this.dropArms();
      if (arms?.role === 'firstperson') {
        const resources = this.resources.upload(arms);
        if (resources !== null) {
          this.arms = new SkinnedPlayerFigure(arms, resources, kit.viewmodelSkeleton);
          this.source.add(this.arms.mesh);
        }
      }
    }
    if (this.weapon?.model !== held) {
      this.dropWeapon();
      if (held?.role === 'firstperson') {
        const resources = this.resources.upload(held);
        if (resources !== null) {
          this.weapon = new HeldWeaponFigure(held, resources, kit, this.worldLighting, this.lighting);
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
    const fov = verticalFov(horizontal > 0 && horizontal < 180 ? horizontal : CLASSIC_VIEWMODEL_PROFILE.fov);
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
      updateWeaponDisplay(weapon.display, activeInventoryItem(player));
    }
    this.visible = true;
    return true;
  }

  /** The world pass already bound the aperture and the linear color target. */
  render(renderer: WebGLRenderer, width: number, height: number): void {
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
    this.setReplay([], 64);
  }

  private prewarm(): void {
    if (this.rig === null || this.models === null) return;
    for (const [key, model] of this.models.weapons) {
      if (model?.role !== 'firstperson') continue;
      // First-person keys prefix the item definition before economy fields.
      const item = Number(/^firstperson\/(\d+)/u.exec(key)?.[1]);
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
    this.weapon?.dispose();
    this.weapon = null;
  }
}

type ShadowFigure = SkinnedPlayerFigure | HeldWeaponFigure;

interface ViewmodelCaster {
  readonly source: Mesh;
  readonly proxy: Mesh;
  readonly bounds: SkinBounds | null;
  readonly materials: readonly MeshDepthMaterial[];
}

class ViewmodelSunShadow {
  private readonly camera = new OrthographicCamera();
  private readonly scene = new Scene();
  private readonly depth = new DepthTexture(SHADOW_EDGE, SHADOW_EDGE, UnsignedIntType);
  private readonly target = new WebGLRenderTarget(SHADOW_EDGE, SHADOW_EDGE, { depthTexture: this.depth });
  private readonly opaque = new MeshDepthMaterial({ colorWrite: false, side: DoubleSide });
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
    this.depth.minFilter = this.depth.magFilter = NearestFilter;
    this.lighting.viewmodelSunShadow.value = this.depth;
  }

  private caster(existing: ViewmodelCaster | null, figure: ShadowFigure | null): ViewmodelCaster | null {
    if (existing?.source === figure?.mesh) return existing;
    existing?.proxy.removeFromParent();
    for (const material of existing?.materials ?? []) material.dispose();
    if (figure === null) return null;

    const source = figure.mesh;
    const materials: MeshDepthMaterial[] = [];
    const depthMaterial = (material: Material): MeshDepthMaterial => {
      if (!(material instanceof MeshBasicMaterial) || (!material.transparent && material.alphaTest === 0)) return this.opaque;
      const depth = new MeshDepthMaterial({ colorWrite: false, side: DoubleSide, map: material.map, alphaTest: material.alphaTest });
      depth.visible = !material.transparent;
      materials.push(depth);
      return depth;
    };
    const depths = Array.isArray(source.material) ? source.material.map(depthMaterial) : [depthMaterial(source.material)];
    const material = depths.every((depth) => depth === this.opaque) ? this.opaque : depths;
    let proxy: Mesh;
    let bounds: SkinBounds | null = null;
    if (source instanceof SkinnedMesh) {
      const skinned = new SkinnedMesh(source.geometry, material);
      skinned.bindMode = source.bindMode;
      skinned.bind(source.skeleton, source.bindMatrix);
      proxy = skinned;
      bounds = skinBounds(figure.model);
    } else {
      proxy = new Mesh(source.geometry, material);
      if (source.geometry.boundingBox === null) source.geometry.computeBoundingBox();
    }
    proxy.matrixWorldAutoUpdate = false;
    proxy.frustumCulled = false;
    this.scene.add(proxy);
    return { source, proxy, materials, bounds };
  }

  private includeCaster({ source, proxy, bounds }: ViewmodelCaster): void {
    source.updateWorldMatrix(true, false);
    proxy.matrixWorld.copy(source.matrixWorld);
    const transform = this.modelToLight.multiplyMatrices(this.eyeToLight, source.matrixWorld);
    if (bounds === null) {
      this.bounds.union(this.meshBounds.copy(source.geometry.boundingBox!).applyMatrix4(transform));
      return;
    }
    const skinned = source as SkinnedMesh;
    // Joint support boxes bound weighted vertices without deforming the mesh on the CPU.
    this.meshBounds.makeEmpty();
    this.translation.setFromMatrixPosition(transform);
    transform.setPosition(0, 0, 0);
    for (const { offset, centre, halfSize } of bounds.support) {
      this.boneToLight.multiplyMatrices(transform, skinned.skeleton.bones[offset / 16]!.matrixWorld);
      this.jointBox.min.copy(centre).sub(halfSize);
      this.jointBox.max.copy(centre).add(halfSize);
      this.meshBounds.union(this.jointBox.applyMatrix4(this.boneToLight));
    }
    const { min, max } = this.meshBounds;
    for (const axis of ['x', 'y', 'z'] as const) {
      min[axis] *= min[axis] < 0 ? bounds.maximumWeight : bounds.minimumWeight;
      max[axis] *= max[axis] > 0 ? bounds.maximumWeight : bounds.minimumWeight;
    }
    this.bounds.union(this.meshBounds.translate(this.translation));
  }

  render(renderer: WebGLRenderer, arms: SkinnedPlayerFigure, weapon: HeldWeaponFigure | null, world: PlayerLightingUniforms): void {
    this.lighting.hasViewmodelSunShadow.value = false;
    if (world.sunDirection.value.lengthSq() === 0 || world.sunColor.value.lengthSq() === 0) return;
    this.arms = this.caster(this.arms, arms);
    this.weapon = this.caster(this.weapon, weapon);
    this.worldToEye.copy(this.lighting.viewmodelToWorld.value).transpose();
    this.sun.copy(world.sunDirection.value).applyMatrix3(this.worldToEye).normalize();
    this.right.set(0, 1, 0);
    if (Math.abs(this.sun.y) > 0.99) this.right.set(1, 0, 0);
    this.right.cross(this.sun).normalize();
    this.up.crossVectors(this.sun, this.right);
    this.lightToEye.makeBasis(this.right, this.up, this.sun);
    this.eyeToLight.copy(this.lightToEye).transpose();
    this.bounds.makeEmpty();
    this.includeCaster(this.arms!);
    if (this.weapon !== null) this.includeCaster(this.weapon);

    const { min, max } = this.bounds;
    const camera = this.camera;
    // Quantize the extent and snap origin in the fixed light basis.
    const { x: width, y: height } = this.bounds.getSize(this.size).addScalar(1).ceil();
    const texelX = width / SHADOW_EDGE, texelY = height / SHADOW_EDGE;
    const x = Math.round((min.x + max.x) * 0.5 / texelX) * texelX;
    const y = Math.round((min.y + max.y) * 0.5 / texelY) * texelY;
    camera.position.set(x, y, max.z + 1).applyMatrix4(this.lightToEye);
    camera.quaternion.setFromRotationMatrix(this.lightToEye);
    camera.left = -width * 0.5;
    camera.right = width * 0.5;
    camera.bottom = -height * 0.5;
    camera.top = height * 0.5;
    camera.near = 0.5;
    camera.far = max.z - min.z + 2;
    camera.updateProjectionMatrix();
    camera.updateMatrixWorld();
    this.lighting.viewmodelSunMatrix.value.multiplyMatrices(camera.projectionMatrix, camera.matrixWorldInverse);
    this.lighting.viewmodelSunBias.value = Math.max(texelX, texelY) / (camera.far - camera.near);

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
