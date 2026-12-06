/** Loaded only by the mounted 3D viewport. No React or independent playback clock. */
import {
  BoxGeometry, BufferAttribute, BufferGeometry, type Camera, CameraHelper, CapsuleGeometry,
  Color, DataTexture, Euler, Group, Line, LineSegments, Matrix4, Mesh,
  type Material, type Object3D, PerspectiveCamera, Plane, Quaternion, Raycaster, Scene,
  SphereGeometry, TorusGeometry, Vector2, Vector3, Vector4, type DepthTexture,
} from 'three';
import { OrbitControls } from 'three/addons/controls/OrbitControls.js';
import { texture, uniform } from 'three/tsl';
import {
  LineBasicNodeMaterial, MeshBasicNodeMaterial, WebGPURenderer,
} from 'three/webgpu';

import type { MapLightProbe, MapLighting, MapScene } from '../../data/mapSceneBinary';
import type { UtilitySpriteAtlas } from '../../data/utilitySpriteBinary';
import type { ReplayFrameRecord, ReplayPlayerRecord } from '../../shared/desktop/dto';
import { bombPhase, frameIndexAtTick, interpolateReplayFrame, replayPlayerPov, type TickRange } from '../map/replayModel';
import { CombatEffectsRenderer, replayCombatEvents, SHELL_SECONDS, tslEvaluateDynamicPointLights, type CombatShot, type ResolveCombatAttachments } from './combatEffects';
import { createMapSceneObjects, surfaceProgram, type MapSceneObjects } from './mapSceneObjects';
import type { MapShadowHooks } from './mapSceneShaders';
import { hasBptcSupport } from './mapSceneTextures';
import { PlayerFigures, type PlayerFigure, type PlayerModels } from './playerFigures';
import { C4_ITEM, grenadeItem } from './playerLooks';
import { setPlayerAtmosphere, setPlayerBakedLocalLights } from './playerMaterials';
import { PlayerLocalShadowPass, tslLocalDynamicShadowVisibility } from './playerLocalShadows';
import { PlayerSunShadowPass, tslPlayerSunShadowVisibility, type PlayerSunShadowCaster, type PlayerSunShadowMesh } from './playerSunShadows';
import { DynamicPropEffectsRenderer } from './dynamicPropEffects';
import { PovScreenOverlayPass, POV_WEAPON_ZOOM, povZoomFov, replayPovFlash, solvePovCameraAngles, solvePovEyeHeight, solveViewmodelBobAndSway, type PovScreenOverlay } from './povOptics';
import { DEFAULT_SCENE3D_QUALITY, pomStrengthForLevel, type Scene3DQualitySettings } from './scene3dQuality';
import { FirstPersonViewmodelRenderer } from './viewmodelRenderer';
import { GrenadeFlightTrails, WorldDynamicsRenderer, type DroppedWeaponTracker, type DroppedWeaponPlacement } from './worldDynamics';
import { MapDecalSurface, WorldDecalRenderer } from './worldDecals';
import { SMOKE_BLAST_LIGHT_SECONDS } from './smokeBlast';
import { SMOKE_BULLET_SECONDS } from './smokeBulletChannels';
import { tslSmokeSunShadowVisibility } from './smokeSunShadows';
import { ScenePostProcess } from './scenePostProcess';
import { MixedResolutionSmoke } from './mixedResolutionSmoke';
import { isWebGpuBackend } from './tslCommon';
import { UtilityDepthPass } from './utilityDepthPass';
import { UtilityEffects } from './utilityEffects';
import { cameraPathSegments, cameraPoseHasIssue, cameraSampleAtTick, cameraView, cameraViewport, cutawayHeight, playerDirection, sourcePoint, verticalFov } from './sceneMath';
import type { Scene3DState } from './types';

const NO_HE_DETONATIONS: Scene3DState['heDetonations'] = [];
const NO_BULLET_TRACES: Scene3DState['bulletTraces'] = [];
const NO_DROPS: readonly DroppedWeaponPlacement[] = [];
/** The player hull: 72 units standing, 54 crouched; the eyes 64 and 46. */
const BODY_RADIUS = 16;
const BODY_HEIGHT = 72;
const hullHeight = (duck: number) => BODY_HEIGHT - 18 * duck;
/** The C4 without its model. */
const BOMB_SIZE = [16, 6, 11] as const;
/** Above every map. The plane stays attached so toggling never recompiles. */
const NO_CUTAWAY = 1e7;
// Three's materials have an id; its types leave it out.
const materialId = (material: Material): number => (material as Material & { readonly id: number }).id;

interface Actor {
  readonly group: Group;
  /** Never drawn: what a click on the player hits. */
  readonly proxy: Mesh<CapsuleGeometry, MeshBasicNodeMaterial>;
  readonly figure: PlayerFigure;
  readonly heading: Line<BufferGeometry, LineBasicNodeMaterial>;
  readonly ring: Mesh<TorusGeometry, MeshBasicNodeMaterial>;
  readonly shadow: PlayerSunShadowCaster & { meshes: PlayerSunShadowMesh[] };
  selectable: boolean;
}

