import {
  BoxGeometry, DataTexture, Group, Mesh, type Object3D, type PerspectiveCamera,
  Plane, type Scene, SphereGeometry, TorusGeometry, Vector3,
} from 'three';
import { texture, uniform } from 'three/tsl';
import { MeshBasicNodeMaterial } from 'three/webgpu';

import type { MapLightProbe, MapScene } from '../../data/mapSceneBinary';
import type { UtilitySpriteAtlas } from '../../data/utilitySpriteBinary';
import type { ReplayFrameRecord, ReplayPlayerRecord } from '../../shared/desktop/dto';
import { bombPhase, frameIndexAtTick, type BombPhase, type TickRange } from '../map/replayModel';
import { replayCombatEvents, type CombatEffectsRenderer } from './combatEffects';
import { DynamicPropEffectsRenderer } from './dynamicPropEffects';
import { createMapSceneObjects, type MapSceneObjects } from './mapSceneObjects';
import type { MapShadowHooks } from './mapSceneShaders';
import type { PlayerLightingUniforms } from './playerMaterials';
import { C4_ITEM, grenadeItem } from './playerLooks';
import { DEFAULT_SCENE3D_QUALITY, pomStrengthForLevel, type Scene3DQualitySettings } from './scene3dQuality';
import { BOMB_CONFIG, BOMB_PHASE, PLAYER_HULL_CONFIG, VIEWPORT_CONFIG } from './scene3dConstants';
import { cutawayHeight, sourcePoint } from './sceneMath';
import { SMOKE_BLAST_LIGHT_SECONDS } from './smokeBlast';
import { SMOKE_BULLET_SECONDS } from './smokeBulletChannels';
import type { SceneFramePipeline } from './SceneFramePipeline';
import type { Scene3DThemeColors } from './SceneViewportHost';
import type { Scene3DState } from './types';
import { UtilityEffects } from './utilityEffects';
import { MapDecalSurface, WorldDecalRenderer } from './worldDecals';
import {
  GrenadeFlightTrails,
  WorldDynamicsRenderer,
  type DroppedWeaponPlacement,
  type DroppedWeaponTracker,
} from './worldDynamics';

const NO_HE_DETONATIONS: Scene3DState['heDetonations'] = [];
const NO_BULLET_TRACES: Scene3DState['bulletTraces'] = [];
const NO_DROPS: readonly DroppedWeaponPlacement[] = [];

type PropFactory = (item: number, anchor: 'centre' | 'base', weaponKey?: string) => Object3D | null;

interface BombTimelineEntry {
  readonly tick: number;
  readonly plant: number;
  readonly terminal: number | null;
}

export interface MapStageContext {
  readonly pipeline: SceneFramePipeline;
  readonly camera: PerspectiveCamera;
  readonly skyCamera: PerspectiveCamera;
  readonly scene: Scene;
  readonly onReady: () => void;
}

/** Owns map geometry/staging, cutaway plane, C4, dropped weapons, decals, grenade trails, dynamic props, and utility effects. */
export class SceneWorldStage {
  map: MapSceneObjects | null = null;
  /** `map` while its pipelines compile: it is not drawn yet, and the last frame stays. */
  staging: MapSceneObjects | null = null;
  surface: MapDecalSurface | null = null;

  readonly cutPlane = new Plane(new Vector3(0, -1, 0), VIEWPORT_CONFIG.noCutaway);
  readonly mapClipping = [this.cutPlane];
  readonly mapOutputLinear = uniform(false);
  readonly mapPomStrength = uniform(pomStrengthForLevel(DEFAULT_SCENE3D_QUALITY.parallaxOcclusion));

  readonly effects: UtilityEffects;
  readonly trails = new GrenadeFlightTrails(this.mapClipping);
  readonly dynamics = new WorldDynamicsRenderer(this.mapClipping);
  readonly propEffects = new DynamicPropEffectsRenderer(this.mapClipping);
  readonly decals = new WorldDecalRenderer(this.mapClipping);

