import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import {
  AdditiveBlending, Box3, CustomBlending, DoubleSide, DstColorFactor, FrontSide, HalfFloatType, LinearFilter,
  LinearMipmapLinearFilter, NoColorSpace, OneFactor, RedFormat, RepeatWrapping, RGB_S3TC_DXT1_Format, ShaderLib,
  SRGBColorSpace, SrcColorFactor, Vector3, ZeroFactor,
  type Color, type CompressedTexture, type DataTexture, type InstancedMesh, type Material, type Mesh, MeshBasicMaterial, type Object3D, type SkinnedMesh, type TorusGeometry,
  type PerspectiveCamera, type Scene, type Texture, type Vector4, type WebGLProgramParametersWithUniforms, type WebGLRenderer, type WebGLRenderTarget,
} from 'three';
import type * as Three from 'three';

import { replayMotion } from '../../test/fixtures/matchAnalysis';
import { fixedSmoke } from '../../test/fixtures/smokeField';
import type { MapAlphaMode, MapScene, MapWater } from '../../data/mapSceneBinary';
import { readPlayerKit, readSkinnedModel } from '../../data/playerAssetBinary';
import { mockAgentModel, mockPlayerKit, mockWeaponModel } from '../../dev/mockPlayerAssets';
import type { CameraSample, ReplayFrameRecord, ReplayPlayerRecord } from '../../shared/desktop/dto';
import { CombatEffectsRenderer } from './combatEffects';
import { roofClearance } from './mapRoof';
import { PlayerFigures, type PlayerModels } from './playerFigures';
import { Scene3DRenderer } from './Scene3DRenderer';
import { PovScreenOverlayPass } from './povOptics';
import { verticalFov } from './sceneMath';
import { SourceExposure } from './sourceExposure';
import type { Scene3DState } from './types';
import { WorldDynamicsRenderer } from './worldDynamics';

// Keep the real scene graph, camera projection and OrbitControls. Only the GPU
// boundary is replaced; the browser acceptance separately exercises WebGL.
const gpu = vi.hoisted(() => ({ render: vi.fn(), viewport: vi.fn(), size: vi.fn(), dispose: vi.fn(), lose: vi.fn(), clearColor: vi.fn(),
  clear: vi.fn(), clearDepth: vi.fn(), copyDepth: vi.fn(), copyColor: vi.fn(),
  renderTarget: vi.fn<(target: WebGLRenderTarget | null) => void>(), unsupported: new Set<string>(),
  compile: vi.fn<(scene: Object3D, camera: PerspectiveCamera) => Promise<unknown>>(), opaqueSort: vi.fn(),
  linked: vi.fn<(program: unknown) => boolean>() }));
vi.mock('three', async (original) => ({
  ...await original<typeof Three>(),
  WebGLRenderer: class {
    xr = { enabled: false };
    debug = { checkShaderErrors: true };
    info = { programs: [] as unknown[] };
    getContext() {
      return { getInternalformatParameter: () => new Int32Array(), getParameter: () => 256, LINK_STATUS: 0x8b82,
        getProgramParameter: (program: unknown) => gpu.linked(program), getProgramInfoLog: () => 'link failed',
        getAttachedShaders: () => [], getShaderInfoLog: () => '' };
    }
    compileAsync = gpu.compile;
    setOpaqueSort = gpu.opaqueSort;
    getRenderTarget() { return gpu.renderTarget.mock.lastCall?.[0] ?? null; }
    getContextAttributes() { return { antialias: true }; }
    getActiveCubeFace() { return 0; }
    getActiveMipmapLevel() { return 0; }
    initRenderTarget() {}
    setPixelRatio() {}
    extensions = { has: (name: string) => name !== 'EXT_float_blend' && !gpu.unsupported.has(name) };
    setSize = gpu.size;
    setRenderTarget = gpu.renderTarget;
    setViewport = gpu.viewport;
    setScissor() {}
    setScissorTest() {}
    // The renderer reuses its colour objects, so keep what each call meant.
    setClearColor = (color: Color) => gpu.clearColor(color.getHexString());
    clear = gpu.clear;
    clearDepth = gpu.clearDepth;
    copyTextureToTexture(source: Texture, target: Texture) {
      if ('isDepthTexture' in source) gpu.copyDepth(source, target);
      else gpu.copyColor(source, target);
    }
    render(scene: Scene, camera: PerspectiveCamera) {
      gpu.render(scene, camera);
      // Simulate the depth callback at the boundary between the two draw lists.
      const capture = scene.getObjectByName('Opaque scene capture') as Mesh | undefined;
      if (capture !== undefined) capture.onBeforeRender(this as unknown as WebGLRenderer, scene, camera,
        capture.geometry, capture.material as MeshBasicMaterial, null!);
    }
    dispose = gpu.dispose;
    forceContextLoss = gpu.lose;
  },
}));

const frames: ReplayFrameRecord[] = [{ tick: 100, players: [{
  id: 'target', name: 'Target', team: 'A', position: [0, 0, 0], yaw: 0, pitch: 0,
  health: 100, armor: 100, alive: true, weapon: '', input: null, side: null, character: null, duck: 0, weapon_item: null, weapon_paint: null,
}], projectiles: [], bomb: null }];
const pose: CameraSample = { tick: 100, timeSeconds: 0, position: { x: -32, y: 0, z: 64 }, quaternion: [0, 0, 0, 1], fov: 90 };
const state: Scene3DState = { frames, heDetonations: [], bulletTraces: [], tick: 100, readTick: null, tickRate: 64, selectedPlayerId: 'target',
  mode: 'camera', cameraSamples: [pose], cameraAspectRatio: 16 / 9, cameraDiagnostics: null,
  showPlayers: true, showUtilities: true, showBomb: true, cutaway: false };
const controllers: Scene3DRenderer[] = [];
const callbacks = new Map<number, FrameRequestCallback>();
let nextFrame = 0;
let resize: (entries: unknown[]) => void;

beforeEach(() => {
  vi.clearAllMocks();
  gpu.render.mockReset();
  gpu.compile.mockImplementation(() => Promise.resolve());
  gpu.unsupported.clear();
  gpu.unsupported.add('EXT_color_buffer_float');
  callbacks.clear();
  nextFrame = 0;
  vi.stubGlobal('matchMedia', () => ({ matches: false, addEventListener() {}, removeEventListener() {} }));
  vi.stubGlobal('requestAnimationFrame', (callback: FrameRequestCallback) => { callbacks.set(++nextFrame, callback); return nextFrame; });
  vi.stubGlobal('cancelAnimationFrame', (id: number) => callbacks.delete(id));
  vi.stubGlobal('ResizeObserver', class {
    constructor(private callback: (entries: unknown[]) => void) { resize = callback; }
    observe() { this.callback([{ contentRect: { width: 800, height: 600 } }]); }
    disconnect() {}
  });
  vi.stubGlobal('IntersectionObserver', class {
    constructor(private callback: (entries: unknown[]) => void) {}
    observe() { this.callback([{ isIntersecting: true }]); }
    disconnect() {}
  });
});
afterEach(() => {
  controllers.splice(0).forEach((controller) => controller.dispose());
  document.body.replaceChildren();
  vi.unstubAllGlobals();
});

function create(presented = vi.fn(), select = vi.fn(), contextLost = vi.fn()) {
  const canvas = document.createElement('canvas');
  for (const name of ['on-media', 'accent', 'team-b', 'neutral-400', 'warn', 'accent-400', 'fail-text', 'fail', 'ok']) {
    canvas.style.setProperty(`--color-${name}`, '#808080');
  }
  canvas.style.setProperty('--color-media', '#000000');
  canvas.style.setProperty('--color-map-sky', '#ffffff');
  document.body.append(canvas);
  const controller = new Scene3DRenderer(canvas, select, contextLost, presented);
  controllers.push(controller);
  controller.setState(state);
  return controller;
}

/** compileAsync resolves on a later task, as the parallel link does. */
const linked = () => new Promise<void>((resolve) => { setTimeout(resolve, 0); });

function frame() {
  const [id, callback] = callbacks.entries().next().value!;
  callbacks.delete(id);
  callback(id * 16);
}

it('hides the observed player when a generated view becomes POV at the same paused tick', () => {
  const controller = create();
  frame();
  const scene = gpu.render.mock.lastCall![0] as Scene;
  let body: Object3D | undefined;
  scene.traverse((object) => { if (object.userData['playerId'] === 'target') body = object; });
  expect(body?.parent?.visible).toBe(true);
  controller.setState({ ...state, cameraSamples: null });
  frame();
  expect(body?.parent?.visible).toBe(false);
});

it('changes the real projection and restores a full viewport outside camera mode', () => {
  const controller = create();
  frame();
  const camera = gpu.render.mock.lastCall![1] as PerspectiveCamera;
  expect(camera.aspect).toBeCloseTo(16 / 9);
  expect(gpu.viewport).toHaveBeenLastCalledWith(0, 75, 800, 450);
  controller.setState({ ...state, mode: 'free' });
  frame();
  expect(camera.aspect).toBeCloseTo(4 / 3);
  expect(gpu.viewport).toHaveBeenLastCalledWith(0, 0, 800, 600);
});

