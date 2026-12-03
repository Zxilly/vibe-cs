import { Group, Matrix4, PerspectiveCamera, Scene, Vector4, type WebGLRenderer } from 'three';

import type { NativePlayerKit, SkinnedModel } from '../../data/playerAssetBinary';
import type { ReplayFrameRecord, ReplayPlayerRecord } from '../../shared/desktop/dto';
import { HeldWeaponFigure, PlayerModelResources, SkinnedPlayerFigure, type PlayerModels } from './playerFigures';
import { activeInventoryItem, playerAgentKey, playerWeaponKey } from './playerLooks';
import { viewmodelLightingUniforms, type PlayerLightingUniforms } from './playerMaterials';
import {
  ClipSkeletonPose, createPoseRig, playerDeadAt, playerMotion, prepareViewmodelActions, setViewmodelTracks, viewmodelMotionAt, weaponMatrix,
  type PlayerMotion, type PlayerReplayEvents, type PoseRig, type ViewmodelAction, type WeaponTracks,
} from './playerPose';
import { verticalFov } from './sceneMath';
import { updateWeaponDisplay } from './weaponDisplay';

const DEFAULT_FOV = 68;
/** Source's lateral, forward and vertical offsets expressed in the camera basis. */
const OFFSET_X = 2.5;
const OFFSET_Y = 0;
const OFFSET_Z = -1.5;

export interface ViewmodelFrame {
  readonly player: ReplayPlayerRecord | null;
  readonly tick: number;
  /** The resolved in-eye camera's world matrix. Its translation stays in the world pass. */
  readonly cameraToWorld: Matrix4;
  readonly hideViewModel?: boolean;
  readonly leftHanded?: boolean;
  /** An optional camera-local transform evaluated at the same replay tick. */
  readonly bobSway?: Matrix4;
}

/** Bottom-left origin, in pixels of the currently bound framebuffer. */
export type ViewmodelViewport = readonly [x: number, y: number, width: number, height: number];

/** Owns the depth-separated in-eye pass and borrows the world figures' map lighting. */
export class FirstPersonViewmodelRenderer {
  readonly scene = new Scene();
  readonly camera = new PerspectiveCamera(verticalFov(DEFAULT_FOV), 4 / 3, 0.5, 128);
  readonly lighting = viewmodelLightingUniforms();

  private readonly mirror = new Group();
  private readonly sway = new Group();
  private readonly source = new Group();
  private readonly resources: PlayerModelResources;
  private readonly placement = new Float32Array(16);
  private readonly viewport = new Vector4();
  private readonly scissor = new Vector4();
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

  constructor(supports: (extension: string) => boolean, private readonly worldLighting: PlayerLightingUniforms) {
    this.resources = new PlayerModelResources(supports, worldLighting, this.lighting);
    // +X forward, +Y left, +Z up in Source becomes -Z, -X, +Y in eye space.
    this.source.matrixAutoUpdate = false;
    this.source.matrix.set(
      0, -1, 0, OFFSET_X,
      0, 0, 1, OFFSET_Z,
      -1, 0, 0, -OFFSET_Y,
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

  /** Poses the observed subject. Returns false while the requested appearance cannot be drawn. */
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
    this.mirror.scale.x = (frame.leftHanded ?? player.motion?.left_handed) === true ? -1 : 1;
    if (frame.bobSway === undefined) this.sway.matrix.identity();
    else this.sway.matrix.copy(frame.bobSway);
    this.sway.matrixWorldNeedsUpdate = true;
    this.source.matrixWorldNeedsUpdate = true;
    const horizontal = player.motion?.viewmodel_fov ?? DEFAULT_FOV;
    const fov = verticalFov(horizontal > 0 && horizontal < 180 ? horizontal : DEFAULT_FOV);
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

  /** Draws into the caller's color target, clearing only aperture depth when requested. */
  render(renderer: WebGLRenderer, viewportRect: ViewmodelViewport, clearDepth: boolean): void {
    const [x, y, width, height] = viewportRect;
    if (!this.visible || width <= 0 || height <= 0) return;
    if (this.camera.aspect !== width / height) {
      this.camera.aspect = width / height;
      this.camera.updateProjectionMatrix();
    }
    const target = renderer.getRenderTarget();
    const cubeFace = renderer.getActiveCubeFace();
    const mip = renderer.getActiveMipmapLevel();
    const ratio = renderer.getPixelRatio();
    const scissorTest = renderer.getScissorTest();
    const autoClear = renderer.autoClear;
    renderer.getViewport(this.viewport);
    renderer.getScissor(this.scissor);
    try {
      renderer.setViewport(x / ratio, y / ratio, width / ratio, height / ratio);
      renderer.setScissor(x / ratio, y / ratio, width / ratio, height / ratio);
      renderer.setScissorTest(true);
      renderer.autoClear = false;
      if (clearDepth) renderer.clearDepth();
      renderer.render(this.scene, this.camera);
    } finally {
      renderer.autoClear = autoClear;
      renderer.setViewport(this.viewport);
      renderer.setScissor(this.scissor);
      renderer.setScissorTest(scissorTest);
      if (target !== null) renderer.setRenderTarget(target, cubeFace, mip);
    }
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
