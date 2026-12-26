import {
  Color, DataTexture, DirectionalLight, EquirectangularReflectionMapping, FogExp2,
  HemisphereLight, Layers, MathUtils, MeshBasicNodeMaterial, NoToneMapping, PCFShadowMap, RenderPipeline, RGBAFormat,
  Scene, SRGBColorSpace, WebGPURenderer,
} from 'three/webgpu';
import { mix, pass, positionLocal, reference, rtt, smoothstep } from 'three/tsl';
import { fxaa } from 'three/addons/tsl/display/FXAANode.js';
import { createPlinth } from './tabletop';
import { MAP_WIDTH, sourceDirection } from './coords';
import type { FrameTimeline } from '../cstv/FrameTimeline';
import type { RadarSurface } from '../cstv/radar';
import type { CameraPreset, MapLighting, MapLoadProgress, RenderQuality, SandboxFrame, WeaponView } from '../types/sandbox';
import { DEFAULT_QUALITY, TRANSLUCENT_LAYER, configureShadow, renderResolution, sceneSamples } from './quality';
import { roofView, type RoofMode } from './roofMode';
import { CameraRig } from './CameraRig';
import { PlayerPov } from './playerPov';
import { ViewModel } from './viewmodel/ViewModel';
import type { RigSelection } from './viewmodel/RigSelection';
import { contactVisibility } from './contactVisibility';
import { DirectorTracker, type DirectorShot } from './DirectorTracker';
import { WebXRBridge } from './WebXRBridge';
import { CurvedStreamScreen } from './CurvedStreamScreen';
import { MapSandbox } from './MapSandbox';
import { TacticalOverlay } from './TacticalOverlay';
import { TEAM_LAYER } from './Operator';
import { disposeTree } from './resources';
import { ALL_HEIGHTS, FloorTracker, floorRange, sliceFrame, type FloorMode, type MapFloor } from './floors';
import { createCS2VPost, type VPostController } from './shaders/vpost';

interface ArenaSceneEvents {
  onFrame(now: number): void;
  onManualCamera(): void;
  onPlayerPick(id: string): void;
  onXRChange(supported: boolean, presenting: boolean): void;
  onMapLoadProgress(progress: MapLoadProgress | null): void;
  onFloors(floors: MapFloor[]): void;
  onRadar(surface?: RadarSurface): void;
  onActiveFloor(index: number | null): void;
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
  private readonly viewModel: ViewModel;
  private weaponView: WeaponView = 'player';
  private readonly weaponPass: ReturnType<typeof pass>;
  private readonly actorMask = new MeshBasicNodeMaterial();
  private readonly filtered = new Map<VPostController['outputNode'], ReturnType<typeof fxaa>>();
  private readonly plinth = createPlinth();
  private readonly vpost: VPostController;
  private readonly mobile = window.matchMedia('(pointer: coarse)').matches;
  private quality: RenderQuality = DEFAULT_QUALITY;
  private lighting?: MapLighting;
  private colorLut?: MapSandbox['colorLut'];
  private readonly fallbackEnv: DataTexture;
  private lastEnv: typeof this.scene.environment = null;
  private readonly rig: CameraRig;
  private readonly xr: WebXRBridge;
  private readonly director = new DirectorTracker();
  private directing = false;
  private pov?: PlayerPov;
  private frame: SandboxFrame | null = null;
  private timeline?: FrameTimeline;
  private shot?: DirectorShot;
  private floors: MapFloor[] = [];
  private floorMode: FloorMode = 'auto';
  private roofMode: RoofMode = 'auto';
  private revealLower = false;
  private focusCut = false;
  private activeFloor: number | null = null;
  private range = ALL_HEIGHTS;
  private readonly floorTracker = new FloorTracker();
  private readonly screen = new CurvedStreamScreen();
  private readonly sandbox: MapSandbox;
  private readonly tactical: TacticalOverlay;
  private readonly stage = document.createElement('div');
  private readonly observer: ResizeObserver;
  private readonly controlsObserver: MutationObserver;
  private lastTime = performance.now() / 1000;
  private ready = false;
  private disposed = false;