  private readonly waterBlueNoisePlaceholder = new DataTexture(new Uint8Array([128, 128, 128, 255]), 1, 1);
  private readonly waterBlueNoise = texture(this.waterBlueNoisePlaceholder);
  private readonly flying = new MeshBasicNodeMaterial();
  private readonly sphere = new SphereGeometry(1, BOMB_CONFIG.flyingSphereWidthSegments, BOMB_CONFIG.flyingSphereHeightSegments);
  private readonly box = new BoxGeometry(...BOMB_CONFIG.size);
  private readonly bombRingGeometry = new TorusGeometry(
    PLAYER_HULL_CONFIG.ring.radius,
    PLAYER_HULL_CONFIG.ring.tube,
    PLAYER_HULL_CONFIG.ring.radialSegments,
    PLAYER_HULL_CONFIG.ring.tubularSegments,
  );
  private readonly bombMaterials: Record<BombPhase, MeshBasicNodeMaterial> = {
    [BOMB_PHASE.planted]: new MeshBasicNodeMaterial(),
    [BOMB_PHASE.defused]: new MeshBasicNodeMaterial(),
    [BOMB_PHASE.exploded]: new MeshBasicNodeMaterial(),
  };
  private readonly bombBody = new Mesh(this.box, this.bombMaterials[BOMB_PHASE.planted]);
  /** The C4's model lying on the ground; null when it is unavailable, which draws `bombBody`. */
  private bombModel: Object3D | null = null;
  /** Finds the device from an overview camera; never part of the shot itself. */
  private readonly bombRing = new Mesh(this.bombRingGeometry, this.bombMaterials[BOMB_PHASE.planted]);
  private readonly drops = new Group();

  /** Height axis of the current map's position grid. */
  private heightGrid = { origin: 0, step: 1 };
  private dropped: DroppedWeaponTracker | null = null;
  private renderedDrops: readonly DroppedWeaponPlacement[] | null = null;
  private round: TickRange | null = null;
  private bombTimeline: BombTimelineEntry[] = [];

  constructor(
    private readonly scene: Scene,
    private readonly createProp: PropFactory,
  ) {
    this.effects = new UtilityEffects((projectile) => {
      const model = this.createProp(grenadeItem(projectile), 'centre');
      if (model !== null) return model;
      const grenade = new Mesh(this.sphere, this.flying);
      grenade.scale.setScalar(BOMB_CONFIG.flyingGrenadeScale);
      return grenade;
    });
    this.decals.setParallaxOcclusionStrength(pomStrengthForLevel(DEFAULT_SCENE3D_QUALITY.parallaxOcclusion));
    this.bombRing.rotation.x = Math.PI / 2;
    this.bombRing.scale.setScalar(BOMB_CONFIG.ringScale);
    this.bombBody.visible = this.bombRing.visible = false;
    this.scene.add(
      this.bombBody,
      this.bombRing,
      this.effects.root,
      this.trails.root,
      this.dynamics.c4.root,
      this.propEffects.group,
      this.decals.root,
      this.drops,
    );
  }

  applyTheme(theme: Scene3DThemeColors): void {
    this.flying.color.copy(theme.onMedia);
    this.bombMaterials[BOMB_PHASE.planted].color.copy(theme.planted);
    this.bombMaterials[BOMB_PHASE.defused].color.copy(theme.defused);
    this.bombMaterials[BOMB_PHASE.exploded].color.copy(theme.exploded);
  }

  setQuality(quality: Scene3DQualitySettings): void {
    const pomStrength = pomStrengthForLevel(quality.parallaxOcclusion);
    this.mapPomStrength.value = pomStrength;
    if (this.map !== null) this.map.mapPomStrength.value = pomStrength;
    this.decals.setParallaxOcclusionStrength(pomStrength);
  }

  setReplayFrames(frames: readonly ReplayFrameRecord[]): void {
    this.effects.setReplayFrames(frames);
    this.indexBomb(frames);
  }

