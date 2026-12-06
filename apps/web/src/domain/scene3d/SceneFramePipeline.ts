import {
  Color, type Camera, type DepthTexture, type Group, type Material, Mesh,
  type Object3D, type PerspectiveCamera, type Scene, Vector3, type Vector4,
} from 'three';
import { WebGPURenderer } from 'three/webgpu';

import type { MapLighting, MapScene } from '../../data/mapSceneBinary';
import { tslEvaluateDynamicPointLights, type CombatEffectsRenderer, type DynamicPointLightUniforms } from './combatEffects';
import { surfaceProgram, type MapSceneObjects } from './mapSceneObjects';
import type { MapShadowHooks } from './mapSceneShaders';
import { hasBptcSupport } from './mapSceneTextures';
import { MixedResolutionSmoke } from './mixedResolutionSmoke';
import type { PlayerLightingUniforms } from './playerMaterials';
import { PlayerLocalShadowPass, tslLocalDynamicShadowVisibility } from './playerLocalShadows';
import { PlayerSunShadowPass, tslPlayerSunShadowVisibility, type PlayerSunShadowCaster } from './playerSunShadows';
import { DEFAULT_SCENE3D_QUALITY, type Scene3DQualitySettings } from './scene3dQuality';
import { GPU_CAPABILITY, VIEWPORT_CONFIG, type GpuCapability } from './scene3dConstants';
import { cameraViewport, sourcePoint } from './sceneMath';
import { ScenePostProcess } from './scenePostProcess';
import type { SceneFirstPersonRig } from './SceneFirstPersonRig';
import { tslSmokeSunShadowVisibility, type SmokeSunShadowUniforms } from './smokeSunShadows';
import { isWebGpuBackend } from './tslCommon';
import { UtilityDepthPass } from './utilityDepthPass';
import type { UtilityEffects } from './utilityEffects';

// Three's materials have an id; its types leave it out.
const materialId = (material: Material): number => (material as Material & { readonly id: number }).id;

interface BackendWithExtensions {
  readonly extensions?: { has(ext: string): boolean };
}

export interface PipelineInitOptions {
  readonly isStopped: () => boolean;
  readonly effects: UtilityEffects;
  readonly figuresUniforms: PlayerLightingUniforms;
  readonly onInitialized: () => void;
}

export interface RenderFrameInput {
  readonly viewportWidth: number;
  readonly viewportHeight: number;
  readonly cameraAspectRatio: number | null;
  readonly isCameraMode: boolean;
  readonly camera: PerspectiveCamera;
  readonly skyCamera: PerspectiveCamera;
  readonly skyViewport: Vector4;
  readonly map: MapSceneObjects | null;
  readonly mapOutputLinear: { value: boolean };
  readonly figuresOutputLinear: { value: boolean };
  readonly effects: UtilityEffects;
  readonly combat: CombatEffectsRenderer;
  readonly firstPerson: SceneFirstPersonRig;
  readonly cutPlaneConstant: number;
  readonly hiddenPov: Group | null;
  readonly prepareViewAndCombat: () => boolean;
  readonly exposureStep: () => number | null;
}

/** Owns WebGPURenderer, GPU capability queries, shadow/depth/smoke/post passes, and the ordered single-frame pipeline. */
export class SceneFramePipeline {
  readonly renderer: WebGPURenderer;
  readonly playerShadows = new PlayerSunShadowPass();
  readonly localShadows = new PlayerLocalShadowPass();

  initialized = false;
  quality: Scene3DQualitySettings = DEFAULT_SCENE3D_QUALITY;
  postLighting: MapLighting | null = null;

  private readonly pixelRatio = Math.min(devicePixelRatio, VIEWPORT_CONFIG.maxPixelRatio);
  private readonly utilityDepth: UtilityDepthPass;
  private readonly sunDirection = new Vector3();
  private readonly mediaColor = new Color();
  private readonly skyColor = new Color();
  private readonly background = new Color();

  private initPromise: Promise<void> | null = null;
  private smoke: MixedResolutionSmoke | null = null;
  private post: ScenePostProcess | null = null;
  private drawnWidth = 0;
  private drawnHeight = 0;

