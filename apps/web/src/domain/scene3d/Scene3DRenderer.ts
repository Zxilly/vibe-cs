/** Loaded only by the mounted 3D viewport. No React or independent playback clock. */
import { Scene } from 'three';

import type { MapLightProbe, MapScene } from '../../data/mapSceneBinary';
import type { UtilitySpriteAtlas } from '../../data/utilitySpriteBinary';
import type { ReplayFrameRecord, ReplayPlayerRecord } from '../../shared/desktop/dto';
import { interpolateReplayFrame } from '../map/replayModel';
import { CombatEffectsRenderer } from './combatEffects';
import type { PlayerModels } from './playerFigures';
import { GPU_CAPABILITY } from './scene3dConstants';
import type { Scene3DQualitySettings } from './scene3dQuality';
import { SceneActorStage } from './SceneActorStage';
import { SceneCameraRig } from './SceneCameraRig';
import { SceneFirstPersonRig } from './SceneFirstPersonRig';
import { SceneFramePipeline } from './SceneFramePipeline';
import { SceneViewportHost, type Scene3DThemeColors } from './SceneViewportHost';
import { SceneWorldStage, type MapStageContext } from './SceneWorldStage';
import type { Scene3DState } from './types';

/** Thin facade composing the 6 focused 3D viewport subsystems behind Scene3DView's public contract. */
export class Scene3DRenderer {
  private readonly scene = new Scene();
  private readonly combat = new CombatEffectsRenderer();
  private readonly pipeline: SceneFramePipeline;
  private readonly actorStage: SceneActorStage;
  private readonly worldStage: SceneWorldStage;
  private readonly cameraRig: SceneCameraRig;
  private readonly firstPerson = new SceneFirstPersonRig();
  private readonly host: SceneViewportHost;
  private readonly shadowHooks;

  private state: Scene3DState | null = null;
  private frame: ReplayFrameRecord | null = null;
  private lastTick = NaN;
  private presentationHeld = false;
  private stopped = false;
  private disposed = false;

  constructor(
    canvas: HTMLCanvasElement,
    private readonly onSelect: (playerId: string) => void,
    private readonly onContextLost: () => void,
    private readonly onFramePresented: (tick: number) => void,
  ) {
    this.scene.matrixAutoUpdate = false;
    this.scene.add(this.combat.world);

    this.pipeline = new SceneFramePipeline(canvas, this.scene, () => {
      if (!this.stopped) this.handleDeviceLost();
    });
    this.actorStage = new SceneActorStage(this.scene, this.pipeline.supportsCapability, this.combat.pointLights);
    this.worldStage = new SceneWorldStage(this.scene, (item, anchor, weaponKey) => this.actorStage.figures.prop(item, anchor, weaponKey));
    this.shadowHooks = this.pipeline.createShadowHooks(this.worldStage.effects.smokeShadows, this.combat.pointLights);
    this.cameraRig = new SceneCameraRig(canvas, this.scene, () => this.host.markDirty());

    this.host = new SceneViewportHost(canvas, {
      onResize: (width, height) => this.cameraRig.setAspect(width / height),
      onThemeChange: (theme) => this.applyTheme(theme),
      onPick: (ndc) => {
        const playerId = this.actorStage.pickActor(ndc, this.cameraRig.camera);
        if (playerId !== null) this.onSelect(playerId);
      },
      onFrame: (_nowMs, deltaSeconds) => this.stepFrame(deltaSeconds),
      onContextLost: () => this.handleDeviceLost(),
      getCameraAspectRatio: () => (this.state?.mode === 'camera' ? this.state.cameraAspectRatio : null),
    });
    this.host.refreshTheme();
  }

  init(): Promise<void> {
    return this.pipeline.init({
      isStopped: () => this.stopped,
      effects: this.worldStage.effects,
      figuresUniforms: this.actorStage.figures.uniforms,
      onInitialized: () => {
        this.worldStage.stagePending(this.stageContext());
        this.host.markDirty();
        this.host.start();
      },
    });
  }