  resetRound(): void {
    this.round = null;
  }

  onPlayerModelsChanged(): void {
    this.renderedDrops = null;
    // Props over the previous models: made again from the new ones.
    this.effects.remakeGrenades();
    this.bombModel?.removeFromParent();
    this.bombModel = this.createProp(C4_ITEM, 'base');
    if (this.bombModel !== null) this.scene.add(this.bombModel);
  }

  setUtilitySprites(
    sprites: UtilitySpriteAtlas | null,
    linearSprites: UtilitySpriteAtlas | null,
    supportsBptc: boolean,
    atlas: UtilitySpriteAtlas | null,
  ): void {
    this.effects.setUtilitySprites(sprites, sprites !== null && supportsBptc);
    this.waterBlueNoise.value = this.effects.blueNoise ?? this.waterBlueNoisePlaceholder;
    this.decals.setNativeSprites(atlas !== null && supportsBptc ? atlas : null);
    this.dynamics.c4.setNativeSprites(linearSprites);
  }

  setLightProbes(probes: readonly MapLightProbe[] | null): void {
    this.effects.setLightProbes(this.map === null ? null : probes);
  }

  setCutaway(enabled: boolean, player: ReplayPlayerRecord | undefined): void {
    this.cutPlane.constant = enabled && player !== undefined
      ? cutawayHeight(
        player.position[2],
        PLAYER_HULL_CONFIG.standingEyeClearance - PLAYER_HULL_CONFIG.crouchEyeDelta * player.duck,
        this.heightGrid.origin,
        this.heightGrid.step,
      )
      : VIEWPORT_CONFIG.noCutaway;
  }

  loadMap(
    rawMap: MapScene | null,
    options: {
      readonly supportsCapability: (extension: string) => boolean;
      readonly lightProbes: PlayerLightingUniforms;
      readonly shadowHooks: MapShadowHooks;
      readonly quality: Scene3DQualitySettings;
    },
  ): boolean {
    this.map?.dispose();
    this.map = null;
    this.staging = null;
    this.surface = null;
    this.round = null;

    let drawable = true;
    if (rawMap !== null) {
      // Nothing is uploaded yet, so a scene that cannot be drawn costs nothing.
      const objects = createMapSceneObjects(rawMap, this.mapClipping, {
        mapOutputLinear: this.mapOutputLinear,
        mapPomStrength: this.mapPomStrength,
        waterBlueNoise: this.waterBlueNoise,
        lightProbes: options.lightProbes,
        shadowHooks: options.shadowHooks,
      });
      drawable = [...objects.extensions].every((name) => options.supportsCapability(name));
      if (drawable) {
        this.map = objects;
        this.map.mapPomStrength.value = pomStrengthForLevel(options.quality.parallaxOcclusion);
        this.surface = new MapDecalSurface(rawMap);
        this.heightGrid = { origin: rawMap.origin[2], step: rawMap.step[2] };
      } else {
        objects.dispose();
      }
    }

    const surfaceQuery = this.map?.surfaceQuery ?? null;
    this.dynamics.setSurfaceQuery(surfaceQuery);
    this.propEffects.setSurfaceQuery(surfaceQuery);
    this.propEffects.setDynamicProps(this.map === null ? undefined : rawMap!.dynamicProps);
    const lighting = this.map === null ? null : rawMap!.lighting;
    this.propEffects.setLighting(lighting);
    this.effects.setLighting(lighting);
    this.effects.setMap(this.map === null ? null : rawMap);
    return drawable;
  }

  beginStaging(context: MapStageContext, stopped: boolean): void {
    if (this.map === null || stopped) return;
    this.staging = this.map;
    if (context.pipeline.initialized) {
      void this.stage(this.map, context);
    }
  }

  stagePending(context: MapStageContext): void {
    if (this.staging !== null) {
      void this.stage(this.staging, context);
    }
  }