export class Scene3DRenderer {
  private readonly renderer: WebGPURenderer;
  private initialized = false;
  private initPromise: Promise<void> | null = null;
  private quality: Scene3DQualitySettings = DEFAULT_SCENE3D_QUALITY;
  private readonly pixelRatio = Math.min(devicePixelRatio, 1.5);
  private readonly utilityDepth: UtilityDepthPass;
  private readonly playerShadows = new PlayerSunShadowPass();
  private readonly localShadows = new PlayerLocalShadowPass();
  private readonly sunDirection = new Vector3();
  private shadowMeshesChanged = false;
  private readonly combat = new CombatEffectsRenderer();
  private smoke: MixedResolutionSmoke | null = null;
  private readonly scene = new Scene();
  private post: ScenePostProcess | null = null;
  private postLighting: MapLighting | null = null;
  private readonly camera = new PerspectiveCamera(55, 1, 2, 50_000);
  // The game's own range in skybox units: twice the map's half diagonal.
  private readonly skyCamera = new PerspectiveCamera(55, 1, 2, 56_756);
  private readonly skyViewport = new Vector4();
  // A short display cone conveys FOV/orientation, not the renderer's far limit.
  private readonly plannedCamera = new PerspectiveCamera(55, 1, 2, 192);
  private readonly frustum = new CameraHelper(this.plannedCamera);
  private readonly controls: OrbitControls;
  /** Team colours of the ground rings. */
  private readonly bodyA = new MeshBasicNodeMaterial();
  private readonly bodyB = new MeshBasicNodeMaterial();
  private readonly selectedA = new MeshBasicNodeMaterial();
  private readonly selectedB = new MeshBasicNodeMaterial();
  private readonly marker = new MeshBasicNodeMaterial();
  private readonly flying = new MeshBasicNodeMaterial();
  private readonly bombMaterials = {
    planted: new MeshBasicNodeMaterial(),
    defused: new MeshBasicNodeMaterial(),
    exploded: new MeshBasicNodeMaterial(),
  };
  private readonly headingMaterial = new LineBasicNodeMaterial({ transparent: true, opacity: 0.8 });
  private readonly pathMaterial = new LineBasicNodeMaterial({ vertexColors: true });
  private readonly pathColor = new Color();
  private readonly issueColor = new Color();
  private readonly mediaColor = new Color();
  private readonly skyColor = new Color();
  private readonly background = new Color();
  private readonly selectedRingGeometry = new TorusGeometry(21, 3.2, 4, 32);
  private readonly capsule = new CapsuleGeometry(BODY_RADIUS, BODY_HEIGHT - BODY_RADIUS * 2, 4, 8);
  private readonly ringGeometry = new TorusGeometry(18, 1.8, 4, 24);
  private readonly sphere = new SphereGeometry(1, 16, 10);
  private readonly box = new BoxGeometry(...BOMB_SIZE);
  private readonly bombBody = new Mesh(this.box, this.bombMaterials.planted);
  /** The C4's model lying on the ground; null when it is unavailable, which draws `bombBody`. */
  private bombModel: Object3D | null = null;
  /** Finds the device from an overview camera; never part of the shot itself. */
  private readonly bombRing = new Mesh(this.ringGeometry, this.bombMaterials.planted);
  private readonly figures = new PlayerFigures((extension) => this.supportsCapability(extension), this.combat.pointLights);
  private models: PlayerModels | null = null;
  private viewmodel: FirstPersonViewmodelRenderer | null = null;
  private overlay: PovScreenOverlayPass | null = null;
  private nativeSprites: UtilitySpriteAtlas | null = null;
  private povPlayer: ReplayPlayerRecord | null = null;
  private povOverlay: PovScreenOverlay | null = null;
  private readonly bob = new Matrix4();
  private readonly bobRotation = new Euler();
  private readonly worldShells = new Map<string, { matrix: Matrix4; floorY: number } | null>();
  private readonly viewmodelShells = new Map<string, Matrix4 | null>();
  private restoreViewmodel = false;
  private readonly actors = new Map<string, Actor>();
  /** Grenades in flight are drawn by this factory, as their weapon or a small sphere without one; their effects by the module. */
  private readonly effects = new UtilityEffects((projectile) => {
    const model = this.figures.prop(grenadeItem(projectile), 'centre');
    if (model !== null) return model;
    const grenade = new Mesh(this.sphere, this.flying);
    grenade.scale.setScalar(4);
    return grenade;
  });
  private readonly cutPlane = new Plane(new Vector3(0, -1, 0), NO_CUTAWAY);
  private readonly mapClipping = [this.cutPlane];
  private readonly mapOutputLinear = uniform(false);
  private readonly mapPomStrength = uniform(pomStrengthForLevel(DEFAULT_SCENE3D_QUALITY.parallaxOcclusion));
  private readonly waterBlueNoisePlaceholder = new DataTexture(new Uint8Array([128, 128, 128, 255]), 1, 1);
  private readonly waterBlueNoise = texture(this.waterBlueNoisePlaceholder);
  private readonly shadowHooks: MapShadowHooks = {
    sunShadowVisibility: (worldPos, normal) => tslPlayerSunShadowVisibility(worldPos, normal, this.playerShadows.uniforms),
    smokeShadowVisibility: (worldPos) => tslSmokeSunShadowVisibility(worldPos, this.effects.smokeShadows),
    localShadowVisibility: (lightIndex, worldPos, normal) => tslLocalDynamicShadowVisibility(lightIndex, worldPos, normal, this.localShadows.uniforms),
    dynamicPointLighting: (worldPos, normal) => tslEvaluateDynamicPointLights(worldPos, normal, this.combat.pointLights),
  };
  private readonly trails = new GrenadeFlightTrails(this.mapClipping);
  private readonly dynamics = new WorldDynamicsRenderer(this.mapClipping);
  private readonly propEffects = new DynamicPropEffectsRenderer(this.mapClipping);
  private readonly decals = new WorldDecalRenderer(this.mapClipping);
  private readonly drops = new Group();
  private dropped: DroppedWeaponTracker | null = null;
  private renderedDrops: readonly DroppedWeaponPlacement[] | null = null;
  private round: TickRange | null = null;
  private surface: MapDecalSurface | null = null;
  private bombTimeline: { tick: number; plant: number; terminal: number | null }[] = [];
  private readonly ray = new Raycaster();
  private readonly mouse = new Vector2();
  private readonly position = new Vector3();
  private readonly direction = new Vector3();
  private readonly following = new Vector3();
  private readonly resizeObserver: ResizeObserver;
  private readonly visibilityObserver: IntersectionObserver;
  private readonly themeObserver: MutationObserver;
  private readonly darkMode = matchMedia('(prefers-color-scheme: dark)');
  private map: MapSceneObjects | null = null;
  /** `map` while its pipelines compile: it is not drawn yet, and the last frame stays. */
  private staging: MapSceneObjects | null = null;
  /** Height axis of the current map's position grid. */
  private heightGrid = { origin: 0, step: 1 };
  private path: LineSegments<BufferGeometry, LineBasicNodeMaterial> | null = null;
  private pathProblems: readonly boolean[] = [];
  private state: Scene3DState | null = null;
  private frame: ReplayFrameRecord | null = null;
  private lastTick = NaN;
  private exposureTick = NaN;
  private readonly exposurePosition = new Vector3();
  private readonly exposureRotation = new Quaternion();
  private exposureFov = 0;
  private followedPlayer: string | null = null;
  private framed = false;
  private width = 0;
  private height = 0;
  private drawnWidth = 0;
  private drawnHeight = 0;
  private presentationHeld = false;
  private raf = 0;
  private stopped = false;
  private disposed = false;
  private dirty = true;
  private visible = true;
  private pointerStart: [number, number] | null = null;

  constructor(
    private readonly canvas: HTMLCanvasElement,
    private readonly onSelect: (playerId: string) => void,
    private readonly onContextLost: () => void,
    private readonly onFramePresented: (tick: number) => void,
  ) {
    this.renderer = new WebGPURenderer({ canvas, antialias: true, powerPreference: 'high-performance' });
    this.renderer.setPixelRatio(this.pixelRatio);
    this.renderer.onDeviceLost = () => {
      if (!this.stopped) this.handleDeviceLost();
    };
    // Three's painterSortStable with the map surface's program before the material, of which every batch has
    // its own: VRF orders opaque draws by program, then material (RenderMaterial.SortId). The material id
    // already came before depth. Everything else is program 0 and keeps Three's order.
    this.renderer.setOpaqueSort((a, b) => (a.groupOrder ?? 0) - (b.groupOrder ?? 0)
      || (a.renderOrder ?? 0) - (b.renderOrder ?? 0)
      || (a.material === null ? 0 : surfaceProgram(a.material)) - (b.material === null ? 0 : surfaceProgram(b.material))
      || (a.material === null ? 0 : materialId(a.material)) - (b.material === null ? 0 : materialId(b.material))
      || (a.z ?? 0) - (b.z ?? 0)
      || (a.id ?? 0) - (b.id ?? 0));
    this.scene.matrixAutoUpdate = false;
    // A frame is several passes over one cleared target.
    this.renderer.autoClear = false;
    this.utilityDepth = new UtilityDepthPass(this.renderer, this.scene);
    this.localShadows.setEnabled(this.quality.dynamicShadows === 'all');
    this.decals.setParallaxOcclusionStrength(pomStrengthForLevel(this.quality.parallaxOcclusion));
    this.bombRing.rotation.x = Math.PI / 2;
    this.bombRing.scale.setScalar(2.5);
    this.bombBody.visible = this.bombRing.visible = false;
    this.scene.add(this.frustum, this.bombBody, this.bombRing, this.effects.root, this.combat.world,
      this.trails.root, this.dynamics.c4.root, this.propEffects.group, this.decals.root, this.drops);
    this.frustum.visible = false;
    this.camera.position.set(800, 1_000, 800);
    this.controls = new OrbitControls(this.camera, canvas);
    this.controls.enableDamping = true;
    this.controls.dampingFactor = 0.12;
    this.controls.minDistance = 24;
    this.controls.maxDistance = 30_000;
    this.controls.listenToKeyEvents(canvas);
    this.controls.addEventListener('change', this.invalidate);
    this.resizeObserver = new ResizeObserver(([entry]) => {
      if (entry === undefined) return;
      this.width = Math.max(0, Math.floor(entry.contentRect.width));
      this.height = Math.max(0, Math.floor(entry.contentRect.height));
      if (this.width === 0 || this.height === 0) return;
      this.dirty = true;
      this.camera.aspect = this.width / this.height;
      this.camera.updateProjectionMatrix();
    });
    this.resizeObserver.observe(canvas);
    this.visibilityObserver = new IntersectionObserver(([entry]) => {
      this.visible = entry?.isIntersecting === true;
      if (this.visible) this.dirty = true;
    });
    this.visibilityObserver.observe(canvas);
    this.themeObserver = new MutationObserver(() => this.theme());
    this.themeObserver.observe(document.documentElement, { attributes: true, attributeFilter: ['class', 'style', 'data-theme'] });
    this.darkMode.addEventListener('change', this.theme);
    this.theme();
    canvas.addEventListener('pointerdown', this.pointerDown);
    canvas.addEventListener('pointerup', this.pointerUp);
    canvas.addEventListener('webglcontextlost', this.contextLost);
  }

