import {
  Color, DirectionalLight, FogExp2, HalfFloatType, HemisphereLight, MathUtils, PCFShadowMap, PMREMGenerator,
  Scene, SRGBColorSpace, WebGLRenderer, WebGLRenderTarget,
} from 'three';
import { RoomEnvironment } from 'three/addons/environments/RoomEnvironment.js';
import { CopyPass, EffectComposer, RenderPass, Selection } from 'postprocessing';
import { MapPostPass } from './MapPostPass';
import { createPlinth } from './tabletop';
import { sourceDirection } from './coords';
import type { Watch3DRendererHandle } from '../types/runtime';
import type { CameraPreset, MapLighting, RenderQuality, SandboxFrame } from '../types/sandbox';
import { TIERS } from './quality';
import { CameraRig } from './CameraRig';
import { CurvedStreamScreen } from './CurvedStreamScreen';
import { MapSandbox } from './MapSandbox';
import { TacticalOverlay } from './TacticalOverlay';

export class ArenaScene implements Watch3DRendererHandle {
  private readonly renderer = new WebGLRenderer({ alpha: true, powerPreference: 'high-performance' });
  private readonly scene = new Scene();
  private readonly environment: WebGLRenderTarget;
  private readonly key = new DirectionalLight();
  private readonly fill = new HemisphereLight();
  private readonly post: MapPostPass;
  private readonly bed = new CopyPass();
  private quality: RenderQuality = 'high';
  private lighting?: MapLighting;
  private readonly composer: EffectComposer;
  private readonly rig = new CameraRig(this.renderer.domElement);
  private readonly screen = new CurvedStreamScreen();
  private readonly sandbox = new MapSandbox();
  private readonly tactical = new TacticalOverlay();
  private readonly stage = document.createElement('div');
  private readonly observer: ResizeObserver;
  private lastTime = performance.now() / 1000;
  private disposed = false;

  constructor(container: HTMLElement, video: HTMLVideoElement) {
    const { renderer, scene, key, stage } = this;
    renderer.localClippingEnabled = true;
    renderer.outputColorSpace = SRGBColorSpace;
    renderer.shadowMap.enabled = true;
    renderer.shadowMap.type = PCFShadowMap;
    renderer.domElement.style.display = 'block';
    stage.style.cssText = `position:relative;width:100%;height:100%;overflow:hidden;
      background:radial-gradient(ellipse at 50% 46%,#151619 0%,#090a0c 72%)`;
    stage.append(renderer.domElement, this.tactical.labels.domElement);
    container.append(stage);

    const studio = new Scene();
    studio.fog = new FogExp2(new Color(0x090a0c), 0.007);
    const room = new RoomEnvironment();
    const pmrem = new PMREMGenerator(renderer);
    this.environment = pmrem.fromScene(room, 0.04);
    room.dispose();
    pmrem.dispose();
    studio.environment = this.environment.texture;
    studio.environmentIntensity = 0.52;
    const studioKey = new DirectionalLight(0xfff4df, 2.1);
    studioKey.position.set(-5, 11, 4);
    const rim = new DirectionalLight(0x78c8ff, 1.65);
    rim.position.set(3, 4, -7);
    studio.add(studioKey, rim, this.screen.root, createPlinth());

    key.shadow.autoUpdate = false;
    Object.assign(key.shadow.camera, { left: -9, right: 9, top: 9, bottom: -9, near: 0.2, far: 32 });
    key.shadow.camera.updateProjectionMatrix();
    key.layers.enable(1);
    this.fill.layers.enable(1);
    scene.add(key, this.fill, this.sandbox.root, this.tactical.root);
    this.setVideoElement(video);

    const hdr = renderer.extensions.has('EXT_color_buffer_float');
    this.composer = new EffectComposer(renderer, {
      frameBufferType: hdr ? HalfFloatType : undefined,
    });
    // Preserve studio depth for occlusion but keep the SDR stream out of map VPOST.
    const background = new CopyPass();
    const world = new RenderPass(scene, this.rig.camera);
    world.clearPass.depth = false;
    const backdrop = new RenderPass(studio, this.rig.camera);
    backdrop.needsDepthBlit = false;
    // Sample a stable copy of the opaque depth and color, never a bound attachment.
    const translucent = new RenderPass(scene, this.rig.camera);
    translucent.selection = new Selection([], 1);
    translucent.clearPass.enabled = false;
    translucent.skipShadowMapUpdate = true;
    translucent.needsDepthBlit = false;
    this.post = new MapPostPass(background.texture, hdr, this.rig, this.sandbox, this.tactical.root);
    this.composer.addPass(backdrop);
    this.composer.addPass(background);
    this.composer.addPass(world);
    this.composer.addPass(this.bed);
    this.composer.addPass(translucent);
    this.composer.addPass(this.post);
    this.setQuality(this.quality);

    // The full-bleed stage can sit underneath a wrapping header and transport.
    const shell = container.closest('main')?.parentElement;
    const header = shell?.querySelector(':scope > header');
    const footer = shell?.querySelector(':scope > footer');
    const resize = () => {
      const { clientWidth: width, clientHeight: height } = stage;
      if (!width || !height) return;
      const rect = stage.getBoundingClientRect();
      const top = header ? Math.max(0, header.getBoundingClientRect().bottom - rect.top) : 0;
      const bottom = footer ? Math.max(0, rect.bottom - footer.getBoundingClientRect().top) : 0;
      this.rig.resize(width, height, top, bottom);
      this.composer.setSize(width, height);
      this.tactical.resize(width, height, top, bottom);
    };
    resize();
    this.observer = new ResizeObserver(resize);
    this.observer.observe(stage);
    if (header) this.observer.observe(header);
    if (footer) this.observer.observe(footer);
    renderer.setAnimationLoop(() => {
      const time = performance.now() / 1000;
      const dt = Math.min(time - this.lastTime, 0.1);
      this.lastTime = time;
      this.rig.update(dt);
      this.screen.update(time);
      if (this.lighting !== this.sandbox.lighting) this.setLighting(this.sandbox.lighting);
      this.tactical.update(time, this.sandbox.mapTransform, key, this.fill);
      const fx = this.sandbox.effects;
      this.bed.enabled = fx.hasWater && this.quality !== 'low';
      fx.uniforms.uBed.value = this.bed.enabled ? this.bed.texture : null;
      fx.uniforms.uWaterView.value.set(time, this.bed.enabled ? this.sandbox.mapTransform.scale : 0,
        this.rig.camera.near, this.rig.camera.far);
      this.composer.render(dt);
      this.tactical.renderLabels(this.rig.camera);
    });
  }