  updateForTick(
    state: Scene3DState,
    frame: ReplayFrameRecord | null,
    tick: number,
    combat: CombatEffectsRenderer,
    onRoundChanged: () => void,
  ): void {
    this.map?.updateDynamicProps(state.dynamicProps, tick);
    this.propEffects.update(state.dynamicProps, tick, state.tickRate);
    this.updateUtilities(state, frame, tick);
    this.updateBomb(state, frame, tick);
    this.updateWorldDynamics(state, tick, combat, onRoundChanged);
    // The owner's clock is the only one: a paused replay holds its water.
    this.map?.setTime(tick / state.tickRate);
  }

  dispose(): void {
    this.map?.dispose();
    this.map = null;
    this.staging = null;
    this.surface = null;
    this.trails.dispose();
    this.dynamics.dispose();
    this.propEffects.dispose();
    this.decals.dispose();
    this.effects.dispose();
    this.waterBlueNoisePlaceholder.dispose();
    this.sphere.dispose();
    this.box.dispose();
    this.bombRingGeometry.dispose();
    this.flying.dispose();
    for (const material of Object.values(this.bombMaterials)) material.dispose();
  }

  /** Pre-compiles the staged map's TSL pipelines off the frame that first draws it. */
  private async stage(objects: MapSceneObjects, context: MapStageContext): Promise<void> {
    const { pipeline, camera, skyCamera, scene, onReady } = context;
    // Three keys pipelines by the bound target's colour space: compile them for the target they are drawn into.
    // Its size keys nothing; the first frame sizes it.
    const lighting = pipeline.postLighting;
    const post = lighting === null ? null : pipeline.beginStagingPost(lighting);
    const linked: Promise<unknown>[] = [pipeline.compileAsDrawn(objects.root, camera, scene)];
    if (post !== null) linked.push(post.prepareUpscaler().catch(() => undefined));
    const { background, occluders } = objects;
    if (background !== null) linked.push(pipeline.compileAsDrawn(background.scene, skyCamera, background.scene));
    if (lighting !== null) {
      if (background?.feathered != null) linked.push(pipeline.compileAsDrawn(background.feathered, skyCamera, background.feathered));
      if (occluders !== null) linked.push(pipeline.compileAsDrawn(occluders, camera, occluders));
    }
    // Disposing a replaced map's materials ends the wait for its pipelines.
    try {
      await Promise.all(linked);
    } catch (error) {
      if (this.staging === objects) {
        this.staging = null;
        console.error('THREE.WebGPURenderer: failed to pre-compile map pipelines:', error);
      }
      return;
    } finally {
      if (lighting !== null && pipeline.initialized && (this.staging === objects || this.staging === null)) {
        pipeline.resetRenderTarget();
      }
    }
    if (this.staging !== objects) return;
    this.staging = null;
    pipeline.applyQualityToPost();
    scene.add(objects.root);
    onReady();
  }

  private updateUtilities(state: Scene3DState, frame: ReplayFrameRecord | null, tick: number): void {
    const visible = state.showUtilities && this.map !== null;
    const projectiles = visible ? frame?.projectiles ?? [] : [];
    let blasts = NO_HE_DETONATIONS;
    let traces = NO_BULLET_TRACES;
    const hasSmoke = projectiles.some((projectile) => projectile.smoke_field !== undefined);
    if (hasSmoke && state.heDetonations.length > 0) {
      const end = frameIndexAtTick(state.heDetonations, tick) + 1;
      const start = frameIndexAtTick(state.heDetonations, tick - SMOKE_BLAST_LIGHT_SECONDS * state.tickRate) + 1;
      if (start < end) blasts = state.heDetonations.slice(start, end);
    }
    if (hasSmoke && state.bulletTraces.length > 0) {
      const end = frameIndexAtTick(state.bulletTraces, tick) + 1;
      const start = frameIndexAtTick(state.bulletTraces, tick - SMOKE_BULLET_SECONDS * state.tickRate) + 1;
      if (start < end) traces = state.bulletTraces.slice(start, end);
    }
    this.effects.update(projectiles, tick, state.tickRate, blasts, traces);
    this.trails.update(projectiles, state.frames, tick, state.tickRate);
  }