it('evaluates scope transitions from fractional replay ticks after forward and reverse seeks', () => {
  const controller = create();
  const player = { ...frames[0]!.players[0]!, weapon_item: 9 };
  const zoomFrames = [0, 1, 0].map((zoom, index) => ({ ...frames[0]!, tick: 100 + index * 2,
    players: [{ ...player, motion: replayMotion({ zoom_level: zoom, scoped: zoom > 0, fov_override: zoom === 1 ? 40 : null }) }] }));
  const at = (tick: number) => {
    controller.setState({ ...state, frames: zoomFrames, cameraSamples: null, tick });
    frame();
    return controller['camera'].fov;
  };
  expect(at(102)).toBeCloseTo(verticalFov(90));
  expect(at(103.6)).toBeCloseTo(verticalFov(65));
  expect(at(105.6)).toBeCloseTo(verticalFov(65));
  expect(controller['povOverlay']?.scopeTransition).toMatchObject({ fromLevel: 1, toLevel: 0 });
  expect(at(108)).toBeCloseTo(verticalFov(90));
  expect(at(103.6)).toBeCloseTo(verticalFov(65));
});

it('coalesces owner time changes before drawing and reports readiness only after submission', () => {
  let tick = 100;
  const presented = vi.fn();
  const controller = create(presented);
  controller.setState({ ...state, readTick: () => tick });
  tick = 110;
  tick = 120;
  expect(presented).not.toHaveBeenCalled();
  frame();
  expect(presented).toHaveBeenCalledExactlyOnceWith(120);
  expect(gpu.render).toHaveBeenCalledTimes(1);
  frame();
  expect(gpu.render).toHaveBeenCalledTimes(1);
});

it('holds the last framebuffer across geometry and size changes until it can redraw', () => {
  const controller = create();
  frame();
  expect(gpu.size).toHaveBeenCalledTimes(1);
  controller.setPresentationHeld(true);
  controller.setMap(null);
  resize([{ contentRect: { width: 1200, height: 600 } }]);
  frame();
  expect(gpu.render).toHaveBeenCalledTimes(1);
  expect(gpu.size).toHaveBeenCalledTimes(1);
  controller.setPresentationHeld(false);
  expect(gpu.size).toHaveBeenCalledTimes(1);
  frame();
  expect(gpu.size).toHaveBeenLastCalledWith(1200, 600, false);
  expect(gpu.render).toHaveBeenCalledTimes(2);
});

it('marks a recorded C4, and keeps the locator ring out of the camera shot', () => {
  const controller = create();
  const planted = [{ ...frames[0]!, bomb: { position: [40, 50, 6] as [number, number, number], state: 'planted', carrier_id: null } }];
  const bombParts = () => (gpu.render.mock.lastCall![0] as Scene).children
    .filter((object) => object.position.x === 40 && object.position.z === -50)
    .map((object) => object.visible);
  controller.setState({ ...state, frames: planted });
  frame();
  expect(bombParts()).toEqual([true, false]);
  controller.setState({ ...state, frames: planted, mode: 'free' });
  frame();
  expect(bombParts()).toEqual([true, true]);
  controller.setState({ ...state, frames: planted, mode: 'free', showBomb: false });
  frame();
  expect(bombParts()).toEqual([false, false]);
  for (const phase of ['defused', 'exploded']) {
    controller.setState({ ...state, frames: [{ ...planted[0]!, bomb: { ...planted[0]!.bomb, state: phase } }] });
    frame();
    expect(bombParts()).toEqual([false, false]);
  }
});

const level = (width: number, bytes: number) => ({ width, height: width, data: new Uint8Array(bytes) });
const surface = (alpha: MapAlphaMode, extra = {}) => ({ texture: 0, tintMask: null, alpha, alphaCutoff: alpha === 'cutout' ? 0.5 : 0,
  opacity: 0.5, twoSided: false, uvScale: [2, 4] as const, uvOffset: [0.25, 0.5] as const,
  unlit: alpha === 'additive' || alpha === 'multiply' || alpha === 'mod2x', scroll: [0, 0] as const,
  animation: null, blend: null, water: null, surfaceLayers: [], ...extra });
const batch = (index: number, overlay = false, tints: Uint8Array | null = null, light: Uint8Array | null = new Uint8Array(12)) => ({
  material: index, overlay, order: overlay ? index : 0,
  uvOrigin: [1, 2] as const, uvStep: [0.1, 0.2] as const, positions: new Uint16Array([0, 0, 0, 100, 0, 0, 0, 200, 10]),
  uvs: new Uint16Array(6), uvs2: null, tints, paint: null, colors: null, lightmapUvs: null, light,
  indices: new Uint16Array([0, 1, 2]), sections: [] });

/** One triangle per alpha mode: the modes that act on lit pixels are unlit, the rest lit by vertex. */
function mapScene(): MapScene {
  return {
    origin: [-50, -100, -10], step: [2, 2, 0.5],
    textures: [
      { encoding: 'bc1', mips: [level(16, 128), level(8, 32), level(4, 8)] },
      { encoding: 'r8', mips: [level(2, 4)] },
    ],
    materials: [surface('opaque', { tintMask: 1 }), surface('cutout', { twoSided: true }), surface('blend'),
      surface('additive'), surface('multiply'), surface('mod2x', { texture: 0 })],
    batches: [batch(0, false, new Uint8Array(12)), batch(1), batch(2, true), batch(3, true, null, null), batch(4, false, null, null),
      batch(5, false, null, null)],
    lighting: { sunDirection: [0, 0.6, 0.8], sunColor: [3, 2, 1], lightmap: null, bloom: null, colorCorrection: null,
      exposure: { enabled: false, min: 1, max: 1, speedUp: 1, speedDown: 2, biasScale: 1, compensation: 1 },
      tonemap: { scale: 2, shoulder: 0.15, linearStrength: 0.5, linearAngle: 0.1, toeStrength: 0.2, toeNum: 0.02, toeDen: 0.3, white: 4 } },
    sky: null, backdrop: null, actorLighting: null, hasLightProbes: false,
  };
}

it('shares the active map lights with player materials and clears the binding on map unload', async () => {
  const controller = create();
  const lighting = controller['figures'].uniforms;
  controller.setMap({ ...mapScene(), bakedLocalLights: [{
    kind: 'Omni', position: [0, 0, 64], direction: [1, 0, 0], right: [0, 1, 0], up: [0, 0, 1],
    color: [1, 1, 1], lumens: null, range: 128, falloff: [0, 0, 0], bakedShadowIndex: null,
    shapeSize: { width: 0, height: 0, inverseNear: 0, shear: [0, 0], softX: 0, softY: 0, skirt: 0,
      skirtNear: 0, roundness: 0, innerAngle: 0, outerAngle: 180, angleSegmentHalfLength: 0 },
    minRoughness: 0.04, renderDiffuse: true, renderSpecular: true, illumination: null, cookie: null,
  }] });
  expect(lighting.mapLocalLightData.value).toBe(controller['map']?.bakedLocalLights?.mapLocalLightData.value);
  await linked();
  frame();
  expect(lighting.mapLocalLightCount.value).toBe(1);
  controller.setMap(null);
  expect(lighting.mapLocalLightCount.value).toBe(0);
  expect(lighting.mapLocalLightData.value).toBeNull();
});

it('rates exposure from presented ticks, snaps on a camera cut or seek, and holds paused redraws', async () => {
  gpu.unsupported.delete('EXT_color_buffer_float');
  const render = vi.spyOn(SourceExposure.prototype, 'render');
  try {
    const controller = create();
    const map = mapScene();
    controller.setMap({ ...map, lighting: { ...map.lighting, exposure: { ...map.lighting.exposure, enabled: true, min: 0.8 } } });
    await linked();
    const cameraSamples = [pose, { ...pose, tick: 103, position: { x: 300, y: 0, z: 64 } }];
    const playing = { ...state, cameraSamples, playing: true, seekRevision: 0 };
    controller.setState(playing);
    frame();
    controller.setState({ ...playing, tick: 101 });
    frame();
    controller.setState({ ...playing, tick: 102 });
    frame();
    controller.setState({ ...playing, tick: 102, seekRevision: 1 });
    frame();
    controller.setState({ ...playing, tick: 102, seekRevision: 1, playing: false, showBomb: false });
    frame();
    resize([{ contentRect: { width: 900, height: 600 } }]);
    frame();
    expect(render.mock.calls.map((call) => call[2])).toEqual([null, 1 / 64, null, null, 0, null]);
  } finally {
    render.mockRestore();
  }
});

it('finds the first opaque roof at a Source point inside its covered triangle', () => {
  const scene = mapScene();
  const roof = {
    ...batch(0),
    sections: [{ indexCount: 3, min: [0, 0, 0], max: [100, 200, 10] }] as const,
  };
  const glass = { ...batch(2), positions: new Uint16Array([0, 0, 0, 100, 0, 0, 0, 200, 0]) };
  const map = { ...scene, batches: [glass, roof] };
  // At a quarter of the triangle height, the sloped opaque surface is z = -8.75.
  expect(roofClearance(map, [0, 0, -20], 100)).toBeCloseTo(11.25);
  expect(roofClearance(map, [130, 260, -20], 100)).toBeCloseTo(100);
  expect(roofClearance(map, [0, 0, 0], 100)).toBeCloseTo(100);
});

function mapMeshes(scene: Object3D): Mesh[] {
  const meshes: Mesh[] = [];
  scene.traverse((object) => {
    // oxlint-disable-next-line typescript/no-unsafe-class-instance-assignment -- traverse yields Object3D; the three.js isMesh flag check narrows each object to a Mesh
    if ((object as Mesh).isMesh && (object as Mesh).geometry.getAttribute('position').array instanceof Uint16Array) meshes.push(object as Mesh);
  });
  return meshes;
}
const material = (mesh: Mesh) => mesh.material as MeshBasicMaterial;
const rendered = () => gpu.render.mock.lastCall![0] as Scene;
const free: Scene3DState = { ...state, mode: 'free' };

/** The material's shader and uniforms, patched as Three would patch them. */
function compile(mesh: Mesh) {
  const shader = { uniforms: {}, vertexShader: ShaderLib.basic.vertexShader, fragmentShader: ShaderLib.basic.fragmentShader } as WebGLProgramParametersWithUniforms;
  material(mesh).onBeforeCompile(shader, null as unknown as WebGLRenderer);
  return shader;
}

