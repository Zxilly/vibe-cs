import { Euler, Matrix4, type Group } from 'three';
import type { WebGPURenderer } from 'three/webgpu';

import type { UtilitySpriteAtlas } from '../../data/utilitySpriteBinary';
import type { ReplayFrameRecord, ReplayPlayerRecord } from '../../shared/desktop/dto';
import { interpolateReplayFrame } from '../map/replayModel';
import { SHELL_SECONDS, type CombatShot, type ResolveCombatAttachments } from './combatEffects';
import type { PlayerFigures, PlayerModels } from './playerFigures';
import { PovScreenOverlayPass, type PovScreenOverlay } from './povOptics';
import { VIEWPORT_CONFIG } from './scene3dConstants';
import type { PovSwaySample } from './SceneCameraRig';
import type { Scene3DState } from './types';
import { FirstPersonViewmodelRenderer } from './viewmodelRenderer';
import type { MapDecalSurface } from './worldDecals';

export interface ViewmodelPrepareContext {
  readonly state: Scene3DState;
  readonly tick: number;
  readonly models: PlayerModels | null;
  readonly supportsCapability: (extension: string) => boolean;
  readonly figures: PlayerFigures;
  readonly combatViewmodel: Group;
  readonly cameraMatrixWorld: Matrix4;
}

export interface CombatAttachmentContext extends ViewmodelPrepareContext {
  readonly frame: ReplayFrameRecord | null;
  readonly getActorGroup: (playerId: string) => Group | null;
  readonly surface: MapDecalSurface | null;
  readonly sampleSway: (state: Scene3DState, player: ReplayPlayerRecord, tick: number) => PovSwaySample;
}

/** Owns first-person viewmodel rendering, POV screen overlay pass, sway matrix, and shell ejection attachment caches. */
export class SceneFirstPersonRig {
  povPlayer: ReplayPlayerRecord | null = null;
  povOverlay: PovScreenOverlay | null = null;

  private viewmodel: FirstPersonViewmodelRenderer | null = null;
  private overlay: PovScreenOverlayPass | null = null;
  private nativeSprites: UtilitySpriteAtlas | null = null;
  private readonly bob = new Matrix4();
  private readonly bobRotation = new Euler();
  private readonly worldShells = new Map<string, { matrix: Matrix4; floorY: number } | null>();
  private readonly viewmodelShells = new Map<string, Matrix4 | null>();
  private restoreViewmodel = false;

  setPovState(
    player: ReplayPlayerRecord | null,
    overlay: PovScreenOverlay | null,
    sway: PovSwaySample | null,
  ): void {
    this.povPlayer = player;
    this.povOverlay = overlay;
    if (sway !== null) this.applySway(sway);
  }

  applySway(sway: PovSwaySample): void {
    const radians = Math.PI / 180;
    this.bobRotation.set(sway.pitch * radians, sway.yaw * radians, sway.roll * radians);
    this.bob.makeRotationFromEuler(this.bobRotation).setPosition(sway.x, sway.y, sway.z);
  }

  clearShellCaches(): void {
    this.worldShells.clear();
    this.viewmodelShells.clear();
  }

  setReplay(state: Scene3DState): void {
    this.clearShellCaches();
    this.viewmodel?.setReplay(state.frames, state.tickRate, state.replayEvents);
  }

  setModels(models: PlayerModels | null): void {
    this.clearShellCaches();
    this.viewmodel?.setModels(models);
  }

  setNativeSprites(atlas: UtilitySpriteAtlas | null): void {
    this.nativeSprites = atlas;
    this.overlay?.setNativeSprites(atlas);
  }

  disposeViewmodel(): void {
    this.viewmodel?.dispose();
    this.viewmodel = null;
  }

  prepareViewmodel(context: ViewmodelPrepareContext): boolean {
    const player = this.povPlayer;
    if (player === null || !context.state.showPlayers || context.models === null) return false;
    if (this.viewmodel === null) {
      this.viewmodel = new FirstPersonViewmodelRenderer(context.supportsCapability, context.figures.uniforms);
      this.viewmodel.scene.add(context.combatViewmodel);
      this.viewmodel.setModels(context.models);
      this.viewmodel.setReplay(context.state.frames, context.state.tickRate, context.state.replayEvents);
    }
    this.viewmodel.update({
      player,
      tick: context.tick,
      cameraToWorld: context.cameraMatrixWorld,
      bobSway: this.bob,
      hideViewModel: this.povOverlay?.hideViewModelWhenZoomed === true,
    });
    return this.viewmodel.isVisible;
  }