  async init(): Promise<void> {
    if (this.stopped || this.initialized) return;
    if (this.initPromise !== null) return this.initPromise;
    this.initPromise = (async () => {
      await this.renderer.init();
      if (this.stopped) {
        void this.renderer.dispose();
        return;
      }
      this.initialized = true;
      this.smoke = new MixedResolutionSmoke(this.renderer, this.effects.smokeLight, this.figures.uniforms);
      this.effects.root.add(this.smoke.composite);
      if (this.post !== null) {
        await this.post.prepareUpscaler().catch(() => undefined);
        if (this.stopped) {
          void this.renderer.dispose();
          return;
        }
      }
      if (this.staging !== null) {
        void this.stage(this.staging);
      }
      this.dirty = true;
      this.raf = requestAnimationFrame(this.draw);
    })();
    return this.initPromise;
  }

  private readonly supportsCapability = (name: string): boolean => {
    if (!this.initialized) return false;
    if (name === 'texture-compression-bc' || name === 'EXT_texture_compression_bptc') {
      return hasBptcSupport(this.renderer);
    }
    if (name === 'WEBGL_compressed_texture_s3tc' || name === 'WEBGL_compressed_texture_s3tc_srgb' || name === 'texture-compression-s3tc') {
      if (isWebGpuBackend(this.renderer)) return this.renderer.hasFeature('texture-compression-bc');
      const backend = this.renderer.backend as { readonly extensions?: { has(ext: string): boolean } } | undefined;
      if (backend?.extensions !== undefined) {
        return backend.extensions.has(name === 'texture-compression-s3tc' ? 'WEBGL_compressed_texture_s3tc' : name);
      }
      return this.renderer.hasFeature('texture-compression-s3tc') || this.renderer.hasFeature('texture-compression-bc') || this.renderer.hasFeature(name);
    }
    if (name === 'EXT_texture_compression_rgtc') {
      if (isWebGpuBackend(this.renderer)) return this.renderer.hasFeature('texture-compression-bc');
      const backend = this.renderer.backend as { readonly extensions?: { has(ext: string): boolean } } | undefined;
      if (backend?.extensions !== undefined) return backend.extensions.has(name);
      return this.renderer.hasFeature(name) || this.renderer.hasFeature('texture-compression-bc');
    }
    return this.renderer.hasFeature(name);
  };

  private supportsHdrRenderTargets(): boolean {
    if (!this.initialized) return false;
    if (isWebGpuBackend(this.renderer)) return true;
    const backend = this.renderer.backend as { readonly extensions?: { has(ext: string): boolean } } | undefined;
    if (backend?.extensions !== undefined) return backend.extensions.has('EXT_color_buffer_float');
    return this.renderer.hasFeature('EXT_color_buffer_float') || this.renderer.hasFeature('rg11b10ufloat-renderable');
  }

  setQuality(quality: Scene3DQualitySettings): void {
    this.quality = quality;
    // Do not dispose/rebuild sceneColor while compileAsync() holds references to its attachments.
    if (this.staging === null) this.post?.setQuality(quality);
    this.localShadows.setEnabled(quality.dynamicShadows === 'all');
    const pomStrength = pomStrengthForLevel(quality.parallaxOcclusion);
    this.mapPomStrength.value = pomStrength;
    if (this.map !== null) this.map.mapPomStrength.value = pomStrength;
    this.decals.setParallaxOcclusionStrength(pomStrength);
    this.dirty = true;
  }

  setState(state: Scene3DState): void {
    const previous = this.state;
    this.state = state;
    if (previous?.dynamicProps !== state.dynamicProps) {
      this.lastTick = NaN;
      this.figures.clearPhysicsPaths();
    }
    if (previous?.frames !== state.frames || previous.mode !== state.mode || previous.selectedPlayerId !== state.selectedPlayerId
      || previous.cameraSamples !== state.cameraSamples || previous.cameraAspectRatio !== state.cameraAspectRatio
      || previous.cutaway !== state.cutaway || previous.tickRate !== state.tickRate || previous.seekRevision !== state.seekRevision) {
      this.exposureTick = NaN;
      this.post?.resetHistory();
      this.dirty = true;
    }
    if (previous?.frames !== state.frames || previous.mode !== state.mode || previous.selectedPlayerId !== state.selectedPlayerId
      || previous.cutaway !== state.cutaway || previous.showPlayers !== state.showPlayers || previous.showUtilities !== state.showUtilities
      || previous.showBomb !== state.showBomb
      || previous.cameraSamples !== state.cameraSamples || previous.cameraAspectRatio !== state.cameraAspectRatio
      || previous.cameraDiagnostics !== state.cameraDiagnostics) this.dirty = true;
    if (previous?.frames !== state.frames) {
      this.effects.setReplayFrames(state.frames);
      this.indexBomb(state.frames);
      this.framed = false;
    }
    if (previous?.frames !== state.frames || previous.replayEvents !== state.replayEvents || previous.rounds !== state.rounds
      || previous.bulletTraces !== state.bulletTraces || previous.heDetonations !== state.heDetonations || previous.tickRate !== state.tickRate) {
      this.round = null;
      this.worldShells.clear();
      this.viewmodelShells.clear();
      this.viewmodel?.setReplay(state.frames, state.tickRate, state.replayEvents);
      this.lastTick = NaN;
    }
    if (state.mode !== 'camera' || state.cameraSamples !== null) {
      this.viewmodel?.dispose();
      this.viewmodel = null;
    }
    if (previous?.cameraSamples !== state.cameraSamples || previous.cameraDiagnostics !== state.cameraDiagnostics) {
      if (this.path !== null) { this.scene.remove(this.path); this.path.geometry.dispose(); this.path = null; }
      if (state.cameraSamples !== null && state.cameraSamples.length > 1) {
        const { positions, problems } = cameraPathSegments(state.cameraSamples, state.cameraDiagnostics ?? []);
        this.pathProblems = problems;
        const geometry = new BufferGeometry().setAttribute('position', new BufferAttribute(positions, 3))
          .setAttribute('color', new BufferAttribute(new Float32Array(positions.length), 3));
        this.path = new LineSegments(geometry, this.pathMaterial);
        this.updatePathColors();
        this.scene.add(this.path);
      }
    }
    if (previous?.mode !== state.mode || previous.selectedPlayerId !== state.selectedPlayerId) {
      this.lastTick = NaN;
      this.followedPlayer = null;
      if (previous?.mode === 'camera') { this.camera.up.set(0, 1, 0); this.framed = false; }
      this.camera.fov = 55;
      this.camera.updateProjectionMatrix();
    }
    if (previous?.frames !== state.frames || previous.showPlayers !== state.showPlayers || previous.showUtilities !== state.showUtilities
      || previous.showBomb !== state.showBomb || previous.cameraSamples !== state.cameraSamples
      || previous.heDetonations !== state.heDetonations || previous.bulletTraces !== state.bulletTraces
      || previous.tickRate !== state.tickRate) this.lastTick = NaN;
  }

  /** A previously presented pool slot keeps its actual framebuffer unchanged. */
  setPresentationHeld(held: boolean): void {
    if (this.presentationHeld === held) return;
    this.presentationHeld = held;
    if (!held) {
      this.exposureTick = NaN;
      this.post?.resetHistory();
      this.dirty = true;
    }
  }

  /** The agents and weapons to draw players with; null when they are unavailable, which draws none. */
  setPlayerModels(models: PlayerModels | null): void {
    this.models = models;
    this.worldShells.clear();
    this.viewmodelShells.clear();
    this.figures.setModels(models);
    this.viewmodel?.setModels(models);
    this.renderedDrops = null;
    // Props over the previous models: made again from the new ones.
    this.effects.remakeGrenades();
    this.bombModel?.removeFromParent();
    this.bombModel = this.figures.prop(C4_ITEM, 'base');
    if (this.bombModel !== null) this.scene.add(this.bombModel);
    this.dirty = true;
    this.lastTick = NaN;
  }