it('layers depth-writing and blended overlays by their order', async () => {
  const controller = create();
  const map = mapScene();
  const [blended, cutout] = [map.batches[2]!, map.batches[1]!];
  controller.setState(free);
  controller.setMap({ ...map, batches: [{ ...blended, order: 0 }, { ...cutout, overlay: true, order: 1 }] });
  await linked();
  frame();
  const [under, over] = mapMeshes(rendered());
  // One render list: an opaque one would be drawn first, whatever its order.
  expect([material(under!).transparent, material(over!).transparent]).toEqual([true, true]);
  expect(over!.renderOrder).toBeGreaterThan(under!.renderOrder);
  // It still hides what is behind it and replaces the colour, not the canvas alpha.
  const solid = material(over!);
  expect([solid.depthWrite, solid.forceSinglePass, solid.alphaTest]).toEqual([true, true, 0.5]);
  expect([solid.blending, solid.blendSrc, solid.blendDst, solid.blendSrcAlpha, solid.blendDstAlpha])
    .toEqual([CustomBlending, OneFactor, ZeroFactor, ZeroFactor, OneFactor]);

  // Within one order the list only sorts by material name: blended stays on top.
  controller.setMap({ ...map, batches: [{ ...blended, order: 0 }, { ...cutout, overlay: true, order: 0 }] });
  await linked();
  frame();
  const [soft, hard] = mapMeshes(rendered());
  expect(soft!.renderOrder).toBeGreaterThan(hard!.renderOrder);
});

it('builds textured meshes over the shared arrays with a material per alpha mode', async () => {
  const controller = create();
  const map = mapScene();
  controller.setState(free);
  controller.setMap(map);
  await linked();
  frame();
  const meshes = mapMeshes(rendered());
  expect(meshes).toHaveLength(6);
  expect(meshes[0]!.geometry.getAttribute('position').array).toBe(map.batches[0]!.positions);
  // Grid then Source Z up -> Three Y up: q = (100, 200, 10) is Source (150, 300, -5).
  expect(meshes[0]!.localToWorld(meshes[0]!.position.clone().set(100, 200, 10)).toArray().map(Math.round)).toEqual([150, -5, -300]);
  // Light is map data in the shader; the scene holds no lights.
  expect(meshes.map((mesh) => [mesh.material.constructor.name, material(mesh).transparent, material(mesh).depthWrite])).toEqual([
    ['MeshBasicMaterial', false, true], ['MeshBasicMaterial', false, true], ['MeshBasicMaterial', true, false],
    ['MeshBasicMaterial', true, false], ['MeshBasicMaterial', true, false], ['MeshBasicMaterial', true, false],
  ]);
  let lights = 0;
  rendered().traverse((object) => { if ((object as { isLight?: boolean }).isLight) lights += 1; });
  expect(lights).toBe(0);
  expect(material(meshes[0]!).side).toBe(FrontSide);
  expect(material(meshes[1]!).side).toBe(DoubleSide);
  expect(material(meshes[1]!).alphaTest).toBe(0.5);
  expect(material(meshes[1]!).opacity).toBe(1);
  expect(material(meshes[2]!).opacity).toBe(0.5);
  expect(material(meshes[3]!).blending).toBe(AdditiveBlending);
  expect([material(meshes[4]!).blending, material(meshes[4]!).blendSrc, material(meshes[4]!).blendDst]).toEqual([CustomBlending, DstColorFactor, ZeroFactor]);
  expect([material(meshes[5]!).blendSrc, material(meshes[5]!).blendDst]).toEqual([DstColorFactor, SrcColorFactor]);
  // Overlays are offset towards the camera and layered beneath other blending.
  expect(meshes.map((mesh) => [material(mesh).polygonOffset, mesh.renderOrder])).toEqual(
    [[false, 0], [false, 0], [true, -2], [true, -1], [false, 0], [false, 0]]);
  expect(material(meshes[2]!).polygonOffsetUnits).toBeLessThan(0);

  const colour = material(meshes[0]!).map as CompressedTexture;
  expect(colour.format).toBe(RGB_S3TC_DXT1_Format);
  expect(colour.mipmaps.map((mip) => mip.width)).toEqual([16, 8, 4]);
  expect([colour.colorSpace, colour.anisotropy, colour.flipY, colour.wrapS, colour.minFilter, colour.magFilter])
    .toEqual([SRGBColorSpace, 16, false, RepeatWrapping, LinearMipmapLinearFilter, LinearFilter]);
  // mod2x reads the same texture without decoding it.
  expect(material(meshes[5]!).map!.colorSpace).toBe(NoColorSpace);
  expect(material(meshes[5]!).map).not.toBe(colour);
  // An untinted batch gets the shared white attribute rather than black.
  expect(meshes[1]!.geometry.getAttribute('tint')).toBe(meshes[2]!.geometry.getAttribute('tint'));
  expect(meshes[1]!.geometry.getAttribute('tint').getX(0)).toBe(1);
  expect(meshes[0]!.geometry.getAttribute('tint').getX(0)).toBe(0);
});

it('patches the installed Three shaders for UVs, light, tint masks and modulation', async () => {
  const controller = create();
  controller.setState(free);
  controller.setMap(mapScene());
  await linked();
  frame();
  const meshes = mapMeshes(rendered());
  const lit = compile(meshes[0]!);
  expect(lit.vertexShader).toContain('vMapUv = MAP_UV * uvTransform.xy + uvTransform.zw;');
  expect(lit.vertexShader).not.toContain('#include <uv_vertex>');
  expect(lit.fragmentShader).toContain('texture2D(tintMask, uv).r');
  expect(lit.fragmentShader).toContain('mapTint(vMapUv)');
  expect(lit.uniforms['uvTransform']!.value.toArray()).toEqual([0.2, 0.8, 2.25, 8.5]);
  // Overlays are lifted past the grid's quantisation, blended ones twice as far.
  expect(lit.vertexShader).toContain('depthLift / length(mvPosition.xyz)');
  expect(lit.uniforms['depthLift']!.value).toBe(0);
  expect(compile(meshes[2]!).uniforms['depthLift']!.value).toBeCloseTo(2 * Math.hypot(2, 2, 0.5));
  expect((lit.uniforms['tintMask']!.value as DataTexture).format).toBe(RedFormat);
  // The sun is turned into world space with the map; the tonemap is the map's.
  expect(lit.uniforms['sunDirection']!.value.toArray()).toEqual([0, 0.8, -0.6]);
  expect(lit.uniforms['sunColor']!.value).toEqual([3, 2, 1]);
  expect(lit.uniforms['toneRange']!.value.y).toBe(2);
  expect(meshes.map((mesh) => material(mesh).defines)).toEqual([
    { MAP_LIGHT_VERTEX: '', MAP_SMOKE_SHADOWS: '', MAP_PLAYER_SHADOWS: '', MAP_DYNAMIC_LIGHTS: '', MAP_TINT_MASK: '', MAP_WORLD_VIEW: '' },
    { MAP_LIGHT_VERTEX: '', MAP_SMOKE_SHADOWS: '', MAP_PLAYER_SHADOWS: '', MAP_DYNAMIC_LIGHTS: '', MAP_WORLD_VIEW: '' },
    { MAP_LIGHT_VERTEX: '', MAP_DYNAMIC_LIGHTS: '', MAP_TINT_COVERAGE: '', MAP_WORLD_VIEW: '' },
    { MAP_TINT_COVERAGE: '', MAP_WORLD_VIEW: '' },
    { MAP_MODULATE: '1.0', MAP_TINT_COVERAGE: '', MAP_WORLD_VIEW: '' },
    { MAP_MODULATE: '0.5', MAP_TINT_COVERAGE: '', MAP_WORLD_VIEW: '' },
  ]);
  expect(meshes[0]!.geometry.getAttribute('mapLight').array).toBeInstanceOf(Uint8Array);
  expect(meshes[3]!.geometry.getAttribute('mapLight')).toBeUndefined();
  expect(compile(meshes[4]!).fragmentShader).toContain('mix(vec3(MAP_MODULATE), outgoingLight, diffuseColor.a)');
  // The doubled factor is encoded like any light factor, then halved for the blend.
  expect(compile(meshes[5]!).fragmentShader).toContain('gl_FragColor.rgb *= 2.0;\n#include <colorspace_fragment>\ngl_FragColor.rgb *= 0.5;');
  // One source for all; Three keys the programs by their defines.
  expect(new Set(meshes.map((mesh) => material(mesh).customProgramCacheKey()))).toEqual(new Set(['map-scene']));
});

it('cuts every map material with one plane and releases the map it replaces', async () => {
  const controller = create();
  controller.setState(free);
  controller.setMap(mapScene());
  await linked();
  frame();
  const meshes = mapMeshes(rendered());
  const planes = meshes.map((mesh) => material(mesh).clippingPlanes!);
  expect(new Set(planes).size).toBe(1);
  const plane = planes[0]![0]!;
  expect(plane.constant).toBeGreaterThan(1e6);
  controller.setState({ ...free, cutaway: true });
  frame();
  // Half a grid step below the level that clears the standing player's head.
  expect(plane.constant).toBeCloseTo(71.75);
  expect(meshes.every((mesh) => material(mesh).clippingPlanes === planes[0])).toBe(true);

  const disposed = vi.fn();
  for (const mesh of meshes) {
    mesh.geometry.addEventListener('dispose', disposed);
    material(mesh).addEventListener('dispose', disposed);
  }
  const colour = material(meshes[0]!).map!;
  colour.addEventListener('dispose', disposed);
  controller.setMap(mapScene());
  expect(disposed).toHaveBeenCalledTimes(13);
  await linked();
  frame();
  const replaced = mapMeshes(rendered());
  expect(replaced).toHaveLength(6);
  expect(material(replaced[0]!).map).not.toBe(colour);
  const final = vi.fn();
  replaced[0]!.geometry.addEventListener('dispose', final);
  material(replaced[0]!).map!.addEventListener('dispose', final);
  controller.dispose();
  expect(final).toHaveBeenCalledTimes(2);
});