  constructor(container: HTMLElement, video: HTMLVideoElement, private readonly events: ArenaSceneEvents,
    rigs: RigSelection) {
    this.tactical = new TacticalOverlay(this.key, rigs);
    this.viewModel = new ViewModel(rigs);
    this.sandbox = new MapSandbox(this.mobile ? 8 : 16, events.onMapLoadProgress, () => {
      if (!this.disposed) this.key.shadow.needsUpdate = true;
    }, floors => {
      this.floors = floors;
      events.onFloors(floors);
      this.tactical.setFloors(floors);
      this.director.reset();
      if (this.directing && this.frame) this.shot = this.director.track(this.frame, floors);
      this.applyFrame();
    }, events.onRadar);
    const { renderer, scene, key, stage } = this;
    // Low quality skips the environment texture. Keep its horizon lit by
    // the map's own sky color while retaining a clear backdrop in the studio.
    const sky = this.sandbox.effects.uSkyColor;
    const horizon = mix(sky.mul(0.6).add(0.45), sky.mul(0.55), smoothstep(0, 0.7, positionLocal.normalize().y));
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
    const canvas = renderer.domElement;
    let tap: PointerEvent | null = null;
    canvas.onpointerdown = event => {
      tap = event.isPrimary && event.button === 0 && !document.pointerLockElement ? event : null;
    };
    canvas.onpointerup = event => {
      const start = tap;
      tap = null;
      if (!start || !this.sandbox.mapReady || event.pointerId !== start.pointerId ||
          Math.hypot(event.clientX - start.clientX, event.clientY - start.clientY) > 5) return;
      const rect = canvas.getBoundingClientRect();
      const id = this.tactical.pickPlayer(event.clientX - rect.left, event.clientY - rect.top);
      if (id) events.onPlayerPick(id);
    };
    stage.style.cssText = 'position:relative;width:100%;height:100%;overflow:hidden';
    stage.append(renderer.domElement, this.tactical.labels);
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
    this.weaponPass = pass(this.viewModel.scene, this.viewModel.camera, { samples: 0 });
    this.vpost = createCS2VPost(
      scenePass.getTextureNode('output'),
      actorPass.getTextureNode('output'),
      contactVisibility(scenePass.getTextureNode('depth'), this.rig.camera, this.sandbox.effects.uWaterScale),
      this.weaponPass.getTextureNode('output'),
    );
    this.syncPost();

    // The dock wraps on phones and gains a row when a demo starts. Measure
    // persistent controls only, so opening a temporary menu never moves play.
    const main = container.closest('main')!;
    const surface = main.parentElement!;
    const header = surface.querySelector(':scope > header')!;
    const dock = surface.querySelector(':scope > footer')!;
    const layout = () => {
      const { clientWidth: width, clientHeight: height } = stage;
      if (!width || !height) return;
      const gap = 8;
      const bounds = stage.getBoundingClientRect();
      let top = Math.max(0, header.getBoundingClientRect().bottom - bounds.top) + gap;
      let bottom = (dock.clientHeight ? Math.max(0, bounds.bottom - dock.getBoundingClientRect().top) : 0) + gap;
      // The playback rows wrap independently of the arena and video widths.
      surface.style.setProperty('--bottom', (dock.clientHeight ? bottom : 0) + 'px');
      main.style.setProperty('--tools-top', top + 'px');
      main.style.setProperty('--tools-bottom', bottom + 'px');
      const tools = main.querySelector<HTMLElement>('.analysis-tools');
      if (tools) top += tools.offsetHeight + gap;
      const picker = surface.querySelector<HTMLElement>('.watch3d-floors');
      let right = 0;
      if (picker) {
        picker.style.setProperty('--watch3d-floor-top', (bounds.top + top) + 'px');
        const box = picker.getBoundingClientRect();
        if (box.left > width / 2) {
          right = Math.max(right, bounds.right - box.left + gap);
          picker.style.setProperty('--watch3d-floor-center', (bounds.top + (top + height - bottom) / 2) + 'px');
        } else top = Math.max(top, box.bottom - bounds.top + gap);
      }
      main.style.setProperty('--cut-top', top + 'px');
      const cut = main.querySelector<HTMLElement>('.cut-region');
      if (cut?.offsetWidth) {
        if (cut.offsetWidth > cut.offsetHeight && cut.offsetWidth > 100) bottom += cut.offsetHeight + gap;
        else right = Math.max(right, bounds.right - cut.getBoundingClientRect().left + gap);
      }
      this.rig.resize({ width, height, top, bottom, right });
      this.tactical.resize(width, height, top, bottom, right);
    };
    const resize = () => {
      const { clientWidth: width, clientHeight: height } = stage;
      if (!width || !height) return;
      if (!renderer.xr.isPresenting) this.sizeRenderer();
      layout();
    };
    resize();
    this.observer = new ResizeObserver(entries => {
      if (entries.some(entry => entry.target === stage)) resize();
      else layout();
    });
    this.observer.observe(stage);
    this.observer.observe(header);
    this.observer.observe(dock);
    // FloorPicker mounts on map and preset changes. Observe its siblings
    // only, excluding the per-frame actor label and score text updates.
    let toolbar: Element | null = null;
    this.controlsObserver = new MutationObserver(() => {
      const next = main.querySelector('.analysis-tools');
      if (next !== toolbar) {
        if (toolbar) this.observer.unobserve(toolbar);
        if (next) this.observer.observe(next);
        toolbar = next;
      }
      layout();
    });
    this.controlsObserver.observe(surface, { childList: true });
    this.controlsObserver.observe(main, { childList: true });

    this.xr = new WebXRBridge(renderer.xr, (supported, presenting) => {
      this.tactical.labels.style.visibility = presenting ? 'hidden' : '';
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
          this.rig.setMapTransform(this.sandbox.mapTransform,
            typeof this.floorMode === 'number' ? this.sandbox.floorClip : undefined,
            this.sandbox.roofCut ? this.sandbox.cutBounds : undefined);
          if (this.directing) this.rig.direct(this.shot, this.sandbox.mapTransform);
          this.rig.update(dt);
        }
        this.sandbox.setCameraPosition(immersive ? this.xr.camera.position : this.rig.camera.position,
          !immersive && this.focusCut && this.rig.focusDistance < MAP_WIDTH * 0.8 ? this.shot?.position : undefined);
        // The reflective stand and video wall would shine through the
        // cutaway and occupy much of the screen in a top-down view.
        const top = !immersive && this.rig.isOverhead;
        const studio = immersive || !this.rig.isLookingDown;
        this.screen.root.visible = immersive || (studio && surface.dataset.view === 'studio');
        this.plinth.visible = studio && this.range.maxZ === Infinity;
        this.sandbox.setBaseVisible(!this.pov && !top && !this.sandbox.roofCut && this.range.maxZ === Infinity);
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
        scene.background = this.pov ? fx.sky : null;
        scene.backgroundNode = this.pov && !fx.sky ? horizon : null;
        if (this.screen.root.visible) this.screen.update(time);
        if (this.lighting !== this.sandbox.lighting) this.setLighting(this.sandbox.lighting);
        const lut = this.lighting ? this.sandbox.colorLut : undefined;
        if (this.colorLut !== lut) {
          this.colorLut = lut;
          this.vpost.setColorLut(lut);
        }
        this.tactical.update(time, this.sandbox.mapTransform, key, this.fill,
          !immersive && (top || this.rig.focusDistance >= MAP_WIDTH * 0.4), immersive);
        this.tactical.root.visible &&= this.sandbox.mapReady;
        if (this.tactical.labels.hidden === this.sandbox.mapReady) this.tactical.labels.hidden = !this.sandbox.mapReady;
        this.sandbox.streamSurfaces(now, this.rig.camera, renderer.domElement.height,
          immersive ? Infinity : this.rig.focusDistance, this.mobile);
        this.sandbox.setWideView(!immersive && 'isWebGPUBackend' in renderer.backend &&
          this.rig.focusDistance >= MAP_WIDTH * 0.8, this.tactical.lightCount);
        if (immersive) {
          renderer.render(scene, this.xr.camera);
          return;
        }
        if (this.pov && this.frame) {
          const viewer = this.frame.players.find(p => p.id === this.pov?.id && p.alive);
          if (viewer) this.viewModel.lightFromMap(this.rig.camera, key, scene, this.lighting, viewer, this.sandbox.probes);
          const armed = this.weaponView !== 'hidden' && !!viewer && this.sandbox.mapReady &&
            this.viewModel.update(this.rig.camera.aspect, this.frame, viewer, this.weaponView, this.timeline);
          if (this.vpost.setActorsVisible(false, armed)) this.syncPost();
        }
        this.post.render();
        this.tactical.renderLabels(this.rig.camera, top || this.rig.focusDistance >= MAP_WIDTH * 0.8);
      });
    }).catch((err) => {
      if (!this.disposed) console.error('WebGPURenderer init failed', err);
    });
  }

  private setLighting(light?: MapLighting) {
    this.lighting = light;
    // The sky capture also feeds IBL. Brighten only the visible background
    // on high-irradiance maps, leaving reflection brightness independent.
    this.scene.backgroundIntensity = light
      ? MathUtils.clamp(light.skyColor[1] / Math.max(.1, light.exposure), 1, 1.65) : 1;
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

  private sizeRenderer() {
    const width = Math.max(this.stage.clientWidth, 64);
    const height = Math.max(this.stage.clientHeight, 64);
    const ratio = renderResolution(this.quality, width, height, window.devicePixelRatio, this.mobile);
    this.renderer.setDrawingBufferSize(width, height, ratio);
  }

  setQuality(quality: RenderQuality) {
    this.quality = quality;
    this.vpost.setQuality(quality);
    if (!this.ready || this.renderer.xr.isPresenting) return;
    this.actorPass.setResolutionScale(quality === 'medium' ? 0.5 : 1);
    this.sizeRenderer();
    configureShadow(this.key.shadow, quality, this.mobile);
    this.sandbox.setQuality(quality);
    this.setLighting(this.sandbox.lighting);
  }

  setMap(id: string) {
    this.floors = [];
    this.floorMode = 'auto';
    this.syncRoof();
    this.floorTracker.reset();
    this.tactical.setFloors([]);
    this.applyFrame();
    return this.sandbox.setMap(id);
  }

  setFloorMode(mode: FloorMode) {
    this.floorMode = mode;
    this.syncRoof();
    this.floorTracker.reset();
    this.applyFrame();
  }

  setDirectorMode(enabled: boolean) {
    if (enabled) this.setPov(null);
    if (enabled === this.directing) return;
    this.directing = enabled;
    this.syncRoof();
    this.director.reset();
    this.shot = enabled && this.frame ? this.director.track(this.frame, this.floors) : undefined;
    this.rig.setDirectorMode(enabled);
    this.floorTracker.reset();
    this.applyFrame();
  }

  setPov(id: string | null) {
    if (id === (this.pov?.id ?? null)) return;
    if (id) this.setDirectorMode(false);
    this.pov = id ? new PlayerPov(id) : undefined;
    this.syncRoof();
    this.floorTracker.reset();
    this.applyFrame();
  }

  setCameraPreset(preset: CameraPreset) {
    this.setPov(null);
    this.setDirectorMode(false);
    this.rig.setCameraPreset(preset);
  }

  resetCamera() {
    this.setPov(null);
    this.setDirectorMode(false);
    this.rig.resetCamera();
  }

  setRoofCut(mode: RoofMode, revealLower: boolean) {
    this.roofMode = mode;
    this.revealLower = revealLower;
    this.syncRoof();
  }

  setCutHeight(meters: number) {
    this.sandbox.setCutHeight(meters);
    this.key.shadow.needsUpdate = true;
  }

  setAnalysis(playerId: string | null, trails: boolean, utility: boolean) {
    this.tactical.setAnalysis(playerId, trails, utility);
  }

  setTimeline(timeline: FrameTimeline) {
    this.timeline = timeline;
  }

  // Only the game and tactical paths are exported. Capture immediately after
  // drawing, before the compositor releases the GPU canvas's current texture.
  snapshot() {
    if (!this.ready || !this.sandbox.mapReady || this.disposed || this.renderer.xr.isPresenting) return null;
    const source = this.renderer.domElement;
    const image = document.createElement('canvas');
    const { width, height } = source;
    image.width = width;
    image.height = height;
    const ctx = image.getContext('2d')!;
    ctx.fillStyle = '#0e1117';
    ctx.fillRect(0, 0, width, height);
    const visible = this.screen.root.visible;
    this.screen.root.visible = false;
    try {
      this.post.render();
      ctx.drawImage(source, 0, 0);
    } finally {
      this.screen.root.visible = visible;
    }
    this.tactical.drawAnalysisTo(ctx, width, height);
    return image;
  }

  private syncRoof() {
    const view = this.pov ? roofView('closed', 'auto', false, false)
      : roofView(this.roofMode, this.floorMode, this.directing, this.revealLower);
    this.focusCut = view.focus;
    this.sandbox.setRoofCut(view.cut, view.underpass);
    this.key.shadow.needsUpdate = true;
  }

  setTacticalVisibility(opts: { showLabels: boolean; showSightlines: boolean; weaponView: WeaponView }) {
    this.weaponView = opts.weaponView;
    this.tactical.setVisibility(opts.showLabels, opts.showSightlines);
  }

  pushFrame(frame: SandboxFrame | null) {
    this.frame = frame;
    if (!frame) {
      this.director.reset();
      this.floorTracker.reset();
    }
    this.shot = this.directing && frame ? this.director.track(frame, this.floors) : undefined;
    this.applyFrame();
  }

  private syncPost() {
    // Refraction copies the opaque depth buffer. WebGPU cannot copy a
    // multisampled depth texture into a single-sample viewport texture.
    const samples = sceneSamples(this.quality, this.sandbox.effects.hasWater, this.mobile);
    for (const { renderTarget, options } of [this.scenePass, this.weaponPass]) {
      if (options.samples !== samples) {
        renderTarget.dispose();
        renderTarget.samples = options.samples = samples;
      }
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

  private applyFrame() {
    const { frame, floors, floorMode, shot } = this;
    let index: number | null = null;
    if (!this.pov && floors.length > 1) {
      if (typeof floorMode === 'number') index = floorMode;
      else if (floorMode === 'auto' && this.directing && frame) {
        const target = frame.observer?.mode === 4 ? undefined : frame.observer?.targetPlayerId;
        const observed = target ? frame.players.find(p => p.id === target && p.alive) : undefined;
        const focus = observed ?? shot ?? (frame.bomb?.state === 'planted'
          ? { id: 'bomb', position: frame.bomb.position } : undefined);
        index = this.floorTracker.track(floors, frame, focus);
      }
    }
    if (this.activeFloor !== index) {
      this.activeFloor = index;
      this.range = floorRange(floors, index);
      this.sandbox.setFloor(this.range);
      this.tactical.setFloors(index === null ? floors : []);
      this.key.shadow.needsUpdate = true;
      this.events.onActiveFloor(index);
    }
    const slice = frame && sliceFrame(frame, this.range);
    this.rig.setPov(this.pov?.sample(frame, this.timeline));
    this.tactical.pushFrame(slice, this.timeline, this.range, this.pov?.id);
    this.sandbox.effects.pushFrame(slice);
    const viewer = this.pov && slice?.players.find(p => p.id === this.pov?.id && p.alive);
    this.vpost.setFlash(viewer?.flashDuration ?? 0);
    if ((!this.pov || !frame) && this.vpost.setActorsVisible(!!slice?.players.some(p => p.alive))) this.syncPost();
  }

  dispose() {
    if (this.disposed) return;
    this.disposed = true;
    this.renderer.setAnimationLoop(null);
    this.xr.dispose();
    this.observer.disconnect();
    this.controlsObserver.disconnect();
    this.rig.dispose();
    this.screen.dispose();
    this.sandbox.dispose();
    this.viewModel.dispose();
    this.tactical.dispose();
    disposeTree(this.plinth);
    for (const filter of this.filtered.values()) {
      filter.textureNode.dispose();
      filter.dispose();
    }
    this.actorMask.dispose();
    this.actorPass.dispose();
    this.weaponPass.dispose();
    this.scenePass.dispose();
    this.vpost.dispose();
    this.post.dispose();
    this.fallbackEnv.dispose();
    this.scene.clear();
    if (this.ready) this.renderer.dispose();
    this.stage.remove();
  }
}
