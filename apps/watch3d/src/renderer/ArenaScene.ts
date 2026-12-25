import {
  Color, DataTexture, DirectionalLight, EquirectangularReflectionMapping, FogExp2,
  HemisphereLight, Layers, MathUtils, MeshBasicNodeMaterial, NoToneMapping, PCFShadowMap, RenderPipeline, RGBAFormat,
  Scene, SRGBColorSpace, WebGPURenderer,
} from 'three/webgpu';
import { pass, reference, rtt } from 'three/tsl';
import { fxaa } from 'three/addons/tsl/display/FXAANode.js';
import { createPlinth } from './tabletop';
import { MAP_WIDTH, sourceDirection } from './coords';
import type { CameraPreset, MapLighting, MapLoadProgress, RenderQuality, SandboxFrame } from '../types/sandbox';
import { TIERS, TRANSLUCENT_LAYER } from './quality';
import { CameraRig } from './CameraRig';
import { DirectorTracker, type DirectorShot } from './DirectorTracker';
import { WebXRBridge } from './WebXRBridge';
import { CurvedStreamScreen } from './CurvedStreamScreen';
import { MapSandbox } from './MapSandbox';
import { TacticalOverlay } from './TacticalOverlay';
import { TEAM_LAYER } from './Operator';
import { disposeTree } from './resources';
import { createCS2VPost, type VPostController } from './shaders/vpost';

interface ArenaSceneEvents {
  onFrame(now: number): void;
  onManualCamera(): void;
  onXRChange(supported: boolean, presenting: boolean): void;
  onMapLoadProgress(progress: MapLoadProgress | null): void;
}

export class ArenaScene {
  private readonly renderer = new WebGPURenderer({
    alpha: true,
    antialias: false,
    powerPreference: 'high-performance',
  });
  private readonly scene = new Scene();
  private readonly key = new DirectionalLight();
  private readonly fill = new HemisphereLight();
  private readonly post: RenderPipeline;
  private readonly scenePass: ReturnType<typeof pass>;
  private readonly actorPass: ReturnType<typeof pass>;
  private readonly actorMask = new MeshBasicNodeMaterial();
  private readonly filtered = new Map<VPostController['outputNode'], ReturnType<typeof fxaa>>();
  private readonly plinth = createPlinth();
  private readonly vpost: VPostController;
  private quality: RenderQuality = 'medium';
  private lighting?: MapLighting;
  private readonly fallbackEnv: DataTexture;
  private lastEnv: typeof this.scene.environment = null;
  private readonly rig: CameraRig;
  private readonly xr: WebXRBridge;
  private readonly director = new DirectorTracker();
  private directing = false;
  private frame: SandboxFrame | null = null;
  private shot?: DirectorShot;
  private readonly screen = new CurvedStreamScreen();
  private readonly sandbox: MapSandbox;
  private readonly tactical = new TacticalOverlay();
  private readonly stage = document.createElement('div');
  private readonly observer: ResizeObserver;
  private lastTime = performance.now() / 1000;
  private ready = false;
  private disposed = false;