  setQuality(quality: Scene3DQualitySettings): void {
    this.pipeline.setQuality(quality, this.worldStage.staging !== null);
    this.worldStage.setQuality(quality);
    this.host.markDirty();
  }

  setState(state: Scene3DState): void {
    const previous = this.state;
    this.state = state;
    this.host.setContinuous(state.readTick !== null);

    if (previous?.dynamicProps !== state.dynamicProps) {
      this.lastTick = NaN;
      this.actorStage.clearPhysicsPaths();
    }
    if (
      previous?.frames !== state.frames || previous.mode !== state.mode || previous.selectedPlayerId !== state.selectedPlayerId
      || previous.cameraSamples !== state.cameraSamples || previous.cameraAspectRatio !== state.cameraAspectRatio
      || previous.cutaway !== state.cutaway || previous.tickRate !== state.tickRate || previous.seekRevision !== state.seekRevision
    ) {
      this.cameraRig.resetExposure();
      this.pipeline.resetPostHistory();
      this.host.markDirty();
    }
    if (
      previous?.frames !== state.frames || previous.mode !== state.mode || previous.selectedPlayerId !== state.selectedPlayerId
      || previous.cutaway !== state.cutaway || previous.showPlayers !== state.showPlayers || previous.showUtilities !== state.showUtilities
      || previous.showBomb !== state.showBomb
      || previous.cameraSamples !== state.cameraSamples || previous.cameraAspectRatio !== state.cameraAspectRatio
      || previous.cameraDiagnostics !== state.cameraDiagnostics
    ) {
      this.host.markDirty();
    }
    if (previous?.frames !== state.frames) {
      this.worldStage.setReplayFrames(state.frames);
      this.cameraRig.invalidateFraming();
    }
    if (
      previous?.frames !== state.frames || previous.replayEvents !== state.replayEvents || previous.rounds !== state.rounds
      || previous.bulletTraces !== state.bulletTraces || previous.heDetonations !== state.heDetonations || previous.tickRate !== state.tickRate
    ) {
      this.worldStage.resetRound();
      this.firstPerson.setReplay(state);
      this.lastTick = NaN;
    }
    if (state.mode !== 'camera' || state.cameraSamples !== null) {
      this.firstPerson.disposeViewmodel();
    }
    if (previous?.cameraSamples !== state.cameraSamples || previous.cameraDiagnostics !== state.cameraDiagnostics) {
      this.cameraRig.setCameraPath(state.cameraSamples, state.cameraDiagnostics);
    }
    if (previous?.mode !== state.mode || previous.selectedPlayerId !== state.selectedPlayerId) {
      this.lastTick = NaN;
      this.cameraRig.onModeOrSelectionChanged(previous?.mode);
    }
    if (
      previous?.frames !== state.frames || previous.showPlayers !== state.showPlayers || previous.showUtilities !== state.showUtilities
      || previous.showBomb !== state.showBomb || previous.cameraSamples !== state.cameraSamples
      || previous.heDetonations !== state.heDetonations || previous.bulletTraces !== state.bulletTraces
      || previous.tickRate !== state.tickRate
    ) {
      this.lastTick = NaN;
    }
  }

  /** A previously presented pool slot keeps its actual framebuffer unchanged. */
  setPresentationHeld(held: boolean): void {
    if (this.presentationHeld === held) return;
    this.presentationHeld = held;
    if (!held) {
      this.cameraRig.resetExposure();
      this.pipeline.resetPostHistory();
      this.host.markDirty();
    }
  }

  /** The agents and weapons to draw players with; null when they are unavailable, which draws none. */
  setPlayerModels(models: PlayerModels | null): void {
    this.actorStage.setModels(models);
    this.firstPerson.setModels(models);
    this.worldStage.onPlayerModelsChanged();
    this.lastTick = NaN;
    this.host.markDirty();
  }