  setUtilitySprites(atlas: UtilitySpriteAtlas | null): void {
    const supportsBptc = this.initialized && hasBptcSupport(this.renderer);
    const sprites = atlas !== null && this.supportsCapability('WEBGL_compressed_texture_s3tc_srgb') ? atlas : null;
    const linearSprites = atlas !== null && this.supportsCapability('WEBGL_compressed_texture_s3tc') ? atlas : null;
    this.effects.setUtilitySprites(sprites, sprites !== null && supportsBptc);
    this.waterBlueNoise.value = this.effects.blueNoise ?? this.waterBlueNoisePlaceholder;
    this.nativeSprites = atlas;
    this.overlay?.setNativeSprites(atlas);
    this.combat.setNativeSprites(linearSprites);
    this.decals.setNativeSprites(atlas !== null && supportsBptc ? atlas : null);
    this.dynamics.c4.setNativeSprites(linearSprites);
    this.lastTick = NaN;
    this.dirty = true;
  }

  setLightProbes(probes: readonly MapLightProbe[] | null): void {
    const volume = this.map === null ? null : probes;
    this.effects.setLightProbes(volume);
    this.figures.setLightProbeVolume(volume);
    this.dirty = true;
  }

  /**
   * Geometry and textures arrive together. The map is drawn once its pipelines
   * have compiled; until then the last frame stays. False when this GPU cannot
   * sample the map's textures: then it is drawn without one.
   */
  setMap(map: MapScene | null): boolean {
    this.dirty = true;
    this.lastTick = NaN;
    this.exposureTick = NaN;
    this.utilityDepth.resetMap();
    this.playerShadows.setWorld(null);
    this.post?.dispose();
    this.post = null;
    if (this.staging !== null && this.initialized) {
      this.renderer.setMRT(null);
      this.renderer.setRenderTarget(null);
    }
    this.map?.dispose();
    this.map = null;
    this.staging = null;
    this.surface = null;
    this.round = null;
    this.playerShadows.uniforms.playerSunShadowEnabled.value = false;
    let drawable = true;
    if (map !== null) {
      // Nothing is uploaded yet, so a scene that cannot be drawn costs nothing.
      const objects = createMapSceneObjects(map, this.mapClipping, {
        mapOutputLinear: this.mapOutputLinear,
        mapPomStrength: this.mapPomStrength,
        waterBlueNoise: this.waterBlueNoise,
        lightProbes: this.figures.uniforms,
        shadowHooks: this.shadowHooks,
      });
      drawable = [...objects.extensions].every((name) => this.supportsCapability(name));
      if (drawable) {
        this.map = objects;
        this.map.mapPomStrength.value = pomStrengthForLevel(this.quality.parallaxOcclusion);
        this.playerShadows.setWorld(objects.sunCasters);
        this.surface = new MapDecalSurface(map);
        this.heightGrid = { origin: map.origin[2], step: map.step[2] };
      } else objects.dispose();
    }
    const surfaceQuery = this.map?.surfaceQuery;
    this.figures.setSurfaceQuery(surfaceQuery);
    this.combat.setSurfaceQuery(surfaceQuery ?? null);
    this.dynamics.setSurfaceQuery(surfaceQuery ?? null);
    this.propEffects.setSurfaceQuery(surfaceQuery ?? null);
    this.propEffects.setDynamicProps(this.map === null ? undefined : map!.dynamicProps);
    const lighting = this.map === null ? null : map!.lighting;
    this.propEffects.setLighting(lighting);
    const probes = this.map === null ? null : map!.actorLighting;
    this.postLighting = this.supportsHdrRenderTargets() ? lighting : null;
    this.figures.setLighting(lighting, probes);
    this.figures.setLightProbeVolume(null);
    setPlayerAtmosphere(this.figures.uniforms, this.map);
    setPlayerBakedLocalLights(this.figures.uniforms, this.map?.bakedLocalLights ?? null);
    this.sunDirection.set(0, 0, 0);
    this.playerShadows.setAngularDiameter(lighting?.sunShadow?.angularDiameter ?? 0.53);
    if (lighting?.sunShadow?.castShadows !== false && lighting?.sunColor.some((channel) => channel > 0)) {
      this.sunDirection.fromArray(sourcePoint(lighting.sunDirection));
    }
    this.effects.setLighting(lighting);
    this.effects.setMap(this.map === null ? null : map);
    this.updateBackground();
    // A lost context compiles nothing, and draws nothing either.
    if (this.map !== null && !this.stopped) {
      this.staging = this.map;
      if (this.initialized) void this.stage(this.map);
    }
    return drawable;
  }

  /** Pre-compiles the staged map's TSL pipelines off the frame that first draws it. */
  private async stage(objects: MapSceneObjects): Promise<void> {
    // Three keys pipelines by the bound target's colour space: compile them for the target they are drawn into.
    // Its size keys nothing; the first frame sizes it.
    const lighting = this.postLighting;
    if (lighting !== null) {
      this.post = new ScenePostProcess(lighting, this.renderer, this.quality);
      this.post.begin(this.renderer, 1, 1);
    }
    const linked: Promise<unknown>[] = [this.compileAsDrawn(objects.root, this.camera, this.scene)];
    if (this.post !== null) linked.push(this.post.prepareUpscaler().catch(() => undefined));
    const { background, occluders } = objects;
    if (background !== null) linked.push(this.compileAsDrawn(background.scene, this.skyCamera, background.scene));
    if (lighting !== null) {
      if (background?.feathered != null) linked.push(this.compileAsDrawn(background.feathered, this.skyCamera, background.feathered));
      if (occluders !== null) linked.push(this.compileAsDrawn(occluders, this.camera, occluders));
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
      if (lighting !== null && this.initialized && (this.staging === objects || this.staging === null)) {
        this.renderer.setMRT(null);
        this.renderer.setRenderTarget(null);
      }
    }
    if (this.staging !== objects) return;
    this.staging = null;
    this.post?.setQuality(this.quality);
    this.scene.add(objects.root);
    this.dirty = true;
  }

  /**
   * compileAsync() skips draw-time material hooks, so a key a hook sets (foliage alpha-to-coverage follows the bound
   * target) would compile one pipeline here and another on the first draw.
   */
  private compileAsDrawn(objects: Object3D, camera: Camera, scene: Scene): Promise<void> {
    objects.traverse((mesh) => {
      if (!(mesh instanceof Mesh)) return;
      for (const material of [mesh.material].flat()) {
        // Three passes a null group for a mesh drawn whole.
        material.onBeforeRender(this.renderer, scene, camera, mesh.geometry, mesh, null);
      }
    });
    return this.renderer.compileAsync(objects, camera, scene);
  }

  /** Clear colour behind a map's sky; the dark media surface when only players are shown. */
  private updateBackground(): void {
    this.background.copy(this.map === null ? this.mediaColor : this.skyColor);
  }

  resetView(): void {
    this.exposureTick = NaN;
    this.post?.resetHistory();
    this.dirty = true;
    const player = this.selectedPlayer();
    if (player !== undefined) this.controls.target.fromArray(sourcePoint(player.position)).add(new Vector3(0, 32, 0));
    else if (this.state?.cameraSamples?.[0] !== undefined) {
      const first = this.state.cameraSamples[0];
      this.controls.target.fromArray(sourcePoint([first.position.x, first.position.y, first.position.z]));
    }
    else if (this.map !== null) this.map.bounds.getCenter(this.controls.target);
    else this.controls.target.set(0, 0, 0);
    this.camera.position.copy(this.controls.target).add(new Vector3(650, 850, 650));
    this.camera.up.set(0, 1, 0);
    this.controls.update();
    this.followedPlayer = null;
    this.framed = true;
  }

  private selectedPlayer(): ReplayPlayerRecord | undefined {
    return this.frame?.players.find((player) => player.id === this.state?.selectedPlayerId);
  }

  private readonly theme = (): void => {
    this.dirty = true;
    const styles = getComputedStyle(this.canvas);
    const color = (name: string) => new Color(styles.getPropertyValue(name).trim());
    this.mediaColor.copy(color('--color-media'));
    this.skyColor.copy(color('--color-map-sky'));
    this.updateBackground();
    this.bodyA.color.copy(color('--color-accent'));
    this.bodyB.color.copy(color('--color-team-b'));
    this.selectedA.color.copy(this.bodyA.color).lerp(color('--color-on-media'), 0.35);
    this.selectedB.color.copy(this.bodyB.color).lerp(color('--color-on-media'), 0.35);
    this.marker.color.copy(color('--color-on-media'));
    this.flying.color.copy(color('--color-on-media'));
    this.bombMaterials.planted.color.copy(color('--color-fail'));
    this.bombMaterials.defused.color.copy(color('--color-ok'));
    this.bombMaterials.exploded.color.copy(color('--color-neutral-400'));
    this.headingMaterial.color.copy(color('--color-on-media'));
    this.pathColor.copy(color('--color-accent-400'));
    this.issueColor.copy(color('--color-fail-text'));
    this.updatePathColors();
  };