  constructor(container: HTMLElement, video: HTMLVideoElement, events: ArenaSceneEvents) {
    this.sandbox = new MapSandbox(events.onMapLoadProgress, () => {
      if (!this.disposed) this.key.shadow.needsUpdate = true;
    });
    const { renderer, scene, key, stage } = this;
    this.rig = new CameraRig(renderer.domElement, () => {
      this.setDirectorMode(false);
      events.onManualCamera();
    });
    renderer.outputColorSpace = SRGBColorSpace;
    // CS2 VPOST Filmic curve in `vpost.ts` owns tonemapping (no double tonemap).
    renderer.toneMapping = NoToneMapping;
    renderer.shadowMap.enabled = true;
    renderer.shadowMap.type = PCFShadowMap;
    renderer.domElement.style.cssText = 'display:block;width:100%;height:100%';
    stage.style.cssText = `position:relative;width:100%;height:100%;overflow:hidden;
      background:radial-gradient(ellipse at 50% 46%,#151619 0%,#090a0c 72%)`;
    stage.append(renderer.domElement, this.tactical.labels.domElement);
    container.append(stage);

    scene.fog = new FogExp2(new Color(0x090a0c), 0.004);
    // Keep scene.environment non-null from frame 0 so loading detail.glbuf's IBL probe
    // never flips USE_ENVMAP and forces a 350-material WebGPU shader recompile.
    this.fallbackEnv = new DataTexture(new Uint8Array([128, 128, 128, 255]), 1, 1, RGBAFormat);
    this.fallbackEnv.mapping = EquirectangularReflectionMapping;
    this.fallbackEnv.needsUpdate = true;
    scene.environment = this.fallbackEnv;
    scene.environmentIntensity = 0;
    const studioKey = new DirectionalLight(0xfff4df, 0.45);
    studioKey.position.set(-5, 11, 4);
    const rim = new DirectionalLight(0x78c8ff, 0.4);
    studioKey.userData.studio = rim.userData.studio = true;
    rim.position.set(3, 4, -7);

    key.shadow.autoUpdate = false;
    Object.assign(key.shadow.camera, { left: -12, right: 12, top: 12, bottom: -12, near: 0.2, far: 36 });
    key.shadow.camera.updateProjectionMatrix();
    key.layers.enable(TRANSLUCENT_LAYER);
    this.fill.layers.enable(TRANSLUCENT_LAYER);
    this.rig.camera.layers.enable(TRANSLUCENT_LAYER);

    scene.add(studioKey, rim, this.screen.root, this.plinth, key, this.fill, this.sandbox.root, this.tactical.root);
    this.setVideoElement(video);

    // Three.js native TSL RenderPipeline: full CS2 VPOST (Filmic + tinted Bloom + actor outline halo + flash)
    this.post = new RenderPipeline(renderer);
    this.post.outputColorTransform = false;
    const scenePass = this.scenePass = pass(scene, this.rig.camera, { samples: 0 });
    // Only live team silhouettes belong in the spectator halo. Replaying the
    // whole overlay here also outlined smoke, sight cones, fire and weapons.
    const masks = new Layers();
    masks.set(TEAM_LAYER.CT);
    masks.enable(TEAM_LAYER.T);
    this.actorMask.colorNode = reference('userData.outlineColor', 'color', null);
    const actorPass = this.actorPass = pass(this.tactical.root, this.rig.camera, { samples: 0 });
    actorPass.setLayers(masks);
    actorPass.overrideMaterial = this.actorMask;
    this.vpost = createCS2VPost(
      scenePass.getTextureNode('output'),
      actorPass.getTextureNode('output'),
    );
    this.syncPost();

    const resize = () => {
      const { clientWidth: width, clientHeight: height } = stage;
      if (!width || !height) return;
      this.rig.resize(width, height, 0, 0);
      if (!renderer.xr.isPresenting) renderer.setSize(Math.max(width, 64), Math.max(height, 64), false);
      this.tactical.resize(width, height, 56, 76);
    };
    resize();
    this.observer = new ResizeObserver(resize);
    this.observer.observe(stage);

    this.xr = new WebXRBridge(renderer.xr, (supported, presenting) => {
      this.tactical.labels.domElement.style.visibility = presenting ? 'hidden' : '';
      if (!presenting) {
        this.setQuality(this.quality);
        resize();
      }
      events.onXRChange(supported, presenting);
    });
    scene.add(this.xr.xrRig);

    void renderer.init().then(() => {
      if (this.disposed) return;
      this.ready = true;
      this.setQuality(this.quality);
      resize();
      renderer.setAnimationLoop(() => {
        if (this.disposed) return;
        const now = performance.now();
        events.onFrame(now);
        const time = now / 1000;
        const dt = Math.min(time - this.lastTime, 0.1);
        this.lastTime = time;
        const immersive = renderer.xr.isPresenting;
        if (!immersive) {
          if (this.directing) this.rig.direct(this.shot, this.sandbox.mapTransform);
          this.rig.update(dt);
        }
        this.sandbox.setCameraPosition(immersive ? this.xr.camera.position : this.rig.camera.position);
        const fx = this.sandbox.effects;
        fx.uWaterTime.value = time;
        fx.uWaterScale.value = this.sandbox.mapTransform.scale;
        fx.uWaterCam.value.set(this.rig.camera.near, this.rig.camera.far, 0, 0);
        if (this.lastEnv !== fx.sky) {
          this.lastEnv = fx.sky;
          this.sandbox.invalidateBindings();
          scene.environment = fx.sky ?? this.fallbackEnv;
          scene.environmentIntensity = fx.sky ? 0.55 : 0;
        }
        this.screen.update(time);
        if (this.lighting !== this.sandbox.lighting) this.setLighting(this.sandbox.lighting);
        this.tactical.update(time, this.sandbox.mapTransform, key, this.fill);
        this.sandbox.setWideView(!immersive && 'isWebGPUBackend' in renderer.backend &&
          this.rig.focusDistance >= MAP_WIDTH * 0.8, this.tactical.lightCount);
        if (immersive) {
          renderer.render(scene, this.xr.camera);
          return;
        }
        this.post.render();
        this.tactical.renderLabels(this.rig.camera);
      });
    }).catch((err) => {
      if (!this.disposed) console.error('WebGPURenderer init failed', err);
    });
  }