  setUtilitySprites(atlas: UtilitySpriteAtlas | null): void {
    const supportsBptc = this.pipeline.supportsBptc();
    const sprites = atlas !== null && this.pipeline.supportsCapability(GPU_CAPABILITY.s3tcSrgb) ? atlas : null;
    const linearSprites = atlas !== null && this.pipeline.supportsCapability(GPU_CAPABILITY.s3tc) ? atlas : null;
    this.worldStage.setUtilitySprites(sprites, linearSprites, supportsBptc, atlas);
    this.firstPerson.setNativeSprites(atlas);
    this.combat.setNativeSprites(linearSprites);
    this.lastTick = NaN;
    this.host.markDirty();
  }

  setLightProbes(probes: readonly MapLightProbe[] | null): void {
    const volume = this.worldStage.map === null ? null : probes;
    this.worldStage.setLightProbes(volume);
    this.actorStage.setLightProbes(volume);
    this.host.markDirty();
  }

  /**
   * Geometry and textures arrive together. The map is drawn once its pipelines
   * have compiled; until then the last frame stays. False when this GPU cannot
   * sample the map's textures: then it is drawn without one.
   */
  setMap(map: MapScene | null): boolean {
    this.host.markDirty();
    this.lastTick = NaN;
    this.cameraRig.resetExposure();
    this.pipeline.resetMapPasses(this.worldStage.staging !== null);
    const drawable = this.worldStage.loadMap(map, {
      supportsCapability: this.pipeline.supportsCapability,
      lightProbes: this.actorStage.figures.uniforms,
      shadowHooks: this.shadowHooks,
      quality: this.pipeline.quality,
    });
    const loaded = this.worldStage.map;
    this.combat.setSurfaceQuery(loaded?.surfaceQuery ?? null);
    this.actorStage.applyMapBinding(loaded, map);
    this.pipeline.configureMapLighting(loaded, map);
    this.worldStage.beginStaging(this.stageContext(), this.stopped);
    return drawable;
  }