  private updatePathColors(): void {
    if (this.path === null) return;
    const colors = this.path.geometry.getAttribute('color') as BufferAttribute;
    this.pathProblems.forEach((problem, index) => {
      const color = problem ? this.issueColor : this.pathColor;
      colors.setXYZ(index * 2, color.r, color.g, color.b);
      colors.setXYZ(index * 2 + 1, color.r, color.g, color.b);
    });
    colors.needsUpdate = true;
  }

  private actor(id: string): Actor {
    const existing = this.actors.get(id);
    if (existing !== undefined) return existing;
    const group = new Group();
    const proxy = new Mesh(this.capsule, this.marker);
    proxy.visible = false;
    proxy.userData['playerId'] = id;
    const figure = this.figures.createFigure();
    const heading = new Line(new BufferGeometry().setAttribute('position', new BufferAttribute(new Float32Array(6), 3)), this.headingMaterial);
    const ring = new Mesh(this.ringGeometry, this.bodyA);
    ring.rotation.x = Math.PI / 2;
    ring.position.y = 2;
    group.add(proxy, figure.root, heading, ring);
    this.scene.add(group);
    const shadow = { root: group, meshes: [], radius: 58, height: 80, active: false };
    const actor = { group, proxy, figure, heading, ring, shadow, selectable: false };
    this.actors.set(id, actor);
    this.shadowMeshesChanged = true;
    return actor;
  }

  private updateActors(state: Scene3DState): void {
    for (const actor of this.actors.values()) {
      actor.group.visible = false;
      actor.shadow.active = false;
      actor.selectable = false;
    }
    if (!state.showPlayers || this.frame === null || this.frame.players.length === 0) {
      this.figures.clearDroppedMagazines();
      return;
    }
    for (const player of this.frame.players) {
      const actor = this.actor(player.id);
      const observed = state.mode === 'camera' && state.cameraSamples === null && player.id === state.selectedPlayerId;
      actor.group.position.fromArray(sourcePoint(player.position));
      const height = hullHeight(player.duck);
      actor.proxy.scale.y = height / BODY_HEIGHT;
      actor.proxy.position.y = height / 2;
      this.figures.update(actor.figure, player, state.frames, state.tickRate, this.lastTick, state.replayEvents);
      actor.group.visible = !observed && (player.alive || actor.figure.root.visible);
      actor.selectable = !observed && player.alive;
      const body = actor.figure.agent?.mesh;
      const weapon = actor.figure.weapon?.mesh;
      if (actor.shadow.meshes[0]?.mesh !== body || actor.shadow.meshes[1]?.mesh !== weapon) {
        actor.shadow.meshes = body === undefined ? [] : weapon === undefined ? [{ mesh: body }] : [{ mesh: body }, { mesh: weapon }];
        this.shadowMeshesChanged = true;
      }
      actor.shadow.active = player.alive && actor.figure.root.visible && body !== undefined;
      const teamB = player.team === 'B';
      const selected = player.id === state.selectedPlayerId;
      // Markers are for finding players; a camera shot shows what footage would.
      actor.ring.visible = actor.heading.visible = player.alive && state.mode !== 'camera';
      if (!actor.heading.visible) continue;
      actor.ring.geometry = selected ? this.selectedRingGeometry : this.ringGeometry;
      actor.ring.material = selected ? teamB ? this.selectedB : this.selectedA : teamB ? this.bodyB : this.bodyA;
      const eye = solvePovEyeHeight(player.duck, player.motion?.eye_offset_z);
      const direction = playerDirection(player.yaw, player.pitch);
      const points = actor.heading.geometry.getAttribute('position') as BufferAttribute;
      points.setXYZ(0, 0, eye, 0);
      points.setXYZ(1, direction[0] * 96, eye + direction[1] * 96, direction[2] * 96);
      points.needsUpdate = true;
      actor.heading.geometry.computeBoundingSphere();
    }
  }

  private updateUtilities(state: Scene3DState, tick: number): void {
    const visible = state.showUtilities && this.map !== null;
    const projectiles = visible ? this.frame?.projectiles ?? [] : [];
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
    let phase = '';
    let plant = Infinity;
    for (const { tick, bomb } of frames) {
      const next = bomb === null ? '' : bombPhase(bomb.state);
      if (next === phase) continue;
      phase = next;
      if (phase === 'planted') plant = tick;
      else if (phase !== 'defused' && phase !== 'exploded') plant = Infinity;
      this.bombTimeline.push({ tick, plant, terminal: phase === 'defused' || phase === 'exploded' ? tick : null });
    }
  }

  private updateWorldDynamics(state: Scene3DState, tick: number): void {
    const { frames, rounds, replayEvents } = state;
    const round = rounds === undefined
      ? { startTick: frames[0]?.tick ?? Infinity, endTick: frames.at(-1)?.tick ?? -Infinity }
      : rounds.find((entry) => entry.startTick <= tick && tick <= entry.endTick);
    if (round?.startTick !== this.round?.startTick || round?.endTick !== this.round?.endTick) {
      this.round = round ?? null;
      this.worldShells.clear();
      this.viewmodelShells.clear();
      const roundFrames = round === undefined ? [] : frames.slice(frameIndexAtTick(frames, round.startTick - 1) + 1,
        frameIndexAtTick(frames, round.endTick) + 1);
      this.combat.setEvents(replayCombatEvents(roundFrames, state.bulletTraces, replayEvents, this.surface));
      this.dropped = round === undefined ? null : this.dynamics.trackDrops(frames, replayEvents?.deathEvents ?? [],
        round.startTick, round.endTick, state.tickRate);
      if (round !== undefined && this.surface !== null) {
        this.decals.setRound({ ...state, hurtEvents: replayEvents?.hurtEvents ?? [], deathEvents: replayEvents?.deathEvents ?? [] },
          round.startTick, round.endTick, this.surface);
      }
    }
    if (state.showUtilities && this.surface !== null && round !== undefined) this.decals.update(tick, round.startTick);
    else this.decals.root.visible = false;
    const placements = state.showPlayers ? this.dropped?.atTick(tick) ?? NO_DROPS : NO_DROPS;
    if (placements === this.renderedDrops) return;
    this.renderedDrops = placements;
    this.drops.clear();
    for (const drop of placements) {
      const weapon = this.figures.prop(drop.item, 'base', drop.weaponKey);
      if (weapon === null) continue;
      this.dynamics.placeDroppedWeapon(weapon, drop);
      this.drops.add(weapon);
    }
  }

  /** A planted device lies flat. Terminal states keep their overview locator. */
  private updateBomb(state: Scene3DState, tick: number): void {
    const bomb = state.showBomb ? this.frame?.bomb ?? null : null;
    const body = this.bombModel ?? this.bombBody;
    this.bombBody.visible = false;
    this.bombRing.visible = bomb !== null && state.mode !== 'camera';
    const timing = this.bombTimeline[frameIndexAtTick(this.bombTimeline, tick)];
    this.dynamics.updateBomb(body, bomb, tick, state.tickRate, timing?.plant ?? Infinity, timing?.terminal ?? null);
    if (bomb === null) return;
    const material = this.bombMaterials[bombPhase(bomb.state)];
    this.bombBody.material = this.bombRing.material = material;
    this.bombRing.position.fromArray(sourcePoint(bomb.position)).y += 2;
  }

  private prepareUtilityDepth(width: number, height: number) {
    return this.utilityDepth.render(
      this.camera, this.effects, this.map,
      width, height, this.cutPlane.constant,
    );
  }