it('shows sky and utilities only with a map, and keeps the letterbox dark', async () => {
  const controller = create();
  const projectile = { id: 'smoke', kind: 'smoke', owner_id: 'target', phase: 'flying' as const, position: [10, 20, 30] as [number, number, number],
    radius: null, start_tick: 90, end_tick: 200, active: true, masks_vision: false, flames: [] };
  controller.setState({ ...free, frames: [{ ...frames[0]!, projectiles: [projectile] }] });
  const smoke = () => rendered().getObjectsByProperty('visible', true).some((object) => object.position.x === 10 && object.position.z === -20);
  const behind = () => gpu.clearColor.mock.lastCall![0] as string;
  frame();
  expect([behind(), smoke()]).toEqual(['000000', false]);
  controller.setMap(mapScene());
  await linked();
  frame();
  expect([behind(), smoke(), rendered().background]).toEqual(['ffffff', true, null]);
  gpu.clearColor.mockClear();
  controller.setState(state);
  frame();
  // First the whole canvas, then the recording aperture inside it.
  expect(gpu.clearColor.mock.calls.flat()).toEqual(['000000', 'ffffff']);
  controller.setMap(null);
  frame();
  expect(behind()).toBe('000000');
});

it('presents a graded map through its recording aperture and draws directly without HDR support', async () => {
  gpu.unsupported.delete('EXT_color_buffer_float');
  const map = mapScene();
  const colorCorrection = { size: 2, data: new Uint8Array(32).fill(255) };
  const graded = { ...map, lighting: { ...map.lighting, colorCorrection } };
  const controller = create();
  controller.setMap(graded);
  await linked();
  frame();
  const hdr = gpu.renderTarget.mock.calls.flat().find((target) => target?.texture?.type === HalfFloatType && target.depthTexture);
  expect([hdr?.width, hdr?.height]).toEqual([800, 450]);
  expect(gpu.renderTarget.mock.lastCall?.[0]).toBeNull();
  expect(hdr?.depthTexture?.isDepthTexture).toBe(true);
  expect(gpu.viewport).toHaveBeenLastCalledWith(0, 75, 800, 450);
  const pass = gpu.render.mock.lastCall![0] as Scene;
  expect((pass.children[0] as Mesh).frustumCulled).toBe(false);

  gpu.unsupported.add('EXT_color_buffer_float');
  gpu.renderTarget.mockClear();
  controller.setMap(graded);
  await linked();
  frame();
  expect(gpu.renderTarget.mock.calls.flat().some((target) => target?.texture?.type === HalfFloatType && target.depthTexture)).toBe(false);
  expect(gpu.render.mock.lastCall![0]).not.toBe(pass);
});

it('rebuilds the grenade flight instances from replay time in both camera modes', async () => {
  const controller = create();
  controller.setMap(mapScene());
  await linked();
  let tick = 100;
  const flight = [96, 100, 108].map((sampleTick): ReplayFrameRecord => ({
    ...frames[0]!, tick: sampleTick, projectiles: [{
      id: 'projectile:10:96', kind: 'smoke', owner_id: 'target', phase: 'flying',
      position: [(sampleTick - 96) * 10, 0, 30], radius: null, start_tick: 96, end_tick: 200,
      active: true, masks_vision: false, flames: [],
    }],
  }));
  const flightState: Scene3DState = { ...state, mode: 'free', frames: flight, readTick: () => tick };
  // oxlint-disable-next-line typescript/no-unsafe-class-instance-assignment -- getObjectsByProperty('isInstancedMesh', true) returns only InstancedMesh objects typed as Object3D
  const trail = () => rendered().getObjectsByProperty('isInstancedMesh', true).map((object) => object as InstancedMesh)
    .find((mesh) => mesh.visible && mesh.geometry.getAttribute('trailStyle') !== undefined);
  controller.setState(flightState);
  frame();
  const mesh = trail()!;
  const snapshot = () => mesh.instanceMatrix.array.slice(0, mesh.count * 16);
  const original = snapshot();
  expect(mesh.count).toBeGreaterThan(0);

  tick = 100.5;
  frame();
  expect(trail()).toBe(mesh);
  tick = 108;
  frame();
  expect(snapshot()).not.toEqual(original);
  tick = 100;
  frame();
  expect(snapshot()).toEqual(original);
  controller.setState({ ...flightState, showUtilities: false });
  frame();
  expect(trail()).toBeUndefined();
  controller.setState(flightState);
  frame();
  expect(trail()).toBe(mesh);
  controller.setState({ ...flightState, mode: 'camera' });
  frame();
  expect(trail()).toBe(mesh);
});

const smokeFrames: ReplayFrameRecord[] = [{ ...frames[0]!, projectiles: [{
  id: 'smoke', kind: 'smoke', owner_id: 'target', phase: 'effect', position: [96, 0, 64],
  radius: null, start_tick: 0, end_tick: 500, active: true, masks_vision: true, flames: [],
  smoke_field: fixedSmoke([[16 + 16 * 32 + 16 * 32 * 32, 1, 255]]),
}] }];

it('renders smoke occlusion with a single-channel color attachment and a depth texture', async () => {
  const controller = create();
  controller.setMap(mapScene());
  await linked();
  controller.setState({ ...state, frames: smokeFrames });
  frame();
  const target = gpu.renderTarget.mock.calls[0]?.[0];
  expect(target?.texture.format).toBe(RedFormat);
  expect(target?.depthTexture?.isDepthTexture).toBe(true);
  expect(gpu.renderTarget).toHaveBeenLastCalledWith(null);
});

it('stops drawing a live smoke frame when the WebGL context is lost', async () => {
  const lost = vi.fn();
  const controller = create(vi.fn(), vi.fn(), lost);
  controller.setMap(mapScene());
  await linked();
  controller.setState({ ...state, frames: smokeFrames });
  frame();

  const event = new Event('webglcontextlost', { cancelable: true });
  document.querySelector('canvas')!.dispatchEvent(event);
  expect(event.defaultPrevented).toBe(true);
  expect(lost).toHaveBeenCalledOnce();
  expect(callbacks.size).toBe(0);
  expect(gpu.renderTarget).toHaveBeenLastCalledWith(null);
});

it('reuses stationary map depth and draws moving occluders into a fresh copy', async () => {
  const controller = create();
  controller.setMap(mapScene());
  await linked();
  let tick = 100;
  controller.setState({ ...state, frames: smokeFrames, readTick: () => tick });
  frame();
  const mapRoot = mapMeshes(rendered())[0]!.parent!.parent!;
  let actor: Object3D | undefined;
  rendered().traverse((object) => { if (object.userData['playerId'] === 'target') actor = object.parent!; });
  const states: boolean[][] = [];
  gpu.render.mockImplementation((scene: Scene, camera: PerspectiveCamera) => {
    if (scene === mapRoot.parent && camera.isPerspectiveCamera) states.push([mapRoot.visible, actor!.visible]);
  });
  for (let index = 0; index < 2; index += 1) { tick += 1; frame(); }

  expect(states).toEqual([
    [true, true], [true, true], // Second full depth/color frame.
    [true, false], [false, true], [true, true], // Map depth, moving depth, color.
  ]);
  const destination = gpu.renderTarget.mock.calls.find(([target]) => target?.width === 800)![0]!.depthTexture;
  expect(gpu.copyDepth).toHaveBeenCalledTimes(1);
  const [source, target] = gpu.copyDepth.mock.calls[0]!;
  expect(source).not.toBe(destination);
  expect(target).toBe(destination);
  states.length = 0;
  tick += 1;
  frame();
  expect(states).toEqual([[false, true], [true, true]]);
  expect(gpu.copyDepth).toHaveBeenCalledTimes(2);

  resize([{ contentRect: { width: 960, height: 540 } }]);
  tick += 1;
  frame();
  const moved = { ...pose, position: { ...pose.position, x: -40 } };
  controller.setState({ ...state, frames: smokeFrames, tick, cameraSamples: [moved] });
  frame();
  controller.setMap(mapScene());
  await linked();
  frame();
  expect(gpu.copyDepth).toHaveBeenCalledTimes(2);
  expect(mapMeshes(rendered())[0]!.parent!.parent!.visible).toBe(true);
});

it('keeps rendering the full depth pass for maps with animated cutouts', async () => {
  const controller = create();
  controller.setMap({
    ...mapScene(),
    materials: [surface('cutout', { scroll: [1, 0] })],
    batches: [batch(0)],
  });
  await linked();
  let tick = 100;
  controller.setState({ ...state, frames: smokeFrames, readTick: () => tick });
  for (let index = 0; index < 4; index += 1) { tick += 1; frame(); }
  expect(gpu.copyDepth).not.toHaveBeenCalled();
  expect(gpu.render.mock.calls.filter(([, camera]) => camera.isPerspectiveCamera)).toHaveLength(8);
});

const cube = { size: 8, mips: [new Uint8Array(384), new Uint8Array(96)], intensity: [1, 1, 1] as const, yaw: 90 };
function skyScene(): MapScene {
  return { ...mapScene(), backdrop: cube, sky: { reference: [100, 0, 0], camera: { origin: [8, 8, 8], scale: 16 },
    sunDirection: [1, 0, 0], sunColor: [5, 5, 5], origin: [-512, -512, -64], step: [0.5, 0.5, 0.5], batches: [batch(0)] } };
}