  constructor(
    canvas: HTMLCanvasElement,
    private readonly scene: Scene,
    onDeviceLost: () => void,
  ) {
    this.renderer = new WebGPURenderer({ canvas, antialias: true, powerPreference: 'high-performance' });
    this.renderer.setPixelRatio(this.pixelRatio);
    this.renderer.onDeviceLost = onDeviceLost;
    // Three's painterSortStable with the map surface's program before the material, of which every batch has
    // its own: VRF orders opaque draws by program, then material (RenderMaterial.SortId). The material id
    // already came before depth. Everything else is program 0 and keeps Three's order.
    this.renderer.setOpaqueSort((a, b) => (a.groupOrder ?? 0) - (b.groupOrder ?? 0)
      || (a.renderOrder ?? 0) - (b.renderOrder ?? 0)
      || (a.material === null ? 0 : surfaceProgram(a.material)) - (b.material === null ? 0 : surfaceProgram(b.material))
      || (a.material === null ? 0 : materialId(a.material)) - (b.material === null ? 0 : materialId(b.material))
      || (a.z ?? 0) - (b.z ?? 0)
      || (a.id ?? 0) - (b.id ?? 0));
    // A frame is several passes over one cleared target.
    this.renderer.autoClear = false;
    this.utilityDepth = new UtilityDepthPass(this.renderer, this.scene);
    this.localShadows.setEnabled(this.quality.dynamicShadows === 'all');
  }

  init(options: PipelineInitOptions): Promise<void> {
    if (options.isStopped() || this.initialized) return Promise.resolve();
    if (this.initPromise !== null) return this.initPromise;
    this.initPromise = (async () => {
      await this.renderer.init();
      if (options.isStopped()) {
        void this.renderer.dispose();
        return;
      }
      this.initialized = true;
      this.smoke = new MixedResolutionSmoke(this.renderer, options.effects.smokeLight, options.figuresUniforms);
      options.effects.root.add(this.smoke.composite);
      if (this.post !== null) {
        await this.post.prepareUpscaler().catch(() => undefined);
        if (options.isStopped()) {
          void this.renderer.dispose();
          return;
        }
      }
      options.onInitialized();
    })();
    return this.initPromise;
  }

  createShadowHooks(
    smokeShadows: SmokeSunShadowUniforms,
    pointLights: DynamicPointLightUniforms,
  ): MapShadowHooks {
    return {
      sunShadowVisibility: (worldPos, normal) => tslPlayerSunShadowVisibility(worldPos, normal, this.playerShadows.uniforms),
      smokeShadowVisibility: (worldPos) => tslSmokeSunShadowVisibility(worldPos, smokeShadows),
      localShadowVisibility: (lightIndex, worldPos, normal) => tslLocalDynamicShadowVisibility(lightIndex, worldPos, normal, this.localShadows.uniforms),
      dynamicPointLighting: (worldPos, normal) => tslEvaluateDynamicPointLights(worldPos, normal, pointLights),
    };
  }

  readonly supportsCapability = (name: GpuCapability): boolean => {
    if (!this.initialized) return false;
    if (name === GPU_CAPABILITY.textureCompressionBc || name === GPU_CAPABILITY.bptc) {
      return hasBptcSupport(this.renderer);
    }
    if (
      name === GPU_CAPABILITY.s3tc
      || name === GPU_CAPABILITY.s3tcSrgb
      || name === GPU_CAPABILITY.textureCompressionS3tc
    ) {
      if (isWebGpuBackend(this.renderer)) return this.renderer.hasFeature(GPU_CAPABILITY.textureCompressionBc);
      const backend = this.renderer.backend as BackendWithExtensions | undefined;
      if (backend?.extensions !== undefined) {
        return backend.extensions.has(name === GPU_CAPABILITY.textureCompressionS3tc ? GPU_CAPABILITY.s3tc : name);
      }
      return this.renderer.hasFeature(GPU_CAPABILITY.textureCompressionS3tc)
        || this.renderer.hasFeature(GPU_CAPABILITY.textureCompressionBc)
        || this.renderer.hasFeature(name);
    }
    if (name === GPU_CAPABILITY.rgtc) {
      if (isWebGpuBackend(this.renderer)) return this.renderer.hasFeature(GPU_CAPABILITY.textureCompressionBc);
      const backend = this.renderer.backend as BackendWithExtensions | undefined;
      if (backend?.extensions !== undefined) return backend.extensions.has(name);
      return this.renderer.hasFeature(name) || this.renderer.hasFeature(GPU_CAPABILITY.textureCompressionBc);
    }
    return this.renderer.hasFeature(name);
  };

  supportsBptc(): boolean {
    return this.initialized && hasBptcSupport(this.renderer);
  }