  private updateCamera(state: Scene3DState, tick: number): boolean {
    this.controls.enabled = state.mode !== 'camera';
    if (this.path !== null) this.path.visible = state.mode !== 'camera';
    const player = this.selectedPlayer();
    this.povPlayer = null;
    this.povOverlay = null;
    const sample = cameraSampleAtTick(state.cameraSamples ?? [], tick);
    this.frustum.visible = state.mode !== 'camera' && state.cameraAspectRatio !== null && (sample !== null || player !== undefined);
    if (this.frustum.visible && this.dirty) {
      const view = sample === null ? null : cameraView(sample);
      this.plannedCamera.position.fromArray(view?.position ?? sourcePoint(player!.position));
      if (view === null) this.plannedCamera.position.y += solvePovEyeHeight(player!.duck, player!.motion?.eye_offset_z);
      this.plannedCamera.up.fromArray(view?.up ?? [0, 1, 0]);
      this.direction.fromArray(view?.forward ?? playerDirection(player!.yaw, player!.pitch));
      this.plannedCamera.lookAt(this.position.copy(this.plannedCamera.position).add(this.direction));
      this.plannedCamera.fov = view?.fov ?? verticalFov(90);
      this.plannedCamera.aspect = state.cameraAspectRatio!;
      this.plannedCamera.updateProjectionMatrix();
      this.plannedCamera.updateMatrixWorld(true);
      const index = sample === null ? -1 : state.cameraSamples!.indexOf(sample);
      const color = cameraPoseHasIssue(state.cameraDiagnostics?.[index]) ? this.issueColor : this.pathColor;
      this.frustum.setColors(color, color, color, color, color);
      this.frustum.update();
    }
    if (state.mode === 'camera') {
      if (sample !== null) {
        const view = cameraView(sample);
        this.camera.position.fromArray(view.position);
        this.camera.up.fromArray(view.up);
        this.direction.fromArray(view.forward);
        this.camera.fov = view.fov;
      } else if (state.cameraSamples === null && player !== undefined) {
        const pov = replayPlayerPov(player);
        const item = player.weapon_item ?? 0;
        const optics = POV_WEAPON_ZOOM[item];
        const zoom = pov.zoomLevel || (pov.scoped ? 1 : 0);
        const scoped = optics?.hideViewModelWhenZoomed === true && zoom > 0;
        const scopeTransition = optics === undefined ? undefined : this.povZoomTransition(state, player, tick, item, zoom);
        const rifleScope = optics?.hideViewModelWhenZoomed === false && (zoom > 0 || scopeTransition !== undefined)
          ? { item, zoomLevel: zoom } : undefined;
        const angles = solvePovCameraAngles(player.yaw, player.pitch, pov.aimPunchPitch, pov.aimPunchYaw);
        this.camera.position.fromArray(sourcePoint(player.position));
        this.camera.position.y += solvePovEyeHeight(player.duck, pov.eyeOffsetZ);
        this.camera.up.set(0, 1, 0);
        this.direction.fromArray(playerDirection(angles.yaw, angles.pitch));
        const targetFov = povZoomFov(item, zoom);
        this.camera.fov = verticalFov(pov.fovOverride !== null && pov.fovOverride !== targetFov
          ? pov.fovOverride : povZoomFov(item, zoom, scopeTransition));
        this.povPlayer = player;
        const speed = this.updatePovSway(state, player, tick);
        this.povOverlay = {
          hideViewModelWhenZoomed: scoped, scopeAlpha: scoped ? 1 : 0,
          ...(scopeTransition === undefined ? {} : { scopeTransition }),
          ...(rifleScope === undefined ? {} : { rifleScope }),
          ...replayPovFlash(state.frames, player, tick, state.tickRate),
          scopeInaccuracy: player.motion?.airborne ? 1 : 0, movement: Math.min(1, speed / 250),
        };
      } else return false;
      this.camera.lookAt(this.position.copy(this.camera.position).add(this.direction));
      this.camera.updateProjectionMatrix();
    } else if (state.mode === 'follow' && player !== undefined) {
      this.position.fromArray(sourcePoint(player.position)).add(new Vector3(0, 48, 0));
      if (this.followedPlayer !== player.id) {
        this.direction.fromArray(playerDirection(player.yaw, 0)).multiplyScalar(-260);
        this.camera.position.copy(this.position).add(this.direction);
        this.camera.position.y += 160;
      } else this.camera.position.add(this.direction.copy(this.position).sub(this.following));
      this.controls.target.copy(this.position);
      this.following.copy(this.position);
      this.followedPlayer = player.id;
    }
    if (state.mode !== 'camera') this.controls.update();
    this.cutPlane.constant = state.cutaway && state.mode !== 'camera' && player !== undefined
      ? cutawayHeight(player.position[2], 64 - 16 * player.duck, this.heightGrid.origin, this.heightGrid.step)
      : NO_CUTAWAY;
    return true;
  }

  private povZoomTransition(state: Scene3DState, player: ReplayPlayerRecord, tick: number, item: number, toLevel: number) {
    const duration = POV_WEAPON_ZOOM[item]!.zoomTime[toLevel] ?? 0;
    const earliest = tick - duration * state.tickRate;
    for (let index = frameIndexAtTick(state.frames, tick); index > 0; index -= 1) {
      const changeTick = state.frames[index]!.tick;
      if (changeTick <= earliest) break;
      const previous = state.frames[index - 1]!;
      if (changeTick - previous.tick > duration * state.tickRate) break;
      const before = previous.players.find((entry) => entry.id === player.id);
      if (!before?.alive || before.weapon_item !== item || before.motion?.pawn_entity !== player.motion?.pawn_entity
        || before.motion?.active_weapon_entity !== player.motion?.active_weapon_entity) break;
      const pov = replayPlayerPov(before);
      const fromLevel = pov.zoomLevel || (pov.scoped ? 1 : 0);
      if (fromLevel !== toLevel) return { item, toLevel, fromLevel, elapsedSeconds: (tick - changeTick) / state.tickRate };
    }
    return undefined;
  }

  private updatePovSway(state: Scene3DState, player: ReplayPlayerRecord, tick: number): number {
    const index = frameIndexAtTick(state.frames, tick);
    const from = state.frames[index];
    const to = state.frames[index + 1];
    const before = from?.players.find((entry) => entry.id === player.id);
    const after = to?.players.find((entry) => entry.id === player.id);
    const seconds = from === undefined || to === undefined ? 0 : (to.tick - from.tick) / state.tickRate;
    let speed = 0, vertical = 0, yaw = 0, pitch = 0;
    if (before?.alive && after?.alive && seconds > 0 && seconds <= 0.25
      && before.motion?.pawn_entity === after.motion?.pawn_entity) {
      speed = Math.hypot(after.position[0] - before.position[0], after.position[1] - before.position[1]) / seconds;
      vertical = (after.position[2] - before.position[2]) / seconds;
      yaw = (((after.yaw - before.yaw + 180) % 360 + 360) % 360 - 180) / seconds;
      pitch = (after.pitch - before.pitch) / seconds;
    }
    const sway = solveViewmodelBobAndSway(speed, vertical, player.motion?.airborne === true, player.duck, yaw, pitch, tick / state.tickRate);
    const radians = Math.PI / 180;
    this.bobRotation.set(sway.pitch * radians, sway.yaw * radians, sway.roll * radians);
    this.bob.makeRotationFromEuler(this.bobRotation).setPosition(sway.x, sway.y, sway.z);
    return speed;
  }

  private prepareViewmodel(state: Scene3DState, tick: number): boolean {
    const player = this.povPlayer;
    if (player === null || !state.showPlayers || this.models === null) return false;
    if (this.viewmodel === null) {
      this.viewmodel = new FirstPersonViewmodelRenderer((name) => this.supportsCapability(name), this.figures.uniforms);
      this.viewmodel.scene.add(this.combat.viewmodel);
      this.viewmodel.setModels(this.models);
      this.viewmodel.setReplay(state.frames, state.tickRate, state.replayEvents);
    }
    this.viewmodel.update({ player, tick, cameraToWorld: this.camera.matrixWorld, bobSway: this.bob,
      hideViewModel: this.povOverlay?.hideViewModelWhenZoomed === true });
    return this.viewmodel.isVisible;
  }

  private playerAtShot(shot: CombatShot, tick: number): ReplayPlayerRecord | undefined {
    const state = this.state!;
    const sample = interpolateReplayFrame(state.frames, tick, state.tickRate);
    return sample?.players.find((player) => player.id === shot.actorId && player.alive && player.weapon_item === shot.weaponItem);
  }