  createCombatAttachmentResolver(context: CombatAttachmentContext): ResolveCombatAttachments {
    return (shot, perspective, out, shellTick) => {
      const { state, frame, tick: lastTick, figures } = context;
      if (!state.showPlayers) return;
      const observed = this.povPlayer?.id === shot.actorId;
      const actorGroup = context.getActorGroup(shot.actorId);
      const world = perspective === 'world';
      const held = frame?.players.find((player) => player.id === shot.actorId)?.weapon_item;
      const live = world && held === shot.weaponItem
        ? figures.getActorWeaponAttachments(shot.actorId, observed ? (actorGroup ?? undefined) : undefined)
        : null;
      const freshMuzzle = lastTick - shot.tick < VIEWPORT_CONFIG.freshMuzzleSeconds * state.tickRate;
      if (!world && freshMuzzle && held === shot.weaponItem) {
        this.restoreCurrentViewmodel(context);
      }
      const muzzle = !freshMuzzle
        ? null
        : world
          ? (shot.secondary ? live?.muzzleFlash2 : live?.muzzleFlash)
          : held === shot.weaponItem
            ? this.viewmodel?.getMuzzleAttachment(shot.secondary)
            : null;
      if (muzzle != null) {
        out.hasMuzzle = true;
        out.muzzle.setFromMatrixPosition(muzzle);
        out.muzzleDirection.setFromMatrixColumn(muzzle, 0).normalize();
      }
      if (shellTick > lastTick || lastTick - shellTick >= SHELL_SECONDS * state.tickRate) return;
      const ejection = world ? this.worldShell(shot, shellTick, context) : null;
      const shell = world ? ejection?.matrix : this.viewmodelShell(shot, shellTick, context);
      if (shell != null) {
        out.hasShell = true;
        out.shell.setFromMatrixPosition(shell);
        out.shellDirection.setFromMatrixColumn(shell, 0).normalize();
        out.shellFloorY = ejection?.floorY ?? -Infinity;
      }
    };
  }

  restoreCurrentViewmodel(context: CombatAttachmentContext): void {
    if (!this.restoreViewmodel || this.povPlayer === null) return;
    this.applySway(context.sampleSway(context.state, this.povPlayer, context.tick));
    this.prepareViewmodel(context);
    this.restoreViewmodel = false;
  }

  renderViewmodel(renderer: WebGPURenderer, width: number, height: number): void {
    this.viewmodel?.render(renderer, width, height);
  }

  renderOverlay(renderer: WebGPURenderer, width: number, height: number): void {
    const overlay = this.povOverlay;
    if (
      overlay === null
      || !(
        overlay.scopeAlpha > 0
        || overlay.scopeTransition !== undefined
        || overlay.rifleScope !== undefined
        || overlay.flashRemaining > 0
        || overlay.flashCaptureOnsetTick !== undefined
      )
    ) {
      return;
    }
    if (this.overlay === null) {
      this.overlay = new PovScreenOverlayPass();
      this.overlay.setNativeSprites(this.nativeSprites);
    }
    this.overlay.render(renderer, width, height, overlay);
  }

  dispose(): void {
    this.disposeViewmodel();
    this.overlay?.dispose();
    this.overlay = null;
    this.clearShellCaches();
  }

  private playerAtShot(state: Scene3DState, shot: CombatShot, tick: number): ReplayPlayerRecord | undefined {
    const sample = interpolateReplayFrame(state.frames, tick, state.tickRate);
    return sample?.players.find((player) => player.id === shot.actorId && player.alive && player.weapon_item === shot.weaponItem);
  }

  private worldShell(shot: CombatShot, tick: number, context: CombatAttachmentContext) {
    const key = `${shot.id}/${tick}`;
    const cached = this.worldShells.get(key);
    if (cached !== undefined) return cached;
    const player = this.playerAtShot(context.state, shot, tick);
    const pose = player === undefined
      ? null
      : context.figures.sampleShellEjectAttachment(player, context.state.frames, context.state.tickRate, tick, context.state.replayEvents);
    let saved: { matrix: Matrix4; floorY: number } | null = null;
    if (pose !== null) {
      const e = pose.elements;
      const floor = context.surface?.ground([e[12], -e[14], e[13]], VIEWPORT_CONFIG.shellGroundQueryDistance);
      saved = { matrix: pose.clone(), floorY: floor?.position[2] ?? -Infinity };
    }
    if (this.worldShells.size >= VIEWPORT_CONFIG.shellCacheLimit) {
      const oldest = this.worldShells.keys().next().value;
      if (oldest !== undefined) this.worldShells.delete(oldest);
    }
    this.worldShells.set(key, saved);
    return saved;
  }

  private viewmodelShell(shot: CombatShot, tick: number, context: CombatAttachmentContext): Matrix4 | null {
    const key = `${shot.id}/${tick}`;
    const cached = this.viewmodelShells.get(key);
    if (cached !== undefined) return cached;
    const player = this.playerAtShot(context.state, shot, tick);
    let shell: Matrix4 | null = null;
    if (player !== undefined && this.viewmodel !== null) {
      if (tick === context.tick) {
        this.restoreCurrentViewmodel(context);
      } else {
        this.applySway(context.sampleSway(context.state, player, tick));
        this.viewmodel.update({ player, tick, cameraToWorld: context.cameraMatrixWorld, bobSway: this.bob });
        this.restoreViewmodel = true;
      }
      shell = this.viewmodel.getShellEjectAttachment()?.clone() ?? null;
    }
    if (this.viewmodelShells.size >= VIEWPORT_CONFIG.viewmodelShellCacheLimit) {
      const oldest = this.viewmodelShells.keys().next().value;
      if (oldest !== undefined) this.viewmodelShells.delete(oldest);
    }
    this.viewmodelShells.set(key, shell);
    return shell;
  }
}