  resetView(): void {
    this.pipeline.resetPostHistory();
    this.cameraRig.resetView(
      this.selectedPlayer(),
      this.state?.cameraSamples,
      this.worldStage.map?.bounds ?? null,
      true,
    );
    this.host.markDirty();
  }

  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;
    this.stopped = true;
    this.host.dispose();
    this.cameraRig.dispose();
    this.worldStage.dispose();
    this.actorStage.dispose();
    this.firstPerson.dispose();
    this.combat.dispose();
    this.pipeline.dispose();
    this.scene.clear();
  }

  private stageContext(): MapStageContext {
    return {
      pipeline: this.pipeline,
      camera: this.cameraRig.camera,
      skyCamera: this.cameraRig.skyCamera,
      scene: this.scene,
      onReady: () => this.host.markDirty(),
    };
  }

  private selectedPlayer(): ReplayPlayerRecord | undefined {
    return this.frame?.players.find((player) => player.id === this.state?.selectedPlayerId);
  }

  private applyTheme(theme: Scene3DThemeColors): void {
    this.pipeline.applyTheme(theme.media, theme.sky, this.worldStage.map !== null);
    this.actorStage.applyTheme(theme);
    this.worldStage.applyTheme(theme);
    this.cameraRig.applyTheme(theme);
  }

  private handleDeviceLost(): void {
    if (this.stopped) return;
    this.stopped = true;
    this.host.stop();
    // Pipelines never finish compiling on a lost device: compileAsync would wait until the map is disposed.
    if (this.worldStage.staging !== null) this.setMap(null);
    this.onContextLost();
  }

  private stepFrame(deltaSeconds: number): boolean {
    if (this.stopped || !this.pipeline.initialized) return false;
    const state = this.state;
    if (
      state === null
      || this.host.width === 0
      || this.host.height === 0
      || !this.host.visible
      || this.presentationHeld
      || this.worldStage.staging !== null
      || document.hidden
    ) {
      return false;
    }

    const tick = state.readTick?.() ?? state.tick;
    if (tick !== this.lastTick) {
      this.host.markDirty();
      this.lastTick = tick;
      this.frame = interpolateReplayFrame(state.frames, tick, state.tickRate);
      this.actorStage.updateActors(state, this.frame, tick);
      this.worldStage.updateForTick(state, this.frame, tick, this.combat, () => this.firstPerson.clearShellCaches());
    }

    if (!this.cameraRig.isFramed && (this.frame !== null || this.cameraRig.hasPath || this.worldStage.map !== null)) {
      this.pipeline.resetPostHistory();
      this.cameraRig.resetView(
        this.selectedPlayer(),
        state.cameraSamples,
        this.worldStage.map?.bounds ?? null,
        false,
      );
    }

    if (!this.host.isDirty && state.mode === 'camera') return false;

    const selected = this.selectedPlayer();
    const cameraResult = this.cameraRig.updateCamera(state, tick, deltaSeconds, selected, this.host.isDirty);
    this.firstPerson.setPovState(cameraResult.povPlayer, cameraResult.povOverlay, cameraResult.povSway);
    if (!cameraResult.active) return false;

    this.worldStage.setCutaway(state.cutaway && state.mode !== 'camera', selected);
    if (cameraResult.controlsMoved) this.host.markDirty();
    if (!this.host.isDirty) return false;

    const attachmentContext = {
      state,
      tick,
      frame: this.frame,
      models: this.actorStage.models,
      supportsCapability: this.pipeline.supportsCapability,
      figures: this.actorStage.figures,
      combatViewmodel: this.combat.viewmodel,
      cameraMatrixWorld: this.cameraRig.camera.matrixWorld,
      getActorGroup: (playerId: string) => this.actorStage.getActorGroup(playerId),
      surface: this.worldStage.surface,
      sampleSway: (currentState: Scene3DState, player: ReplayPlayerRecord, sampleTick: number) =>
        this.cameraRig.samplePovSway(currentState, player, sampleTick),
    };

    const presented = this.pipeline.renderFrame({
      viewportWidth: this.host.width,
      viewportHeight: this.host.height,
      cameraAspectRatio: state.cameraAspectRatio,
      isCameraMode: state.mode === 'camera',
      camera: this.cameraRig.camera,
      skyCamera: this.cameraRig.skyCamera,
      skyViewport: this.cameraRig.skyViewport,
      map: this.worldStage.map,
      mapOutputLinear: this.worldStage.mapOutputLinear,
      figuresOutputLinear: this.actorStage.figures.uniforms.mapOutputLinear,
      effects: this.worldStage.effects,
      combat: this.combat,
      firstPerson: this.firstPerson,
      cutPlaneConstant: this.worldStage.cutPlane.constant,
      hiddenPov: this.firstPerson.povPlayer === null ? null : this.actorStage.getActorGroup(this.firstPerson.povPlayer.id),
      prepareViewAndCombat: () => {
        const casters = this.actorStage.collectShadowCasters();
        if (casters !== null) this.pipeline.setShadowCasters(casters);
        const viewmodelVisible = this.firstPerson.prepareViewmodel(attachmentContext);
        this.combat.update({
          currentTick: tick,
          tickRate: state.tickRate,
          cameraPosition: this.cameraRig.camera.position,
          povActorId: this.firstPerson.povPlayer?.id ?? null,
          viewmodelVisible,
          resolveAttachments: this.firstPerson.createCombatAttachmentResolver(attachmentContext),
          objectiveLight: this.worldStage.dynamics.c4.pointLight,
        });
        this.firstPerson.restoreCurrentViewmodel(attachmentContext);
        return viewmodelVisible;
      },
      exposureStep: () => this.cameraRig.exposureStep(state, tick),
    });

    if (!presented) return false;
    this.host.clearDirty();
    this.onFramePresented(tick);
    return cameraResult.controlsMoved;
  }
}