  private setLighting(light?: MapLighting) {
    this.lighting = light;
    this.vpost.setLighting(light);
    this.syncPost();
    const { key, fill } = this;
    if (!light) {
      key.position.set(-5, 11, 4);
      key.color.set(0xfff4df);
      key.intensity = 2.1;
      key.castShadow = false;
      fill.color.set(0xffffff);
      fill.groundColor.set(0xffffff);
      fill.intensity = 1;
      return;
    }
    sourceDirection(light.sunDirection, key.position).multiplyScalar(18);
    this.sandbox.effects.setLighting(light);
    key.color.fromArray(light.sunColor);
    key.intensity = Math.PI * light.sunIntensity;
    key.castShadow = light.sunShadow.cast_shadows;
    key.shadow.needsUpdate = true;
    const penumbra = Math.tan(MathUtils.degToRad(light.sunShadow.angular_diameter / 2));
    key.shadow.radius = Math.max(1, penumbra * key.shadow.mapSize.x / 24);
    fill.color.fromArray(light.skyColor);
    fill.groundColor.fromArray(light.groundColor);
    fill.intensity = Math.PI * 0.55;
  }

  setVideoElement(video: HTMLVideoElement | null) { this.screen.setVideoElement(video); }
  get isXRPresenting() { return this.xr.isXRPresenting; }
  enterXR() { return this.xr.enterXR(); }
  exitXR() { return this.xr.exitXR(); }

  setQuality(quality: RenderQuality) {
    this.quality = quality;
    this.vpost.setQuality(quality);
    if (!this.ready || this.renderer.xr.isPresenting) return;
    const tier = TIERS[quality];
    this.actorPass.setResolutionScale(quality === 'medium' ? 0.5 : 1);
    const { renderer, key: { shadow } } = this;
    const dpr = Math.min(window.devicePixelRatio, tier.dpr);
    if (renderer.getPixelRatio() !== dpr) renderer.setPixelRatio(dpr);
    shadow.mapSize.setScalar(Math.min(tier.shadow, 2048));
    const texel = 24 / shadow.mapSize.x;
    shadow.normalBias = texel;
    shadow.bias = -0.5 * texel / (shadow.camera.far - shadow.camera.near);
    this.sandbox.setQuality(quality, Math.min(tier.anisotropy, 16));
    this.setLighting(this.sandbox.lighting);
  }

  setMap(id: string) { return this.sandbox.setMap(id); }

  setDirectorMode(enabled: boolean) {
    if (enabled === this.directing) return;
    this.directing = enabled;
    this.director.reset();
    this.shot = enabled && this.frame ? this.director.track(this.frame) : undefined;
    this.rig.setDirectorMode(enabled);
  }

  setCameraPreset(preset: CameraPreset) {
    this.setDirectorMode(false);
    this.rig.setCameraPreset(preset);
  }

  resetCamera() {
    this.setDirectorMode(false);
    this.rig.resetCamera();
  }

  setRoofCut(enabled: boolean, z: number) {
    this.sandbox.setRoofCut(enabled, z);
    this.key.shadow.needsUpdate = true;
  }

  setTacticalVisibility(opts: { showLabels: boolean; showSightlines: boolean }) {
    this.tactical.setVisibility(opts.showLabels, opts.showSightlines);
  }

  pushFrame(frame: SandboxFrame | null) {
    this.frame = frame;
    if (!frame) this.director.reset();
    this.shot = this.directing && frame ? this.director.track(frame) : undefined;
    this.tactical.pushFrame(frame);
    this.sandbox.effects.pushFrame(frame);
    this.vpost.pushFrame(frame);
    if (this.vpost.setActorsVisible(!!frame?.players.some(p => p.alive))) this.syncPost();
  }

  private syncPost() {
    // Refraction copies the opaque depth buffer. WebGPU cannot copy a
    // multisampled depth texture into a single-sample viewport texture.
    const samples = this.sandbox.effects.hasWater ? 0 : TIERS[this.quality].samples;
    const { renderTarget, options } = this.scenePass;
    if (options.samples !== samples) {
      renderTarget.dispose();
      renderTarget.samples = options.samples = samples;
    }
    const composite = this.vpost.outputNode;
    let output = this.filtered.get(composite);
    if (!samples && this.quality !== 'low' && !output) {
      output = fxaa(rtt(composite, null, null, { depthBuffer: false }));
      this.filtered.set(composite, output);
    }
    const next = !samples && output ? output : composite;
    if (this.post.outputNode === next) return;
    this.post.outputNode = next;
    this.post.needsUpdate = true;
  }

  dispose() {
    if (this.disposed) return;
    this.disposed = true;
    this.renderer.setAnimationLoop(null);
    this.xr.dispose();
    this.observer.disconnect();
    this.rig.dispose();
    this.screen.dispose();
    this.sandbox.dispose();
    this.tactical.dispose();
    this.key.shadow.dispose();
    disposeTree(this.plinth);
    for (const filter of this.filtered.values()) {
      filter.textureNode.dispose();
      filter.dispose();
    }
    this.actorMask.dispose();
    this.actorPass.dispose();
    this.scenePass.dispose();
    this.vpost.dispose();
    this.post.dispose();
    this.fallbackEnv.dispose();
    this.scene.clear();
    if (this.ready) this.renderer.dispose();
    this.stage.remove();
  }
}