it('takes no map whose textures the GPU cannot sample, and says so', async () => {
  const lightmap = { irradiance: 2, shadow: 3, shadowMask: [1, 0, 0, 0] as const, uvScale: [1, 1] as const };
  const plain = mapScene();
  const lit: MapScene = { ...plain, lighting: { ...plain.lighting, lightmap },
    textures: [...plain.textures, { encoding: 'bc6h', mips: [level(4, 16)] }, { encoding: 'bc4', mips: [level(4, 8)] }] };
  const controller = create();
  controller.setState(free);
  // Each map needs only what its own textures are stored as.
  for (const [missing, map, drawable] of [
    ['EXT_texture_compression_rgtc', plain, true],
    ['EXT_texture_compression_rgtc', lit, false],
    ['EXT_texture_compression_bptc', lit, false],
    ['EXT_texture_compression_bptc', { ...plain, backdrop: cube }, false],
    ['WEBGL_compressed_texture_s3tc_srgb', plain, false],
    // mod2x reads its texture without decoding it.
    ['WEBGL_compressed_texture_s3tc', plain, false],
    ['WEBGL_compressed_texture_astc', lit, true],
  ] as const) {
    gpu.unsupported.clear();
    gpu.unsupported.add('EXT_color_buffer_float');
    gpu.unsupported.add(missing);
    expect([missing, controller.setMap(map)]).toEqual([missing, drawable]);
    await linked();
    frame();
    expect(mapMeshes(rendered())).toHaveLength(drawable ? 6 : 0);
    expect(gpu.clearColor.mock.lastCall![0]).toBe(drawable ? 'ffffff' : '000000');
  }
  expect(controller.setMap(null)).toBe(true);
});

it('reads an absent second coordinate set as zero', async () => {
  const controller = create();
  controller.setState(free);
  controller.setMap({ ...mapScene(), materials: [surface('opaque', { blend: { kind: 'decal', texture: 0, multiply: false } })],
    batches: [batch(0)] });
  await linked();
  frame();
  expect((compile(mapMeshes(rendered())[0]!).uniforms['uv2Transform']!.value as Vector4).toArray()).toEqual([0, 0, 0, 0]);
});

it('draws the sky behind the map in its own pass with a scaled camera', async () => {
  const passes: string[] = [];
  gpu.clear.mockImplementation((color) => passes.push(color === false ? 'shadow-depth' : 'clear'));
  gpu.clearDepth.mockImplementation(() => passes.push('depth'));
  gpu.render.mockImplementation((_: Scene, camera: PerspectiveCamera) => passes.push(
    camera.isPerspectiveCamera ? (camera.far === 56_756 ? 'sky' : 'map') : 'shadow'));
  const controller = create(vi.fn(() => passes.push('presented')));
  controller.setMap(skyScene());
  await linked();
  frame();
  expect(passes).toEqual([
    'shadow-depth',
    'shadow',
    'shadow',
    'shadow-depth',
    'shadow',
    'shadow',
    'clear',
    'clear',
    'sky',
    'depth',
    'map',
    'presented',
  ]);
  const [, , , , [behind, skyCamera], [, camera]] = gpu.render.mock.calls as [
    unknown,
    unknown,
    unknown,
    unknown,
    [Scene, PerspectiveCamera],
    [Scene, PerspectiveCamera],
  ];
  // The pose at Source (-32, 0, 64), from the reference, a sixteenth as far, at the sky camera.
  expect(skyCamera.position.toArray()).toEqual([-132 / 16 + 8, 64 / 16 + 8, -8]);
  expect(skyCamera.quaternion.toArray()).toEqual(camera.quaternion.toArray());
  expect([skyCamera.fov, skyCamera.aspect, skyCamera.near]).toEqual([camera.fov, camera.aspect, 2]);
  const sky = mapMeshes(behind);
  expect(sky).toHaveLength(1);
  // The cutaway does not cut the backdrop, and the skybox has its own sun.
  expect(material(sky[0]!).clippingPlanes).toBeNull();
  expect(compile(sky[0]!).uniforms['sunColor']!.value).toEqual([5, 5, 5]);
  const backdrop = behind.children[0] as Mesh;
  expect(backdrop.renderOrder).toBeLessThan(-1e9);
  const uniforms = (backdrop.material as unknown as { uniforms: Record<string, { value: unknown }> }).uniforms;
  const faces = (uniforms['skyCube']!.value as Texture).image as { mipmaps: unknown[] }[];
  expect(faces.map((face) => face.mipmaps.length)).toEqual([2, 2, 2, 2, 2, 2]);
  expect((uniforms['skyYaw']!.value as number[])[1]).toBe(1);
});

it('draws a sky cube without a 3D skybox, and one pass without either', async () => {
  const controller = create();
  controller.setState(free);
  controller.setMap({ ...skyScene(), sky: null });
  await linked();
  frame();
  expect(gpu.render).toHaveBeenCalledTimes(6);
  expect((gpu.render.mock.calls[4]![1] as PerspectiveCamera).position.toArray()).toEqual([0, 0, 0]);
  expect(gpu.clearDepth).toHaveBeenCalledTimes(1);
  controller.setMap(mapScene());
  await linked();
  frame();
  expect(gpu.render).toHaveBeenCalledTimes(11);
  expect(gpu.clearDepth).toHaveBeenCalledTimes(1);
});

it('shares the map triangle query across actors, casings and props, and clears it on unload', () => {
  const figures = vi.spyOn(PlayerFigures.prototype, 'setSurfaceQuery');
  const combat = vi.spyOn(CombatEffectsRenderer.prototype, 'setSurfaceQuery');
  const dynamics = vi.spyOn(WorldDynamicsRenderer.prototype, 'setSurfaceQuery');
  try {
    const controller = create();
    controller.setMap(mapScene());
    const surface = figures.mock.lastCall?.[0];
    expect(surface).toMatchObject({ sampleGround: expect.any(Function), resolveCollision: expect.any(Function) });
    expect(combat.mock.lastCall?.[0]).toBe(surface);
    expect(dynamics.mock.lastCall?.[0]).toBe(surface);
    controller.setMap(null);
    expect(figures).toHaveBeenLastCalledWith(undefined);
    expect(combat).toHaveBeenLastCalledWith(null);
    expect(dynamics).toHaveBeenLastCalledWith(null);
  } finally {
    figures.mockRestore();
    combat.mockRestore();
    dynamics.mockRestore();
  }
});

it.each([8, 39])('renders rifle sight %i during zoom transitions and while zoomed', (item) => {
  const overlay = vi.spyOn(PovScreenOverlayPass.prototype, 'render');
  try {
    const controller = create();
    const player = { ...frames[0]!.players[0]!, weapon_item: item };
    const changes = [[108, 0], [110, 1], [128, 1], [130, 0], [140, 0]] as const;
    const zoomFrames = changes.map(([tick, zoom]) => ({ ...frames[0]!, tick,
      players: [{ ...player, motion: replayMotion({ zoom_level: zoom, scoped: zoom > 0 }) }] }));
    const at = (tick: number) => {
      overlay.mockClear();
      controller.setState({ ...state, frames: zoomFrames, cameraSamples: null, tick });
      frame();
      return overlay.mock.lastCall?.[3];
    };
    expect(at(112)).toMatchObject({ rifleScope: { item, zoomLevel: 1 }, scopeTransition: { fromLevel: 0, toLevel: 1 } });
    expect(at(120)).toMatchObject({ rifleScope: { item, zoomLevel: 1 }, hideViewModelWhenZoomed: false });
    expect(at(132)).toMatchObject({ rifleScope: { item, zoomLevel: 0 }, scopeTransition: { fromLevel: 1, toLevel: 0 } });
    expect(at(140)).toBeUndefined();
  } finally { overlay.mockRestore(); }
});