  supportsHdrRenderTargets(): boolean {
    if (!this.initialized) return false;
    if (isWebGpuBackend(this.renderer)) return true;
    const backend = this.renderer.backend as BackendWithExtensions | undefined;
    if (backend?.extensions !== undefined) return backend.extensions.has(GPU_CAPABILITY.colorBufferFloat);
    return this.renderer.hasFeature(GPU_CAPABILITY.colorBufferFloat)
      || this.renderer.hasFeature(GPU_CAPABILITY.rg11b10ufloatRenderable);
  }

  setQuality(quality: Scene3DQualitySettings, isStaging: boolean): void {
    this.quality = quality;
    // Do not dispose/rebuild sceneColor while compileAsync() holds references to its attachments.
    if (!isStaging) this.post?.setQuality(quality);
    this.localShadows.setEnabled(quality.dynamicShadows === 'all');
  }

  applyTheme(media: Color, sky: Color, hasMap: boolean): void {
    this.mediaColor.copy(media);
    this.skyColor.copy(sky);
    this.updateBackground(hasMap);
  }

  /** Clear colour behind a map's sky; the dark media surface when only players are shown. */
  updateBackground(hasMap: boolean): void {
    this.background.copy(hasMap ? this.skyColor : this.mediaColor);
  }

  resetPostHistory(): void {
    this.post?.resetHistory();
  }

  resetRenderTarget(): void {
    this.renderer.setMRT(null);
    this.renderer.setRenderTarget(null);
  }

  beginStagingPost(lighting: MapLighting): ScenePostProcess {
    this.post = new ScenePostProcess(lighting, this.renderer, this.quality);
    this.post.begin(this.renderer, 1, 1);
    return this.post;
  }

  applyQualityToPost(): void {
    this.post?.setQuality(this.quality);
  }

  /**
   * compileAsync() skips draw-time material hooks, so a key a hook sets (foliage alpha-to-coverage follows the bound
   * target) would compile one pipeline here and another on the first draw.
   */
  compileAsDrawn(objects: Object3D, camera: Camera, scene: Scene): Promise<void> {
    objects.traverse((mesh) => {
      if (!(mesh instanceof Mesh)) return;
      for (const material of [mesh.material].flat()) {
        // Three passes a null group for a mesh drawn whole.
        material.onBeforeRender(this.renderer, scene, camera, mesh.geometry, mesh, null);
      }
    });
    return this.renderer.compileAsync(objects, camera, scene);
  }

  resetMapPasses(wasStaging: boolean): void {
    this.utilityDepth.resetMap();
    this.playerShadows.setWorld(null);
    this.post?.dispose();
    this.post = null;
    if (wasStaging && this.initialized) {
      this.resetRenderTarget();
    }
    this.playerShadows.uniforms.playerSunShadowEnabled.value = false;
  }

  configureMapLighting(map: MapSceneObjects | null, rawMap: MapScene | null): void {
    if (map !== null) {
      this.playerShadows.setWorld(map.sunCasters);
    }
    const lighting = map === null ? null : rawMap!.lighting;
    this.postLighting = this.supportsHdrRenderTargets() ? lighting : null;
    this.sunDirection.set(0, 0, 0);
    this.playerShadows.setAngularDiameter(lighting?.sunShadow?.angularDiameter ?? VIEWPORT_CONFIG.defaultSunAngularDiameter);
    if (lighting?.sunShadow?.castShadows !== false && lighting?.sunColor.some((channel) => channel > 0)) {
      this.sunDirection.fromArray(sourcePoint(lighting.sunDirection));
    }
    this.updateBackground(map !== null);
  }

  setShadowCasters(casters: readonly PlayerSunShadowCaster[]): void {
    this.playerShadows.setCasters(casters);
    this.localShadows.setCasters(casters);
  }