  private worldShell(shot: CombatShot, tick: number) {
    const key = `${shot.id}/${tick}`;
    const cached = this.worldShells.get(key);
    if (cached !== undefined) return cached;
    const player = this.playerAtShot(shot, tick);
    const state = this.state!;
    const pose = player === undefined ? null : this.figures.sampleShellEjectAttachment(player, state.frames, state.tickRate, tick, state.replayEvents);
    let saved = null;
    if (pose !== null) {
      const e = pose.elements;
      const floor = this.surface?.ground([e[12], -e[14], e[13]], 110);
      saved = { matrix: pose.clone(), floorY: floor?.position[2] ?? -Infinity };
    }
    if (this.worldShells.size >= 256) this.worldShells.delete(this.worldShells.keys().next().value!);
    this.worldShells.set(key, saved);
    return saved;
  }

  private viewmodelShell(shot: CombatShot, tick: number): Matrix4 | null {
    const key = `${shot.id}/${tick}`;
    const cached = this.viewmodelShells.get(key);
    if (cached !== undefined) return cached;
    const player = this.playerAtShot(shot, tick);
    let shell = null;
    if (player !== undefined) {
      if (tick === this.lastTick) this.restoreCurrentViewmodel(this.state!, tick);
      else {
        this.updatePovSway(this.state!, player, tick);
        this.viewmodel!.update({ player, tick, cameraToWorld: this.camera.matrixWorld, bobSway: this.bob });
        this.restoreViewmodel = true;
      }
      shell = this.viewmodel!.getShellEjectAttachment()?.clone() ?? null;
    }
    if (this.viewmodelShells.size >= 128) this.viewmodelShells.delete(this.viewmodelShells.keys().next().value!);
    this.viewmodelShells.set(key, shell);
    return shell;
  }

  private readonly resolveCombatAttachments: ResolveCombatAttachments = (shot, perspective, out, shellTick) => {
    const state = this.state!;
    if (!state.showPlayers) return;
    const observed = this.povPlayer?.id === shot.actorId;
    const actor = this.actors.get(shot.actorId);
    const world = perspective === 'world';
    const held = this.frame?.players.find((player) => player.id === shot.actorId)?.weapon_item;
    const live = world && held === shot.weaponItem
      ? this.figures.getActorWeaponAttachments(shot.actorId, observed ? actor?.group : undefined) : null;
    const freshMuzzle = this.lastTick - shot.tick < 0.20 * state.tickRate;
    if (!world && freshMuzzle && held === shot.weaponItem) this.restoreCurrentViewmodel(state, this.lastTick);
    const muzzle = !freshMuzzle ? null : world
      ? (shot.secondary ? live?.muzzleFlash2 : live?.muzzleFlash)
      : held === shot.weaponItem ? this.viewmodel?.getMuzzleAttachment(shot.secondary) : null;
    if (muzzle != null) {
      out.hasMuzzle = true;
      out.muzzle.setFromMatrixPosition(muzzle);
      out.muzzleDirection.setFromMatrixColumn(muzzle, 0).normalize();
    }
    if (shellTick > this.lastTick || this.lastTick - shellTick >= SHELL_SECONDS * state.tickRate) return;
    const ejection = world ? this.worldShell(shot, shellTick) : null;
    const shell = world ? ejection?.matrix : this.viewmodelShell(shot, shellTick);
    if (shell != null) {
      out.hasShell = true;
      out.shell.setFromMatrixPosition(shell);
      out.shellDirection.setFromMatrixColumn(shell, 0).normalize();
      out.shellFloorY = ejection?.floorY ?? -Infinity;
    }
  };

  private restoreCurrentViewmodel(state: Scene3DState, tick: number): void {
    if (!this.restoreViewmodel) return;
    this.updatePovSway(state, this.povPlayer!, tick);
    this.prepareViewmodel(state, tick);
    this.restoreViewmodel = false;
  }

  private exposureStep(state: Scene3DState, tick: number): number | null {
    const { position, quaternion, fov } = this.camera;
    const distance = position.distanceToSquared(this.exposurePosition);
    const rotation = Math.abs(quaternion.dot(this.exposureRotation));
    const fovChange = Math.abs(fov - this.exposureFov);
    const seconds = (tick - this.exposureTick) / state.tickRate;
    this.exposureTick = tick;
    this.exposurePosition.copy(position);
    this.exposureRotation.copy(quaternion);
    this.exposureFov = fov;
    if (seconds === 0) return distance > 1e-8 || rotation < 1 - 1e-8 || fovChange > 1e-6 ? null : 0;
    // A discontinuity in either the owner clock or the sampled view starts a new shot.
    return state.playing && seconds > 0 && seconds <= 0.25 && distance <= 128 ** 2
      && rotation >= Math.cos(Math.PI / 8) && fovChange <= 15 ? seconds : null;
  }

