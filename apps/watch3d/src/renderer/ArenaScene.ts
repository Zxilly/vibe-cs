import {
  Color, DirectionalLight, FogExp2, HalfFloatType, PCFShadowMap, PMREMGenerator,
  Scene, SRGBColorSpace, WebGLRenderer, WebGLRenderTarget,
} from 'three';
import { RoomEnvironment } from 'three/addons/environments/RoomEnvironment.js';
import {
  BloomEffect, EffectComposer, EffectPass, RenderPass, ToneMappingEffect, ToneMappingMode,
} from 'postprocessing';
import type { Watch3DRendererHandle } from '../types/runtime';
import type { CameraPreset, SandboxFrame } from '../types/sandbox';
import { CameraRig } from './CameraRig';
import { CurvedStreamScreen } from './CurvedStreamScreen';
import { MapSandbox } from './MapSandbox';
import { TacticalOverlay } from './TacticalOverlay';

export class ArenaScene implements Watch3DRendererHandle {
  private readonly renderer = new WebGLRenderer({ alpha: true, powerPreference: 'high-performance' });
  private readonly scene = new Scene();
  private readonly environment: WebGLRenderTarget;
  private readonly key = new DirectionalLight(0xfff4df, 2.1);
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
    renderer.setPixelRatio(Math.min(window.devicePixelRatio, 1.75));
    renderer.domElement.style.display = 'block';
    stage.style.cssText = `position:relative;width:100%;height:100%;overflow:hidden;
      background:radial-gradient(ellipse at 50% 46%,#192934 0%,#070a0f 74%)`;
    stage.append(renderer.domElement, this.tactical.labels.domElement);
    container.append(stage);

    scene.fog = new FogExp2(new Color(0x070a0f), 0.007);
    const room = new RoomEnvironment();
    const pmrem = new PMREMGenerator(renderer);
    this.environment = pmrem.fromScene(room, 0.04);
    room.dispose();
    pmrem.dispose();
    scene.environment = this.environment.texture;
    scene.environmentIntensity = 0.52;
    key.position.set(-5, 11, 4);
    key.castShadow = true;
    key.shadow.mapSize.set(1536, 1536);
    key.shadow.radius = 3;
    key.shadow.normalBias = 0.012;
    Object.assign(key.shadow.camera, { left: -9, right: 9, top: 9, bottom: -9, near: 0.2, far: 32 });
    key.shadow.camera.updateProjectionMatrix();
    const rim = new DirectionalLight(0x78c8ff, 1.65);
    rim.position.set(3, 4, -7);
    scene.add(key, rim, this.screen.root, this.sandbox.root, this.tactical.root);
    this.setVideoElement(video);

    const hdr = renderer.extensions.has('EXT_color_buffer_float');
    this.composer = new EffectComposer(renderer, {
      frameBufferType: hdr ? HalfFloatType : undefined,
      multisampling: Math.min(4, renderer.capabilities.maxSamples),
    });
    const bloom = new BloomEffect({ intensity: 0.58, luminanceThreshold: hdr ? 1 : 0.85,
      luminanceSmoothing: 0.18, mipmapBlur: true, radius: 0.6 });
    this.composer.addPass(new RenderPass(scene, this.rig.camera));
    this.composer.addPass(new EffectPass(this.rig.camera, bloom,
      new ToneMappingEffect({ mode: ToneMappingMode.LINEAR })));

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
      this.tactical.update(time, this.sandbox.mapTransform);
      this.composer.render(dt);
      this.tactical.renderLabels(this.rig.camera);
    });
  }

  setVideoElement(video: HTMLVideoElement | null) { this.screen.setVideoElement(video); }
  setMap(id: string) { return this.sandbox.setMap(id); }
  setCameraPreset(preset: CameraPreset) { this.rig.setCameraPreset(preset); }
  resetCamera() { this.rig.resetCamera(); }
  setRoofCut(enabled: boolean, z: number) { this.sandbox.setRoofCut(enabled, z); }
  setTacticalVisibility(opts: { showLabels: boolean; showSightlines: boolean }) {
    this.tactical.setVisibility(opts.showLabels, opts.showSightlines);
  }
  pushFrame(frame: SandboxFrame | null) { this.tactical.pushFrame(frame); }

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