  renderFrame(input: RenderFrameInput): boolean {
    const {
      viewportWidth, viewportHeight, cameraAspectRatio, isCameraMode,
      camera, skyCamera, skyViewport, map, effects, combat, firstPerson,
    } = input;

    // Resizing clears a canvas. Keep held buffers intact and resize only in
    // the same animation frame that submits their replacement image.
    if (this.drawnWidth !== viewportWidth || this.drawnHeight !== viewportHeight) {
      this.renderer.setSize(viewportWidth, viewportHeight, false);
      this.drawnWidth = viewportWidth;
      this.drawnHeight = viewportHeight;
    }

    const viewport = cameraViewport(viewportWidth, viewportHeight, isCameraMode ? cameraAspectRatio : null);
    // All offscreen passes and the presentation aperture use these same
    // integer device pixels. Three's drawing buffer floors the canvas size.
    const canvasWidth = Math.floor(viewportWidth * this.pixelRatio);
    const canvasHeight = Math.floor(viewportHeight * this.pixelRatio);
    const width = Math.min(canvasWidth, Math.round(viewport.width * this.pixelRatio));
    const height = Math.min(canvasHeight, Math.round(viewport.height * this.pixelRatio));
    if (width === 0 || height === 0) return false;

    const x = Math.floor((canvasWidth - width) / 2);
    const y = Math.floor((canvasHeight - height) / 2);
    const aspect = width / height;
    if (camera.aspect !== aspect) {
      camera.aspect = aspect;
      camera.updateProjectionMatrix();
    }
    camera.updateMatrixWorld();
    map?.setView(camera);

    const viewmodelVisible = input.prepareViewAndCombat();
    effects.prepare(camera, !isCameraMode);

    const lighting = this.postLighting;
    const usePost = lighting !== null;
    const effectsBloom = usePost && effects.hasVisibleBloom(camera);
    const water = map?.visibleWater ? map.waterOpaqueScene : null;
    const sharedOpaque = usePost && (water !== null || effects.needsSceneDepth(camera));
    input.mapOutputLinear.value = effects.linearOutput.value = input.figuresOutputLinear.value = usePost;

    // 1. Shadows: finish pose, particle and visibility work before submitting the first GPU pass.
    this.playerShadows.render(this.renderer, camera, this.sunDirection, input.hiddenPov);
    this.localShadows.render(this.renderer, map?.bakedLocalLightBinding?.activeLights ?? [], input.hiddenPov);

    if (usePost) {
      this.post ??= new ScenePostProcess(lighting, this.renderer, this.quality);
    }

    let renderW = width;
    let renderH = height;
    const prepareTransparency = (depth: DepthTexture | null) => {
      effects.setSceneDepth(depth, camera.near, camera.far);
      this.smoke?.prepare(camera, effects.smokeInputs, depth, renderW, renderH);
    };

    if (!usePost) {
      combat.world.visible = false;
      const depth = this.utilityDepth.render(camera, effects, map, width, height, input.cutPlaneConstant);
      combat.world.visible = true;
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
    if (usePost) this.post!.beginFrame(camera);

    try {
      // 2. Skybox pass
      const behind = map?.background ?? null;
      if (behind !== null) {
        behind.aim(camera, skyCamera);
        this.renderer.render(behind.scene, skyCamera);
        if (usePost && behind.feathered !== null && behind.effects!.needsOpaqueDepth(skyCamera)) {
          behind.effects!.setOpaqueDepth({
            texture: this.post!.sampleSceneDepth(this.renderer, true),
            viewport: skyViewport.set(0, 0, renderW, renderH),
          });
          this.renderer.render(behind.feathered, skyCamera);
        }
        // The skybox is scaled down: only depth says it is behind the map.
        this.renderer.clearDepth();
      }

      // 3. Opaque + Depth + Smoke/Water/Transparent passes
      if (usePost && map?.occluders) this.renderer.render(map.occluders, camera);
      let opaqueDepth: DepthTexture | null;
      if (sharedOpaque && this.smoke !== null) {
        opaqueDepth = this.post!.renderWithOpaqueScene(
          this.renderer, this.scene, camera, water, this.smoke.composite, prepareTransparency,
        );
      } else {
        this.renderer.render(this.scene, camera);
        opaqueDepth = usePost ? this.post!.sampleSceneDepth(this.renderer, viewmodelVisible) : null;
      }
      if (usePost) this.post!.setAmbientOcclusionDepth(opaqueDepth, camera);

      // 4. First-person Viewmodel pass
      if (viewmodelVisible) firstPerson.renderViewmodel(this.renderer, renderW, renderH);
    } finally {
      if (usePost) {
        this.post!.endFrame(camera);
        this.renderer.setMRT(null);
      }
    }

    // 5. PostProcess / FSR presentation pass
    if (usePost) {
      this.post!.present(this.renderer, effectsBloom ? effects.bloomScene : null, camera, input.exposureStep());
    }

    // 6. POV Screen Overlay pass
    firstPerson.renderOverlay(this.renderer, width, height);
    return true;
  }

  dispose(): void {
    this.playerShadows.dispose();
    this.localShadows.dispose();
    this.utilityDepth.dispose();
    this.smoke?.dispose();
    this.smoke = null;
    this.post?.dispose();
    this.post = null;
    if (this.initialized) {
      this.initialized = false;
      void this.renderer.dispose();
    }
  }
}