  private readonly draw = (): void => {
    if (this.stopped || !this.initialized) return;
    this.raf = requestAnimationFrame(this.draw);
    const state = this.state;
    if (state === null || this.width === 0 || this.height === 0 || !this.visible || this.presentationHeld
      || this.staging !== null || document.hidden) return;
    const tick = state.readTick?.() ?? state.tick;
    if (tick !== this.lastTick) {
      this.dirty = true;
      this.lastTick = tick;
      this.map?.updateDynamicProps(state.dynamicProps, tick);
      this.propEffects.update(state.dynamicProps, tick, state.tickRate);
      this.frame = interpolateReplayFrame(state.frames, tick, state.tickRate);
      this.updateActors(state);
      this.updateUtilities(state, tick);
      this.updateBomb(state, tick);
      this.updateWorldDynamics(state, tick);
      // The owner's clock is the only one: a paused replay holds its water.
      this.map?.setTime(tick / state.tickRate);
    }
    if (!this.framed && (this.frame !== null || this.path !== null || this.map !== null)) this.resetView();
    if (!this.dirty && state.mode === 'camera') return;
    if (!this.updateCamera(state, tick)) return;
    if (this.dirty) {
      // Resizing clears a canvas. Keep held buffers intact and resize only in
      // the same animation frame that submits their replacement image.
      if (this.drawnWidth !== this.width || this.drawnHeight !== this.height) {
        this.renderer.setSize(this.width, this.height, false);
        this.drawnWidth = this.width; this.drawnHeight = this.height;
      }
      const viewport = cameraViewport(this.width, this.height, state.mode === 'camera' ? state.cameraAspectRatio : null);
      // All offscreen passes and the presentation aperture use these same
      // integer device pixels. Three's drawing buffer floors the canvas size.
      const canvasWidth = Math.floor(this.width * this.pixelRatio);
      const canvasHeight = Math.floor(this.height * this.pixelRatio);
      const width = Math.min(canvasWidth, Math.round(viewport.width * this.pixelRatio));
      const height = Math.min(canvasHeight, Math.round(viewport.height * this.pixelRatio));
      if (width === 0 || height === 0) return;
      const x = Math.floor((canvasWidth - width) / 2);
      const y = Math.floor((canvasHeight - height) / 2);
      const aspect = width / height;
      if (this.camera.aspect !== aspect) {
        this.camera.aspect = aspect;
        this.camera.updateProjectionMatrix();
      }
      this.camera.updateMatrixWorld();
      this.map?.setView(this.camera);
      const hiddenPov = this.povPlayer === null ? null : this.actors.get(this.povPlayer.id)?.group ?? null;
      if (this.shadowMeshesChanged) {
        const casters = [...this.actors.values()].map((actor) => actor.shadow);
        this.playerShadows.setCasters(casters);
        this.localShadows.setCasters(casters);
        this.shadowMeshesChanged = false;
      }
      const viewmodelVisible = this.prepareViewmodel(state, tick);
      this.combat.update({ currentTick: tick, tickRate: state.tickRate, cameraPosition: this.camera.position,
        povActorId: this.povPlayer?.id ?? null, viewmodelVisible, resolveAttachments: this.resolveCombatAttachments,
        objectiveLight: this.dynamics.c4.pointLight });
      this.restoreCurrentViewmodel(state, tick);
      this.effects.prepare(this.camera, state.mode !== 'camera');
      const lighting = this.postLighting;
      const usePost = lighting !== null;
      const effectsBloom = usePost && this.effects.hasVisibleBloom(this.camera);
      const water = this.map?.visibleWater ? this.map.waterOpaqueScene : null;
      const sharedOpaque = usePost && (water !== null || this.effects.needsSceneDepth(this.camera));
      this.mapOutputLinear.value = this.effects.linearOutput.value = this.figures.uniforms.mapOutputLinear.value = usePost;
      // Finish pose, particle and visibility work before submitting the first GPU pass.
      this.playerShadows.render(this.renderer, this.camera, this.sunDirection, hiddenPov);
      this.localShadows.render(this.renderer, this.map?.bakedLocalLightBinding?.activeLights ?? [], hiddenPov);
      if (usePost) {
        this.post ??= new ScenePostProcess(lighting, this.renderer, this.quality);
      }
      let renderW = width;
      let renderH = height;
      const prepareTransparency = (depth: DepthTexture | null) => {
        this.effects.setSceneDepth(depth, this.camera.near, this.camera.far);
        this.smoke?.prepare(this.camera, this.effects.smokeInputs, depth, renderW, renderH);
      };
      if (!usePost) {
        this.combat.world.visible = false;
        const depth = this.prepareUtilityDepth(width, height);
        this.combat.world.visible = true;
        prepareTransparency(depth);
      }
      // Clear the entire canvas first so resizing/mode changes cannot leave a
      // previous image in the letterbox. Scissor limits the later clears too.
      this.renderer.setScissorTest(false);
      // The letterbox is outside the recording aperture, so it stays media.
      if (width !== canvasWidth || height !== canvasHeight) {
        this.renderer.setClearColor(this.mediaColor);
        this.renderer.clear();
      }
      const logicalPixel = (device: number) => {
        const logical = device / this.pixelRatio;
        // Three rounds in setViewport and floors when restoring the canvas.
        return logical * this.pixelRatio < device ? (device + 1e-7) / this.pixelRatio : logical;
      };
      const aperture = [logicalPixel(x), logicalPixel(y), logicalPixel(width), logicalPixel(height)] as const;
      this.renderer.setViewport(...aperture);
      this.renderer.setScissor(...aperture);
      this.renderer.setScissorTest(true);
      if (usePost) {
        this.post!.begin(this.renderer, width, height);
        renderW = this.post!.renderWidth;
        renderH = this.post!.renderHeight;
        if (!sharedOpaque) prepareTransparency(null);
      }
      this.renderer.setClearColor(this.background);
      this.renderer.clear();
      if (usePost) this.post!.beginFrame(this.camera);
      try {
        const behind = this.map?.background ?? null;
        if (behind !== null) {
          behind.aim(this.camera, this.skyCamera);
          this.renderer.render(behind.scene, this.skyCamera);
          if (usePost && behind.feathered !== null && behind.effects!.needsOpaqueDepth(this.skyCamera)) {
            behind.effects!.setOpaqueDepth({
              texture: this.post!.sampleSceneDepth(this.renderer, true), viewport: this.skyViewport.set(0, 0, renderW, renderH),
            });
            this.renderer.render(behind.feathered, this.skyCamera);
          }
          // The skybox is scaled down: only depth says it is behind the map.
          this.renderer.clearDepth();
        }
        if (usePost && this.map?.occluders) this.renderer.render(this.map.occluders, this.camera);
        let opaqueDepth: DepthTexture | null;
        if (sharedOpaque && this.smoke !== null) {
          opaqueDepth = this.post!.renderWithOpaqueScene(this.renderer, this.scene, this.camera, water, this.smoke.composite, prepareTransparency);
        } else {
          this.renderer.render(this.scene, this.camera);
          opaqueDepth = usePost ? this.post!.sampleSceneDepth(this.renderer, viewmodelVisible) : null;
        }
        if (usePost) this.post!.setAmbientOcclusionDepth(opaqueDepth, this.camera);
        if (viewmodelVisible) this.viewmodel!.render(this.renderer, renderW, renderH);
      } finally {
        if (usePost) {
          this.post!.endFrame(this.camera);
          this.renderer.setMRT(null);
        }
      }
      if (usePost) this.post!.present(this.renderer, effectsBloom ? this.effects.bloomScene : null, this.camera, this.exposureStep(state, tick));
      if (this.povOverlay !== null && (this.povOverlay.scopeAlpha > 0 || this.povOverlay.scopeTransition !== undefined || this.povOverlay.rifleScope !== undefined
        || this.povOverlay.flashRemaining > 0 || this.povOverlay.flashCaptureOnsetTick !== undefined)) {
        if (this.overlay === null) {
          this.overlay = new PovScreenOverlayPass();
          this.overlay.setNativeSprites(this.nativeSprites);
        }
        this.overlay.render(this.renderer, width, height, this.povOverlay);
      }
      this.dirty = false;
      this.onFramePresented(tick);
    }
  };

  private readonly invalidate = (): void => { this.dirty = true; };

  private readonly pointerDown = (event: PointerEvent): void => { this.pointerStart = [event.clientX, event.clientY]; };
  private readonly pointerUp = (event: PointerEvent): void => {
    const start = this.pointerStart;
    this.pointerStart = null;
    if (event.button !== 0 || start === null || Math.hypot(event.clientX - start[0], event.clientY - start[1]) > 4) return;
    const box = this.canvas.getBoundingClientRect();
    const viewport = cameraViewport(box.width, box.height, this.state?.mode === 'camera' ? this.state.cameraAspectRatio : null);
    const x = event.clientX - box.left - viewport.x;
    const y = event.clientY - box.top - viewport.y;
    if (x < 0 || y < 0 || x > viewport.width || y > viewport.height) return;
    this.mouse.set(x / viewport.width * 2 - 1, -y / viewport.height * 2 + 1);
    this.ray.setFromCamera(this.mouse, this.camera);
    // The proxies are invisible, which the ray does not test.
    const proxies = [...this.actors.values()].filter((actor) => actor.selectable).map((actor) => actor.proxy);
    const hit = this.ray.intersectObjects(proxies, false)[0];
    if (hit !== undefined) this.onSelect(String(hit.object.userData['playerId']));
  };

  private handleDeviceLost(): void {
    if (this.stopped) return;
    this.stopped = true;
    cancelAnimationFrame(this.raf);
    // Pipelines never finish compiling on a lost device: compileAsync would wait until the map is disposed.
    if (this.staging !== null) this.setMap(null);
    this.onContextLost();
  }

  private readonly contextLost = (event: Event): void => {
    event.preventDefault();
    this.handleDeviceLost();
  };

  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;
    this.stopped = true; cancelAnimationFrame(this.raf);
    this.resizeObserver.disconnect(); this.visibilityObserver.disconnect(); this.themeObserver.disconnect();
    this.darkMode.removeEventListener('change', this.theme);
    this.canvas.removeEventListener('pointerdown', this.pointerDown);
    this.canvas.removeEventListener('pointerup', this.pointerUp);
    this.canvas.removeEventListener('webglcontextlost', this.contextLost);
    this.controls.removeEventListener('change', this.invalidate);
    this.controls.dispose();
    this.frustum.dispose();
    this.map?.dispose(); this.map = null; this.staging = null; this.path?.geometry.dispose();
    this.figures.dispose(); this.selectedRingGeometry.dispose(); this.selectedA.dispose(); this.selectedB.dispose();
    for (const actor of this.actors.values()) actor.heading.geometry.dispose();
    this.playerShadows.dispose();
    this.localShadows.dispose();
    this.viewmodel?.dispose();
    this.overlay?.dispose();
    this.combat.dispose();
    this.trails.dispose();
    this.dynamics.dispose();
    this.propEffects.dispose();
    this.decals.dispose();
    this.effects.dispose();
    this.utilityDepth.dispose();
    this.smoke?.dispose();
    this.smoke = null;
    this.waterBlueNoisePlaceholder.dispose();
    this.post?.dispose();
    for (const geometry of [this.capsule, this.ringGeometry, this.sphere, this.box]) geometry.dispose();
    for (const material of [this.bodyA, this.bodyB, this.marker, this.flying, this.headingMaterial, this.pathMaterial, ...Object.values(this.bombMaterials)]) material.dispose();
    this.scene.clear(); this.actors.clear();
    if (this.initialized) {
      this.initialized = false;
      void this.renderer.dispose();
    }
  }
}