it('moves animated surfaces from the owner\'s tick only, before the frame is drawn', async () => {
  gpu.unsupported.delete('EXT_color_buffer_float');
  const water = { shader: {
    kind: 'fancy', wavesHeightOffset: 1.5, wavesNormalJitter: 0.1, reflectionDistanceEffect: 0.25,
    edgeShapeEffect: 1, edgeHardness: 10, debrisWobble: 1, debrisOilyness: 0.1, cubeIntensity: 1, environmentBrightness: 1,
    cubeRoughness: [0.25, 0.25], triplanarCaustics: false, specularNormalMultiple: 2, specularBloomThreshold: 0.7, specularBloomStrength: 100, ssr: null,
  }, waves: 0, debris: null, depth: 40, planeOffset: 0, glossiness: 0.75, maxDepth: 1, fogColor: [1, 1, 1], fogStrength: 1, decayColor: [1, 1, 1], decayStrength: 1,
    fogShadowStrength: 0, darkening: 1, waveScale: [24, 16], direction: 1.5, speed: 0.8, iterations: 3, frequencyWeights: [0.1, 0.2, 0.3],
    phaseOffset: 0.4, sharpness: 0.5, normalStrength: 1, roughness: [0.2, 0.8], debrisRange: [0, 1], debrisScale: 200, debrisSharpness: 10,
    debrisReflectance: 0, debrisTint: [1, 1, 1], reflectance: 0.1, fresnelExponent: 5, specularPower: 300 } satisfies MapWater;
  const map = { ...mapScene(), materials: [surface('opaque', { scroll: [0.25, 0] }), surface('blend', { texture: null, water })],
    batches: [batch(0), batch(1)] };
  const controller = create();
  let tick = 0;
  controller.setState({ ...free, readTick: () => tick });
  controller.setMap(map);
  await linked();
  frame();
  const world = gpu.render.mock.calls.find(([scene, camera]) => camera.isPerspectiveCamera && mapMeshes(scene).length === 2)![0] as Scene;
  expect(gpu.render.mock.calls.filter(([scene]) => scene === world)).toHaveLength(1);
  const [scrolled, pool] = mapMeshes(world);
  const offset = compile(scrolled!).uniforms['uvTransform']!.value as Vector4;
  const waterUniforms = compile(pool!).uniforms;
  const waves = waterUniforms['waveOffset']!.value as Float32Array;
  const [hdrColor, opaqueColor] = gpu.copyColor.mock.calls[0]!;
  const [hdrDepth, opaqueDepth] = gpu.copyDepth.mock.calls[0]!;
  expect(opaqueColor).not.toBe(hdrColor);
  expect(opaqueDepth).not.toBe(hdrDepth);
  expect(waterUniforms['tOpaqueColor']!.value).toBe(opaqueColor);
  expect(waterUniforms['tOpaqueDepth']!.value).toBe(opaqueDepth);
  expect(waterUniforms['hasOpaqueScene']!.value).toBe(true);
  // Over the overlays, under other transparent effects.
  expect(pool!.renderOrder).toBe(-0.5);
  expect(material(pool!).depthWrite).toBe(false);
  expect([offset.z, Array.from(waves)]).toEqual([2.25, [0, 0, 0, 0, 0, 0, 0, 0]]);
  const drawn: number[] = [];
  gpu.render.mockImplementation((scene) => { if (scene === world && material(scrolled!).visible) drawn.push(offset.z); });
  // One second at 64 ticks per second.
  tick = 64;
  frame();
  expect(drawn).toEqual([2.5]);
  const moved = Array.from(waves);
  expect(moved.some((value) => value !== 0)).toBe(true);
  // The same tick draws nothing new, and a held slot is left alone.
  frame();
  controller.setPresentationHeld(true);
  tick = 96;
  frame();
  expect([drawn.length, offset.z, Array.from(waves)]).toEqual([1, 2.5, moved]);
});

it('draws a map only once its programs link, for the target it is drawn into, and keeps the last frame meanwhile', async () => {
  gpu.unsupported.delete('EXT_color_buffer_float');
  const presented = vi.fn();
  const controller = create(presented);
  frame();
  expect(presented).toHaveBeenCalledOnce();
  const pending: (() => void)[] = [];
  const targets: (WebGLRenderTarget | null)[] = [];
  gpu.compile.mockImplementation(() => {
    targets.push(gpu.renderTarget.mock.lastCall?.[0] ?? null);
    return new Promise((resolve) => { pending.push(() => resolve(undefined)); });
  });
  gpu.render.mockClear();
  controller.setMap(skyScene());
  const objects = controller['map']!;
  expect(gpu.compile.mock.calls.map(([scene, camera]) => [scene, camera.far])).toEqual([
    [objects.root, 50_000], [objects.background!.scene, 56_756], [objects.occluders, 50_000],
  ]);
  // The HDR scene target, which keys the programs' output colour space.
  expect(targets.every((target) => target?.texture.type === HalfFloatType)).toBe(true);
  expect(gpu.renderTarget.mock.lastCall?.[0]).toBeNull();
  frame();
  await linked();
  frame();
  expect([gpu.render.mock.calls.length, presented.mock.calls.length, objects.root.parent]).toEqual([0, 1, null]);
  pending.forEach((resolve) => resolve());
  await linked();
  frame();
  expect(gpu.render.mock.calls.some(([scene]) => scene === objects.root.parent)).toBe(true);
  expect(presented).toHaveBeenCalledTimes(2);
});

it('links foliage programs with the alpha-to-coverage their first draw into the multisampled canvas sets', async () => {
  const controller = create();
  const linkedCoverage: boolean[] = [];
  gpu.compile.mockImplementation((scene) => {
    for (const surface of mapMeshes(scene).flatMap((mesh) => [mesh.material].flat())) {
      if (surface.defines?.['MAP_FOLIAGE_SURFACE'] !== undefined) linkedCoverage.push(surface.alphaToCoverage);
    }
    return Promise.resolve();
  });
  const map = mapScene();
  const foliage = { transmissiveTexture: 1, useAlbedoForTransmissive: false, backfaceNdotl: true, noiseMap: null, wind: null,
    surface: { normalRoughness: [1.2, 1.24, 1.5] as const, flipBackfaceNormals: false, disableTransmissiveShadows: true } };
  const response = { metalness: 0, reflectance: null, metalnessTexture: false, detail: [], waterRefractionLimit: null,
    glass: null, parallax: null, effects: { foliage } };
  controller.setMap({ ...map, materials: map.materials.map((surface, index) => index === 1 ? { ...surface, response } : surface) });
  // Three keys the program by alphaToCoverage, which the material sets only as it is drawn.
  expect(linkedCoverage).toContain(true);
  await linked();
});

it('discards a map replaced or released while its programs link', async () => {
  const pending: (() => void)[] = [];
  gpu.compile.mockImplementation(() => new Promise((resolve) => { pending.push(() => resolve(undefined)); }));
  const controller = create();
  controller.setState(free);
  controller.setMap(mapScene());
  const replaced = controller['map']!;
  const disposed = vi.fn();
  material(mapMeshes(replaced.root)[0]!).addEventListener('dispose', disposed);
  gpu.compile.mockImplementation(() => Promise.resolve());
  controller.setMap(mapScene());
  expect(disposed).toHaveBeenCalledOnce();
  const current = controller['map']!;
  await linked();
  frame();
  pending.forEach((resolve) => resolve());
  await linked();
  frame();
  expect([replaced.root.parent, current.root.parent]).toEqual([null, rendered()]);

  // Released: the frame without a map is drawn at once.
  gpu.compile.mockImplementation(() => new Promise((resolve) => { pending.push(() => resolve(undefined)); }));
  controller.setMap(mapScene());
  const released = controller['map']!;
  controller.setMap(null);
  gpu.render.mockClear();
  frame();
  expect(mapMeshes(rendered())).toHaveLength(0);
  pending.forEach((resolve) => resolve());
  await linked();
  frame();
  expect([released.root.parent, mapMeshes(rendered())]).toEqual([null, []]);

  // Disposed: nothing is attached afterwards.
  controller.setMap(mapScene());
  const orphan = controller['map']!;
  controller.dispose();
  pending.forEach((resolve) => resolve());
  await linked();
  expect(orphan.root.parent).toBeNull();
});

it('releases a map whose programs were linking when the context is lost', async () => {
  const pending: (() => void)[] = [];
  gpu.compile.mockImplementation(() => new Promise((resolve) => { pending.push(() => resolve(undefined)); }));
  const lost = vi.fn();
  const controller = create(vi.fn(), vi.fn(), lost);
  controller.setMap(mapScene());
  const staged = controller['map']!;
  const disposed = vi.fn();
  material(mapMeshes(staged.root)[0]!).addEventListener('dispose', disposed);
  document.querySelector('canvas')!.dispatchEvent(new Event('webglcontextlost', { cancelable: true }));
  expect([lost.mock.calls.length, disposed.mock.calls.length, controller['map']]).toEqual([1, 1, null]);
  pending.forEach((resolve) => resolve());
  await linked();
  expect(staged.root.parent).toBeNull();
});

it('reports each program that did not link once, where Three does not check, including programs compiled after staging', async () => {
  const error = vi.spyOn(console, 'error').mockImplementation(() => {});
  try {
    const controller = create();
    const renderer = controller['renderer'];
    const broken = {};
    const lateBroken = {};
    renderer.debug.checkShaderErrors = false;
    (renderer.info as { programs: unknown[] }).programs = [
      { program: null, cacheKey: 'null-program' },
      { program: broken, cacheKey: 'map-scene' },
      { program: {}, cacheKey: 'basic' },
    ];
    gpu.linked.mockImplementation((program) => program !== broken && program !== lateBroken);
    controller.setMap(mapScene());
    await linked();
    controller.setMap(mapScene());
    await linked();
    expect(error).toHaveBeenCalledOnce();
    expect(error.mock.calls[0]![0]).toMatch(/map-scene.*link failed/s);
    // Programs compiled after staging (players, smoke, viewmodel) are also checked on draw.
    (renderer.info as { programs: unknown[] }).programs.push({ program: lateBroken, cacheKey: 'player-skin' });
    frame();
    expect(error).toHaveBeenCalledTimes(2);
    expect(error.mock.calls[1]![0]).toMatch(/player-skin.*link failed/s);
  } finally { error.mockRestore(); }
});

it('draws opaque map surfaces grouped by program, after anything else of the same order', async () => {
  const controller = create();
  const map = mapScene();
  controller.setMap({ ...map, batches: [map.batches[0]!, map.batches[1]!, map.batches[0]!] });
  await linked();
  const [first, cutout, second] = mapMeshes(controller['map']!.root).map(material);
  const sort = gpu.opaqueSort.mock.calls[0]![0] as (a: unknown, b: unknown) => number;
  const item = (material: Material, renderOrder = 0, z = 0) => ({ id: 0, groupOrder: 0, renderOrder, material, materialVariant: 0, z });
  const player = new MeshBasicMaterial();
  const items = [item(first!), item(cutout!, 0, -1), item(second!), item(player, 0, 1), item(first!, -1)];
  expect(items.toSorted(sort).map(({ material, renderOrder }) => [material, renderOrder]))
    .toEqual([[first, -1], [player, 0], [first, 0], [second, 0], [cutout, 0]]);
  player.dispose();
});

/* ── players ────────────────────────────────────────────────────────────── */