  private indexBomb(frames: readonly ReplayFrameRecord[]): void {
    this.bombTimeline = [];
    let phase: BombPhase | '' = '';
    let plant = Infinity;
    for (const { tick, bomb } of frames) {
      const next: BombPhase | '' = bomb === null ? '' : bombPhase(bomb.state);
      if (next === phase) continue;
      phase = next;
      if (phase === BOMB_PHASE.planted) plant = tick;
      else if (phase !== BOMB_PHASE.defused && phase !== BOMB_PHASE.exploded) plant = Infinity;
      this.bombTimeline.push({
        tick,
        plant,
        terminal: phase === BOMB_PHASE.defused || phase === BOMB_PHASE.exploded ? tick : null,
      });
    }
  }

  private updateWorldDynamics(
    state: Scene3DState,
    tick: number,
    combat: CombatEffectsRenderer,
    onRoundChanged: () => void,
  ): void {
    const { frames, rounds, replayEvents } = state;
    const round = rounds === undefined
      ? { startTick: frames[0]?.tick ?? Infinity, endTick: frames.at(-1)?.tick ?? -Infinity }
      : rounds.find((entry) => entry.startTick <= tick && tick <= entry.endTick);
    if (round?.startTick !== this.round?.startTick || round?.endTick !== this.round?.endTick) {
      this.round = round ?? null;
      onRoundChanged();
      const roundFrames = round === undefined
        ? []
        : frames.slice(
          frameIndexAtTick(frames, round.startTick - 1) + 1,
          frameIndexAtTick(frames, round.endTick) + 1,
        );
      combat.setEvents(replayCombatEvents(roundFrames, state.bulletTraces, replayEvents, this.surface));
      this.dropped = round === undefined
        ? null
        : this.dynamics.trackDrops(frames, replayEvents?.deathEvents ?? [], round.startTick, round.endTick, state.tickRate);
      if (round !== undefined && this.surface !== null) {
        this.decals.setRound(
          { ...state, hurtEvents: replayEvents?.hurtEvents ?? [], deathEvents: replayEvents?.deathEvents ?? [] },
          round.startTick,
          round.endTick,
          this.surface,
        );
      }
    }
    if (state.showUtilities && this.surface !== null && round !== undefined) this.decals.update(tick, round.startTick);
    else this.decals.root.visible = false;
    const placements = state.showPlayers ? this.dropped?.atTick(tick) ?? NO_DROPS : NO_DROPS;
    if (placements === this.renderedDrops) return;
    this.renderedDrops = placements;
    this.drops.clear();
    for (const drop of placements) {
      const weapon = this.createProp(drop.item, 'base', drop.weaponKey);
      if (weapon === null) continue;
      this.dynamics.placeDroppedWeapon(weapon, drop);
      this.drops.add(weapon);
    }
  }

  /** A planted device lies flat. Terminal states keep their overview locator. */
  private updateBomb(state: Scene3DState, frame: ReplayFrameRecord | null, tick: number): void {
    const bomb = state.showBomb ? frame?.bomb ?? null : null;
    const body = this.bombModel ?? this.bombBody;
    this.bombBody.visible = false;
    this.bombRing.visible = bomb !== null && state.mode !== 'camera';
    const timing = this.bombTimeline[frameIndexAtTick(this.bombTimeline, tick)];
    this.dynamics.updateBomb(body, bomb, tick, state.tickRate, timing?.plant ?? Infinity, timing?.terminal ?? null);
    if (bomb === null) return;
    const material = this.bombMaterials[bombPhase(bomb.state)];
    this.bombBody.material = this.bombRing.material = material;
    this.bombRing.position.fromArray(sourcePoint(bomb.position)).y += BOMB_CONFIG.ringElevationY;
  }
}