  private setLighting(light?: MapLighting) {
    this.lighting = light;
    this.post.setLighting(light);
    const { key, fill } = this;
    if (!light) {
      // Neutral studio preview while the map is loading.
      key.position.set(-5, 11, 4);
      key.color.set(0xfff4df);
      key.intensity = 2.1;
      key.castShadow = false;
      fill.color.set(0xffffff);
      fill.groundColor.set(0xffffff);
      fill.intensity = 1;
      return;
    }
    sourceDirection(light.sunDirection, key.position).multiplyScalar(16);
    this.sandbox.effects.setLighting(light);
    key.color.fromArray(light.sunColor);
    // Source diffuse and probes are E/pi; Three's Lambert BRDF divides by pi.
    key.intensity = Math.PI * light.sunIntensity;
    key.castShadow = light.sunShadow.cast_shadows;
    key.shadow.needsUpdate = true;
    const penumbra = Math.tan(MathUtils.degToRad(light.sunShadow.angular_diameter / 2));
    key.shadow.radius = Math.max(1, penumbra * key.shadow.mapSize.x / 18);
    fill.color.fromArray(light.skyColor);
    fill.groundColor.fromArray(light.groundColor);
    fill.intensity = Math.PI;
  }

  setVideoElement(video: HTMLVideoElement | null) { this.screen.setVideoElement(video); }
  setQuality(quality: RenderQuality) {
    this.quality = quality;
    const tier = TIERS[quality];
    const { renderer, composer, key: { shadow } } = this;
    const dpr = Math.min(window.devicePixelRatio, tier.dpr);
    if (renderer.getPixelRatio() !== dpr) renderer.setPixelRatio(dpr);
    composer.multisampling = Math.min(tier.samples, renderer.capabilities.maxSamples);
    shadow.mapSize.setScalar(Math.min(tier.shadow, renderer.capabilities.maxTextureSize));
    const texel = 18 / shadow.mapSize.x;
    shadow.normalBias = texel;
    shadow.bias = -0.5 * texel / (shadow.camera.far - shadow.camera.near);
    this.sandbox.setQuality(quality, renderer.capabilities.getMaxAnisotropy());
    this.post.setQuality(quality);
    this.setLighting(this.sandbox.lighting);
    composer.setSize(this.stage.clientWidth, this.stage.clientHeight);
  }
  setMap(id: string) { return this.sandbox.setMap(id); }
  setCameraPreset(preset: CameraPreset) { this.rig.setCameraPreset(preset); }
  resetCamera() { this.rig.resetCamera(); }
  setRoofCut(enabled: boolean, z: number) {
    this.sandbox.setRoofCut(enabled, z);
    this.key.shadow.needsUpdate = true;
  }
  setTacticalVisibility(opts: { showLabels: boolean; showSightlines: boolean }) {
    this.tactical.setVisibility(opts.showLabels, opts.showSightlines);
  }
  pushFrame(frame: SandboxFrame | null) {
    this.tactical.pushFrame(frame);
    this.sandbox.effects.pushFrame(frame);
    this.post.pushFrame(frame);
    // Static maps only need another shadow pass on map/roof changes or actor removal.
    const moving = !!frame?.players.some((player) => player.alive);
    if (this.key.shadow.autoUpdate && !moving) this.key.shadow.needsUpdate = true;
    this.key.shadow.autoUpdate = moving;
  }

  dispose() {
    if (this.disposed) return;
    this.disposed = true;
    this.renderer.setAnimationLoop(null);
    this.observer.disconnect();
    this.rig.dispose();
    this.screen.dispose();
    this.sandbox.dispose();
    this.tactical.dispose();
    this.key.shadow.dispose();
    this.environment.dispose();
    this.composer.dispose();
    this.scene.clear();
    this.renderer.dispose();
    this.renderer.forceContextLoss();
    this.stage.remove();
  }
}