function playerModels(): PlayerModels {
  return {
    kit: readPlayerKit(mockPlayerKit()),
    agents: new Map([5036, 5037].map((character) => [character, readSkinnedModel(mockAgentModel(character), 'agent')])),
    weapons: new Map([['7', readSkinnedModel(mockWeaponModel(), 'weapon')], ['9', null]]),
  };
}
const someone = (changes: Partial<ReplayPlayerRecord>): ReplayPlayerRecord => ({ ...frames[0]!.players[0]!, side: 'T', weapon_item: 7, ...changes });
const skinned = () => {
  const meshes: SkinnedMesh[] = [];
  // oxlint-disable-next-line typescript/no-unsafe-class-instance-assignment -- traverseVisible yields Object3D; the three.js isSkinnedMesh flag check narrows each object to a SkinnedMesh
  rendered().traverseVisible((object) => { if ((object as SkinnedMesh).isSkinnedMesh) meshes.push(object as SkinnedMesh); });
  return meshes;
};

it('draws each player as its agent, posed, turned to its yaw and holding its weapon', () => {
  const controller = create();
  controller.setState({ ...free, frames: [{ ...frames[0]!, players: [
    someone({ yaw: 90, duck: 1 }), someone({ id: 'other', team: 'B', side: 'CT', position: [100, 0, 0], weapon_item: 9 }),
  ] }] });
  controller.setPlayerModels(playerModels());
  frame();
  const [crouched, standing] = skinned();
  const posedVertex = new Vector3();
  for (const mesh of [crouched!, standing!]) {
    expect(mesh.frustumCulled).toBe(true);
    const positions = mesh.geometry.getAttribute('position');
    for (let vertex = 0; vertex < positions.count; vertex += 1) {
      expect(mesh.boundingSphere.containsPoint(mesh.getVertexPosition(vertex, posedVertex))).toBe(true);
    }
  }
  // The figure turns about the scene's vertical; its model stands in Source axes inside.
  expect(crouched!.parent!.parent!.rotation.y).toBeCloseTo(Math.PI / 2);
  expect(crouched!.parent!.rotation.x).toBeCloseTo(-Math.PI / 2);
  // Skinning matrices are world x inverse bind: the mock pelvis crouches from 38 to 24 units.
  const pelvis = crouched!.skeleton.bones[1]!.matrixWorld.elements;
  expect(pelvis[14]).toBeCloseTo(-14);
  expect(standing!.skeleton.bones[1]!.matrixWorld.elements[14]).toBeCloseTo(0);
  // The AK is in the hands, above the hips; the AWP failed to load and draws nothing.
  const weapons = crouched!.parent!.children.filter((object) => object !== crouched && object.visible);
  expect(weapons).toHaveLength(1);
  expect(weapons[0]!.matrix.elements[14]).toBeGreaterThan(24);
  expect(standing!.parent!.children.filter((object) => object !== standing && object.visible)).toHaveLength(0);
});

it('changes the agent of a player with its side, and draws only rings and headings without models', () => {
  const controller = create();
  let tick = 100;
  controller.setState({ ...free, readTick: () => tick, frames: [
    { ...frames[0]!, players: [someone({})] },
    { ...frames[0]!, tick: 116, players: [someone({ side: 'CT' })] },
  ] });
  controller.setPlayerModels(playerModels());
  frame();
  const terrorist = skinned()[0]!.geometry;
  tick = 116;
  frame();
  expect(skinned()).toHaveLength(1);
  expect(skinned()[0]!.geometry).not.toBe(terrorist);
  controller.setPlayerModels(null);
  frame();
  expect(skinned()).toHaveLength(0);
  const group = rendered().children.find((object) => object.children.some((child) => child.userData['playerId'] === 'target'))!;
  expect(group.visible).toBe(true);
  expect(group.children.filter((child) => child.visible).map((child) => child.type)).toEqual(['Line', 'Mesh']);
});

it('flies grenades and lays the C4 down as their weapons, and as a sphere and a box without them', async () => {
  const controller = create();
  const smoke = { id: 'smoke', kind: 'smoke', owner_id: 'target', phase: 'flying' as const, position: [10, 20, 30] as [number, number, number],
    radius: null, start_tick: 90, end_tick: 200, active: true, masks_vision: false, flames: [] };
  const bomb = { position: [400, 500, 6] as [number, number, number], state: 'planted', carrier_id: null };
  controller.setState({ ...free, frames: [{ ...frames[0]!, projectiles: [smoke], bomb }] });
  controller.setMap(mapScene());
  await linked();
  const base = readSkinnedModel(mockWeaponModel(), 'weapon');
  const linearMap = (red: number, green: number, blue: number) => ({
    encoding: 'rgba8' as const, mips: [{ width: 1, height: 1, data: new Uint8Array([red, green, blue, 255]) }],
  });
  const grenadeModel = {
    ...base,
    textures: [...base.textures, linearMap(128, 128, 0), linearMap(84, 34, 0), linearMap(53, 0, 0)],
    materials: base.materials.map((source) => ({ ...source, normal: base.textures.length, roughnessMetalness: base.textures.length + 1, occlusion: base.textures.length + 2, metalnessRange: [0.25, 0.8] as const })),
  };
  const c4Model = readSkinnedModel(mockWeaponModel(), 'weapon');
  // Each is drawn by the visible object at its place besides the bomb's locator ring.
  const drawn = (x: number, z: number) => rendered().getObjectsByProperty('visible', true)
    // oxlint-disable-next-line typescript/no-unsafe-class-instance-assignment -- probes the geometry type of drawn Object3Ds; non-mesh objects yield undefined through the optional chain
    .filter((object) => object.position.x === x && object.position.z === z && (object as Mesh).geometry?.type !== 'TorusGeometry');
  const look = (x: number, z: number) => {
    const [object, ...others] = drawn(x, z);
    expect(others).toHaveLength(0);
    if ((object as Mesh).isMesh) return (object as Mesh).geometry.type;
    // oxlint-disable-next-line typescript/no-unsafe-class-instance-assignment -- getObjectsByProperty('isMesh', true) returns only meshes typed as Object3D
    const meshes = object!.getObjectsByProperty('isMesh', true) as Mesh[];
    return meshes.map((mesh) => mesh.geometry.getAttribute('position').array === grenadeModel.positions ? 'grenade'
      : mesh.geometry.getAttribute('position').array === c4Model.positions ? 'c4' : 'other');
  };
  frame();
  expect([look(10, -20), look(400, -500)]).toEqual(['SphereGeometry', 'BoxGeometry']);

  controller.setPlayerModels({ ...playerModels(), weapons: new Map([['45', grenadeModel], ['49', c4Model]]) });
  frame();
  expect([look(10, -20), look(400, -500)]).toEqual([['grenade'], ['c4']]);
  rendered().updateMatrixWorld(true);
  const propMesh = drawn(10, -20)[0]!.getObjectByProperty('isMesh', true) as Mesh;
  const propMaterial = (propMesh.material as MeshBasicMaterial[])[0]!;
  const shader = { uniforms: {}, vertexShader: ShaderLib.basic.vertexShader, fragmentShader: ShaderLib.basic.fragmentShader } as WebGLProgramParametersWithUniforms;
  propMaterial.onBeforeCompile(shader, null as unknown as WebGLRenderer);
  expect(propMaterial.map!.colorSpace).toBe(SRGBColorSpace);
  expect(propMaterial.defines).toMatchObject({ PLAYER_NORMAL: '', PLAYER_ROUGHNESS_METALNESS: '', PLAYER_OCCLUSION: '' });
  expect(shader.uniforms['playerMetalnessRange']!.value).toEqual([0.25, 0.8]);
  for (const [slot, index] of [
    ['playerNormalMap', base.textures.length], ['playerRoughnessMetalness', base.textures.length + 1], ['playerOcclusion', base.textures.length + 2],
  ] as const) {
    const texture = shader.uniforms[slot]!.value as DataTexture;
    expect(texture.colorSpace).toBe(NoColorSpace);
    expect(texture.image.data).toBe(grenadeModel.textures[index]!.mips[0]!.data);
  }
  // The grenade spins about the middle of its model; the C4 lies on the ground in its model's orientation, Z up.
  const grenadeBounds = new Box3().setFromObject(drawn(10, -20)[0]!);
  expect(grenadeBounds.getCenter(new Vector3()).toArray().map((value) => Math.round(value * 1e3) / 1e3)).toEqual([10, 30, -20]);
  const c4Bounds = new Box3().setFromObject(drawn(400, -500)[0]!);
  expect([c4Bounds.min.y, ...c4Bounds.getSize(new Vector3()).toArray(), c4Bounds.getCenter(new Vector3()).x, c4Bounds.getCenter(new Vector3()).z]
    .map((value) => Math.round(value * 1e3) / 1e3)).toEqual([6, 26, 8, 2, 400, -500]);
  // The locator ring still marks it from above.
  const ring = rendered().children.find((object) => object.visible && object.position.x === 400 && object.position.z === -500
    // oxlint-disable-next-line typescript/no-unsafe-class-instance-assignment -- the TorusGeometry check selects the bomb locator ring mesh among Object3D children
    && (object as Mesh).geometry?.type === 'TorusGeometry') as Mesh<TorusGeometry, MeshBasicMaterial>;
  expect(ring.position.y).toBe(8);

  controller.setPlayerModels(null);
  frame();
  expect([look(10, -20), look(400, -500)]).toEqual(['SphereGeometry', 'BoxGeometry']);
});

it('rings every player in its team colour and the selected one wider, and leaves markers out of camera shots', () => {
  const controller = create();
  controller.setState({ ...free, frames: [{ ...frames[0]!, players: [someone({}), someone({ id: 'other', team: 'B', position: [100, 0, 0] })] }] });
  frame();
  const rings = rendered().children.flatMap((object) => object.children)
    // oxlint-disable-next-line typescript/no-unsafe-class-instance-assignment -- probes the geometry type of Object3D children; the type predicate narrows to the torus locator rings
    .filter((child): child is Mesh<TorusGeometry, MeshBasicMaterial> => (child as Mesh).geometry?.type === 'TorusGeometry' && child.parent!.visible);
  expect(rings.map((ring) => ring.visible)).toEqual([true, true]);
  const [selected, other] = rings;
  expect(selected!.geometry.parameters.tube).toBeGreaterThan(other!.geometry.parameters.tube);
  expect(selected!.material).not.toBe(other!.material);

  // A camera shot draws what footage would: no rings and no heading lines.
  controller.setState({ ...state, selectedPlayerId: 'other', frames: [{ ...frames[0]!, players: [someone({}), someone({ id: 'other', team: 'B', position: [100, 0, 0] })] }] });
  frame();
  const markers = rendered().children.flatMap((object) => object.children)
    // oxlint-disable-next-line typescript/no-unsafe-class-instance-assignment -- probes the geometry type of Object3D children; non-mesh children yield undefined through the optional chain
    .filter((child) => child.parent!.visible && ((child as Mesh).geometry?.type === 'TorusGeometry' || child.type === 'Line'));
  expect(markers.length).toBeGreaterThan(0);
  expect(markers.every((marker) => !marker.visible)).toBe(true);
});

it('selects a player by clicking its invisible hit proxy', () => {
  const select = vi.fn();
  const controller = create(vi.fn(), select);
  controller.setState(free);
  controller.setPlayerModels(playerModels());
  frame();
  frame();
  const camera = gpu.render.mock.lastCall![1] as PerspectiveCamera;
  rendered().updateMatrixWorld(true);
  camera.updateMatrixWorld(true);
  const canvas = document.querySelector('canvas')!;
  canvas.getBoundingClientRect = () => ({ left: 0, top: 0, width: 800, height: 600 }) as DOMRect;
  let proxy: Object3D | undefined;
  rendered().traverse((object) => { if (object.userData['playerId'] === 'target') proxy = object; });
  expect(proxy?.visible).toBe(false);
  canvas.dispatchEvent(new MouseEvent('pointerdown', { clientX: 400, clientY: 300, button: 0 }));
  canvas.dispatchEvent(new MouseEvent('pointerup', { clientX: 400, clientY: 300, button: 0 }));
  expect(select).toHaveBeenCalledExactlyOnceWith('target');
  canvas.dispatchEvent(new MouseEvent('pointerdown', { clientX: 20, clientY: 20, button: 0 }));
  canvas.dispatchEvent(new MouseEvent('pointerup', { clientX: 20, clientY: 20, button: 0 }));
  expect(select).toHaveBeenCalledTimes(1);
});

it('draws agent materials by their alpha, sides and metalness, lit by the map\'s sun and curve', () => {
  const agent = readSkinnedModel(mockAgentModel(5036), 'agent');
  const quarter = agent.indices.length / 4;
  const materials = [
    { ...agent.materials[0]!, texture: 0, tint: [1, 0.5, 0.25], alpha: 'test', alphaCutoff: 0.4, twoSided: true },
    { ...agent.materials[0]!, texture: 0, tint: [1, 1, 1], alpha: 'blend', alphaCutoff: 0, additive: true },
    { ...agent.materials[0]!, texture: null, tint: [1, 1, 1], alpha: 'opaque', alphaCutoff: 0, twoSided: true },
    { ...agent.materials[0]!, texture: 0, tint: [1, 1, 1], alpha: 'opaque', alphaCutoff: 0, metal: 'alpha' },
  ] as const;
  const model = { ...agent, materials: materials.map((source) => ({ ...agent.materials[0]!, ...source })), draws: materials.map((_, index) => ({ first: index * quarter, count: quarter, material: index })) };
  const controller = create();
  controller.setState({ ...free, frames: [{ ...frames[0]!, players: [someone({})] }] });
  controller.setPlayerModels({ ...playerModels(), agents: new Map([[5036, model]]) });
  frame();
  const [mesh] = skinned();
  const drawn = mesh!.material as MeshBasicMaterial[];
  expect(mesh!.geometry.groups.map((group) => group.materialIndex)).toEqual([0, 1, 2, 3]);
  expect([drawn[0]!.alphaTest, drawn[0]!.color.toArray()]).toEqual([0.4, [1, 0.5, 0.25]]);
  expect([drawn[1]!.transparent, drawn[1]!.depthWrite, drawn[1]!.blending]).toEqual([true, false, AdditiveBlending]);
  expect([drawn[2]!.side, drawn[2]!.map]).toEqual([DoubleSide, null]);
  expect([drawn[3]!.defines?.['PLAYER_METAL'], drawn[3]!.transparent, drawn[0]!.defines?.['PLAYER_METAL']]).toEqual(['', false, undefined]);
  const shader = { uniforms: {}, vertexShader: ShaderLib.basic.vertexShader, fragmentShader: ShaderLib.basic.fragmentShader } as WebGLProgramParametersWithUniforms;
  drawn[3]!.onBeforeCompile(shader, null as unknown as WebGLRenderer);
  expect(shader.vertexShader).toContain('vPlayerNormal = transpose(mat3(viewMatrix)) * (normalMatrix * normal);');
  expect(shader.fragmentShader).toContain('float playerMetal = diffuseColor.a');
  expect(shader.fragmentShader).toContain('outgoingLight = mapTonemap(outgoingLight);');
  // The renderer's sun and curve: the same objects follow the map, and fall back without one.
  const sun = shader.uniforms['sunDirection']!.value as Vector3;
  const range = shader.uniforms['toneRange']!.value as Vector4;
  expect([sun.y, range.z]).toEqual([expect.closeTo(0.82 / Math.hypot(0.45, 0.35, 0.82)), 1e6]);
  controller.setMap(mapScene());
  expect([sun.x, sun.y, sun.z].map((value) => Number(value.toFixed(3)))).toEqual([0, 0.8, -0.6]);
  expect(shader.uniforms['sunColor']!.value.toArray()).toEqual([3, 2, 1]);
  controller.setMap(null);
  expect(sun.y).toBeCloseTo(0.82 / Math.hypot(0.45, 0.35, 0.82));
});

it('reads bottle glass roughness and normals from one linear sample and keeps albedo alpha for metalness', async () => {
  const base = readSkinnedModel(mockWeaponModel(), 'weapon');
  const glass = {
    ...base.materials[0]!, alpha: 'opaque' as const, metal: 'alpha' as const,
    normal: base.materials[0]!.texture, normalRoughnessInBlue: true, roughnessMetalness: null, occlusion: null,
  };
  const model = { ...base, materials: [glass] };
  const controller = create();
  controller.setState({ ...free, frames: [{ ...frames[0]!, projectiles: [{
    id: 'bottle', kind: 'molotov', owner_id: 'target', phase: 'flying', position: [10, 20, 30],
    radius: null, start_tick: 90, end_tick: 200, active: true, masks_vision: false, flames: [],
  }] }] });
  controller.setMap(mapScene());
  await linked();
  controller.setPlayerModels({ ...playerModels(), weapons: new Map([['46', model]]) });
  frame();
  // oxlint-disable-next-line typescript/no-unsafe-class-instance-assignment -- getObjectsByProperty('isMesh', true) returns only meshes typed as Object3D
  const mesh = (rendered().getObjectsByProperty('isMesh', true) as Mesh[])
    .find((object) => object.geometry.getAttribute('position')?.array === model.positions)!;
  const glassMaterial = (mesh.material as MeshBasicMaterial[])[0]!;
  expect(glassMaterial.transparent).toBe(false);
  expect(glassMaterial.depthWrite).toBe(true);
  expect(glassMaterial.defines).toMatchObject({ PLAYER_METAL: '', PLAYER_NORMAL: '', PLAYER_NORMAL_ROUGHNESS_IN_BLUE: '' });
  expect(glassMaterial.defines).not.toHaveProperty('PLAYER_ROUGHNESS_METALNESS');
  const shader = { uniforms: {}, vertexShader: ShaderLib.basic.vertexShader, fragmentShader: ShaderLib.basic.fragmentShader } as WebGLProgramParametersWithUniforms;
  glassMaterial.onBeforeCompile(shader, null as unknown as WebGLRenderer);
  const normal = shader.uniforms['playerNormalMap']!.value as DataTexture;
  expect(normal.colorSpace).toBe(NoColorSpace);
  expect(glassMaterial.map!.colorSpace).toBe(SRGBColorSpace);
  expect(normal).not.toBe(glassMaterial.map);
  expect(normal.image.data).toBe((glassMaterial.map as DataTexture).image.data);
  expect(shader.uniforms).not.toHaveProperty('playerRoughnessMetalness');
  expect(shader.fragmentShader.match(/texture2D\(playerNormalMap,/g)).toHaveLength(1);
  expect(shader.fragmentShader).toContain('playerRoughness = normalTexel.b;');
});

it('draws no agent whose textures the GPU cannot sample', () => {
  gpu.unsupported.add('EXT_texture_compression_bptc');
  const agent = readSkinnedModel(mockAgentModel(5036), 'agent');
  const compressed = { ...agent, textures: [{ encoding: 'bc7' as const, mips: [{ width: 4, height: 4, data: new Uint8Array(16) }] }] };
  const controller = create();
  controller.setState({ ...free, frames: [{ ...frames[0]!, players: [someone({}), someone({ id: 'other', side: 'CT' })] }] });
  controller.setPlayerModels({ ...playerModels(), agents: new Map([[5036, compressed], [5037, agent]]) });
  frame();
  expect(skinned().map((mesh) => mesh.geometry.getAttribute('position').array)).toEqual([agent.positions]);
});
