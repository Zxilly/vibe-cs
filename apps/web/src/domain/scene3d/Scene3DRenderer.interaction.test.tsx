import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import {
  AdditiveBlending, AlwaysDepth, ClampToEdgeWrapping, CustomBlending, DepthTexture, DoubleSide, DstColorFactor, FrontSide, HalfFloatType, LinearFilter,
  LinearMipmapLinearFilter, Mesh, MeshBasicMaterial, NoColorSpace, OneFactor, OneMinusSrcAlphaFactor, OrthographicCamera, RedFormat, RepeatWrapping,
  RGB_S3TC_DXT1_Format, Scene, SRGBColorSpace, SrcColorFactor, ZeroFactor,
  type Camera, type Color, type CompressedTexture, type Data3DTexture, type DataTexture, type Object3D,
  type PerspectiveCamera, type RenderItem, type ShaderMaterial, type Texture, type Vector2, type Vector3, type Vector4, type WebGLRenderTarget,
} from 'three';
import type * as Three from 'three';

import type { MapScene } from '../../data/mapSceneBinary';
import type { MapWater } from '../../data/vmsc/water';
import type { CameraSample, ReplayFrameRecord } from '../../shared/desktop/dto';
import { batch, compileMaterial, level, mapScene, surface, surfaceMeshes } from './mapScene.testing';
import { tonemapCurve } from './mapSceneMath';
import { Scene3DRenderer } from './Scene3DRenderer';
import type { Scene3DState } from './types';

// Keep the real scene graph, camera projection and OrbitControls. Only the GPU
// boundary is replaced; the browser acceptance separately exercises WebGL.
const gpu = vi.hoisted(() => ({ render: vi.fn(), viewport: vi.fn(), size: vi.fn(), dispose: vi.fn(), lose: vi.fn(), clearColor: vi.fn(),
  clear: vi.fn(), clearDepth: vi.fn(), target: vi.fn(), compile: vi.fn(), opaqueSort: vi.fn(), unsupported: new Set<string>(),
  programs: [] as { program: object; cacheKey: string }[], linkFailed: new Set<object>() }));
vi.mock('three', async (original) => ({
  ...await original<typeof Three>(),
  WebGLRenderer: class {
    private rect = [0, 0, 1, 1] as [number, number, number, number];
    setPixelRatio() {}
    setOpaqueSort = gpu.opaqueSort;
    extensions = { has: (name: string) => !gpu.unsupported.has(name) };
    info = { autoReset: true, reset() {}, programs: gpu.programs };
    debug = { checkShaderErrors: true };
    setSize = gpu.size;
    getDrawingBufferSize = (size: Vector2) => size.set(800, 600);
    setViewport = (...rect: [number, number, number, number]) => { this.rect = rect; gpu.viewport(...rect); };
    getCurrentViewport = (viewport: Vector4) => viewport.set(...this.rect);
    setRenderTarget = gpu.target;
    compileAsync = gpu.compile;
    getContext = () => ({
      LINK_STATUS: 0x8B82,
      getProgramParameter: (program: object) => !gpu.linkFailed.has(program),
      getProgramInfoLog: () => '',
      getAttachedShaders: () => [{}],
      getShaderInfoLog: () => 'ERROR: 0:7: undeclared identifier',
    });
    setScissor() {}
    setScissorTest() {}
    // The renderer reuses its colour objects, so keep what each call meant.
    setClearColor = (color: Color) => gpu.clearColor(color.getHexString());
    clear = gpu.clear;
    clearDepth = gpu.clearDepth;
    render = gpu.render;
    dispose = gpu.dispose;
    forceContextLoss = gpu.lose;
  },
}));

const frames: ReplayFrameRecord[] = [{ tick: 100, players: [{
  id: 'target', name: 'Target', team: 'A', position: [0, 0, 0], yaw: 0, pitch: 0,
  health: 100, armor: 100, alive: true, weapon: '', input: null,
}], projectiles: [], bomb: null }];
const pose: CameraSample = { tick: 100, timeSeconds: 0, position: { x: -32, y: 0, z: 64 }, quaternion: [0, 0, 0, 1], fov: 90 };
const state: Scene3DState = { frames, tick: 100, readTick: null, tickRate: 64, selectedPlayerId: 'target',
  mode: 'camera', cameraSamples: [pose], cameraAspectRatio: 16 / 9, cameraDiagnostics: null,
  showPlayers: true, showUtilities: true, showBomb: true, cutaway: false };
const controllers: Scene3DRenderer[] = [];
const callbacks = new Map<number, FrameRequestCallback>();
let nextFrame = 0;
let resize: (entries: unknown[]) => void;

beforeEach(() => {
  vi.clearAllMocks();
  gpu.render.mockImplementation(() => {});
  gpu.target.mockImplementation(() => {});
  gpu.compile.mockResolvedValue(undefined);
  gpu.unsupported.clear();
  gpu.programs.length = 0;
  gpu.linkFailed.clear();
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

function create(presented = vi.fn()) {
  const canvas = document.createElement('canvas');
  for (const name of ['on-media', 'accent', 'team-b', 'neutral-400', 'warn', 'accent-400', 'fail-text', 'fail', 'ok']) {
    canvas.style.setProperty(`--color-${name}`, '#808080');
  }
  canvas.style.setProperty('--color-media', '#000000');
  canvas.style.setProperty('--color-map-sky', '#ffffff');
  document.body.append(canvas);
  const controller = new Scene3DRenderer(canvas, vi.fn(), vi.fn(), presented);
  controllers.push(controller);
  controller.setState(state);
  return controller;
}

/** Where the calls of the last animation frame start. */
let frameStart = 0;
function frame() {
  const [id, callback] = callbacks.entries().next().value!;
  callbacks.delete(id);
  frameStart = gpu.render.mock.calls.length;
  callback(id * 16);
}
const drawn = () => (gpu.render.mock.calls as [Scene, Camera][]).slice(frameStart);

/** Sets a map and draws frames until one is presented with it, or without one. */
async function show(controller: Scene3DRenderer, map: MapScene | null): Promise<boolean> {
  const drawable = controller.setMap(map);
  await vi.waitFor(() => {
    frame();
    expect(drawn()).not.toHaveLength(0);
  });
  return drawable;
}

it('draws the opaque surfaces of one shader variant together, then by material and depth as Three would', () => {
  create();
  const sort = gpu.opaqueSort.mock.lastCall![0] as (a: RenderItem, b: RenderItem) => number;
  const material = (program?: number) => {
    const value = new MeshBasicMaterial();
    if (program !== undefined) value.userData['program'] = program;
    return value;
  };
  const [older, other, newer, player] = [material(2), material(1), material(2), material()];
  const item = (id: number, value: MeshBasicMaterial, z: number, renderOrder = 0, materialVariant = 0) => ({ id, material: value, materialVariant, groupOrder: 0, renderOrder, z }) as Partial<RenderItem> as RenderItem;
  const items = [item(1, older, 1), item(2, other, 2), item(3, newer, 0), item(4, older, 0), item(5, player, 5), item(6, other, 0, -1), item(7, older, -1, 0, 1)];
  items.sort(sort);
  // The render order first; materials that are not surfaces before every surface.
  expect(items.map(({ id }) => id)).toEqual([6, 5, 2, 4, 1, 7, 3]);
});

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
});

const material = (mesh: Mesh) => mesh.material as MeshBasicMaterial;
/** The overlays: the last pass, on the canvas. */
const rendered = () => drawn().at(-1)![0];
/** The pass before the tonemap, into the target; empty without a map. */
function mapRendered(): Scene {
  const calls = drawn();
  const post = calls.findIndex(([, camera]) => camera instanceof OrthographicCamera);
  return post > 0 ? calls[post - 1]![0] : new Scene();
}
const free: Scene3DState = { ...state, mode: 'free' };

/** The material's shader and uniforms, patched as Three would patch them. */
const compile = (mesh: Mesh) => compileMaterial(material(mesh));

it('layers depth-writing and blended overlays by their order', async () => {
  const controller = create();
  const map = mapScene();
  const [blended, cutout] = [map.batches[2]!, map.batches[1]!];
  controller.setState(free);
  await show(controller, { ...map, batches: [{ ...blended, order: 0 }, { ...cutout, overlay: true, order: 1 }] });
  const [under, over] = surfaceMeshes(mapRendered());
  // One render list: an opaque one would be drawn first, whatever its order.
  expect([material(under!).transparent, material(over!).transparent]).toEqual([true, true]);
  expect(over!.renderOrder).toBeGreaterThan(under!.renderOrder);
  // It still hides what is behind it and replaces the colour.
  const solid = material(over!);
  expect([solid.depthWrite, solid.forceSinglePass, solid.alphaTest, solid.alphaToCoverage]).toEqual([true, true, 0.5, true]);
  expect([solid.blending, solid.blendSrc, solid.blendDst, solid.blendSrcAlpha, solid.blendDstAlpha])
    .toEqual([CustomBlending, OneFactor, ZeroFactor, null, null]);

  // Within one order the list only sorts by material name: blended stays on top.
  await show(controller, { ...map, batches: [{ ...blended, order: 0 }, { ...cutout, overlay: true, order: 0 }] });
  const [soft, hard] = surfaceMeshes(mapRendered());
  expect(soft!.renderOrder).toBeGreaterThan(hard!.renderOrder);
});

it('builds textured meshes over the shared arrays with a material per alpha mode', async () => {
  const controller = create();
  const map = mapScene();
  controller.setState(free);
  await show(controller, map);
  const meshes = surfaceMeshes(mapRendered());
  expect(meshes).toHaveLength(6);
  const position = meshes[0]!.geometry.getAttribute('position');
  expect(position.array).toBe(map.batches[0]!.positions);
  // Four words a vertex; the fourth holds the normal, not a coordinate. The shader reads the same attribute.
  expect([position.itemSize, position.count]).toEqual([4, 3]);
  expect(meshes[0]!.geometry.getAttribute('mapPosition')).toBe(position);
  expect(meshes[0]!.geometry.boundingBox!.max.toArray()).toEqual([100, 200, 10]);
  // Grid then Source Z up -> Three Y up: q = (100, 200, 10) is Source (150, 300, -5).
  expect(meshes[0]!.localToWorld(meshes[0]!.position.clone().set(100, 200, 10)).toArray().map(Math.round)).toEqual([150, -5, -300]);
  // Light is map data in the shader; the scene holds no lights.
  expect(meshes.map((mesh) => [mesh.material.constructor.name, material(mesh).transparent, material(mesh).depthWrite])).toEqual([
    ['MeshBasicMaterial', false, true], ['MeshBasicMaterial', false, true], ['MeshBasicMaterial', true, false],
    ['MeshBasicMaterial', true, false], ['MeshBasicMaterial', true, false], ['MeshBasicMaterial', true, false],
  ]);
  let lights = 0;
  mapRendered().traverse((object) => { if ((object as { isLight?: boolean }).isLight) lights += 1; });
  expect(lights).toBe(0);
  expect(material(meshes[0]!).side).toBe(FrontSide);
  expect(material(meshes[1]!).side).toBe(DoubleSide);
  // A cutout's edge covers samples of the multisampled target.
  expect([material(meshes[1]!).alphaTest, material(meshes[1]!).alphaToCoverage]).toEqual([0.5, true]);
  expect(meshes.filter((mesh) => material(mesh).alphaToCoverage)).toEqual([meshes[1]]);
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
    .toEqual([SRGBColorSpace, 4, false, RepeatWrapping, LinearMipmapLinearFilter, LinearFilter]);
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
  await show(controller, mapScene());
  const meshes = surfaceMeshes(mapRendered());
  const lit = compile(meshes[0]!);
  expect(lit.vertexShader).toContain('vMapUv = vec2(dot(uvRowU, vec3(MAP_UV, 1.0)), dot(uvRowV, vec3(MAP_UV, 1.0)));');
  expect(lit.vertexShader).not.toContain('#include <uv_vertex>');
  expect(lit.fragmentShader).toContain('texture2D(tintMask, vMapUv).r');
  expect([lit.uniforms['uvRowU']!.value.toArray(), lit.uniforms['uvRowV']!.value.toArray()]).toEqual([[0.2, 0, 2.25], [0, 0.8, 8.5]]);
  // Overlays are lifted past the grid's quantisation, blended ones twice as far.
  expect(lit.vertexShader).toContain('depthLift / length(mvPosition.xyz)');
  expect(lit.uniforms['depthLift']!.value).toBe(0);
  expect(compile(meshes[2]!).uniforms['depthLift']!.value).toBeCloseTo(2 * Math.hypot(2, 2, 0.5));
  expect((lit.uniforms['tintMask']!.value as DataTexture).format).toBe(RedFormat);
  // The sun is turned into world space with the map. Surfaces write linear light; the tonemap comes once, after blending.
  expect(lit.uniforms['sunDirection']!.value.toArray()).toEqual([0, 0.8, -0.6]);
  expect(lit.uniforms['sunColor']!.value).toEqual([3, 2, 1]);
  expect(lit.uniforms['toneRange']).toBeUndefined();
  expect(lit.fragmentShader).not.toMatch(/mapTonemap|toneCurve/);
  expect(lit.fragmentShader).toContain('#include <colorspace_fragment>');
  // Lit surfaces have the vertex normal; the modes that act on lit pixels have none. Only the opaque one fades by
  // its vertex alpha.
  const litDefines = { MAP_LIGHT_VERTEX: '', MAP_VERTEX_NORMAL: '' };
  expect(meshes.map((mesh) => material(mesh).defines)).toEqual([{ ...litDefines, MAP_VERTEX_FADE: '' }, litDefines, litDefines,
    {}, { MAP_MODULATE: '1.0' }, { MAP_MODULATE: '0.5' }]);
  // Its fog is a uniform: the fading additive and the mod2x overlay share programs with the rest.
  expect(meshes.map((mesh) => compile(mesh).uniforms['fogMode']!.value)).toEqual([0, 0, 0, 1, 0, 2]);
  expect(lit.vertexShader).toContain('vec3 transformed = mapPosition.xyz;');
  expect(lit.vertexShader).not.toContain('#include <begin_vertex>');
  expect(lit.vertexShader).toContain('vMapNormal = normalize(vec3(unfolded.x, unfolded.z, -unfolded.y));');
  expect(lit.fragmentShader).toContain('return normalize(gl_FrontFacing || keepBackNormals ? vMapNormal : -vMapNormal);');
  // Three's hard alpha test gives way to CS2's coverage from the sharpened edge.
  const cutout = compile(meshes[1]!).fragmentShader;
  expect(cutout).not.toContain('#include <alphatest_fragment>');
  expect(cutout).toContain('clamp((diffuseColor.a - alphaTest) / max(fwidth(diffuseColor.a), 1e-6) + 0.5, 0.0, 1.0)');
  expect(meshes[0]!.geometry.getAttribute('mapLight').array).toBeInstanceOf(Uint8Array);
  expect(meshes[3]!.geometry.getAttribute('mapLight')).toBeUndefined();
  // Coverage fades a factor to what leaves the light alone; mod2x's blend doubles, so that is a half.
  expect(compile(meshes[4]!).fragmentShader).toContain('outgoingLight = mix(vec3(MAP_MODULATE), modulated.rgb, modulated.a);');
  expect(compile(meshes[5]!).fragmentShader).toContain('modulated = mapFogMod2x(modulated);');
  // One source for all; Three keys the programs by their defines.
  expect(new Set(meshes.map((mesh) => material(mesh).customProgramCacheKey()))).toEqual(new Set(['map-scene']));
});

it('cuts every map material with one plane and releases the map it replaces', async () => {
  const controller = create();
  controller.setState(free);
  await show(controller, mapScene());
  const meshes = surfaceMeshes(mapRendered());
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
  const replacing = show(controller, mapScene());
  expect(disposed).toHaveBeenCalledTimes(13);
  await replacing;
  const replaced = surfaceMeshes(mapRendered());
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
    radius: null, start_tick: 90, end_tick: 200, active: true, masks_vision: false };
  controller.setState({ ...free, frames: [{ ...frames[0]!, projectiles: [projectile] }] });
  const smoke = () => rendered().children.some((object) => object.position.x === 10 && object.position.z === -20);
  const behind = () => gpu.clearColor.mock.lastCall![0] as string;
  frame();
  expect([behind(), smoke()]).toEqual(['000000', false]);
  await show(controller, mapScene());
  // The map's own clear is the sky, in its light.
  expect([behind(), smoke(), rendered().background]).toEqual(['ffffff', true, null]);
  gpu.clearColor.mockClear();
  controller.setState(state);
  frame();
  // First the whole canvas, then the recording aperture inside the target.
  expect(gpu.clearColor.mock.calls.flat()).toEqual(['000000', 'ffffff']);
  await show(controller, null);
  expect(behind()).toBe('000000');
});

const cube = { encoding: 'bc6h', sourceSize: 16, size: 8, mips: [new Uint8Array(384), new Uint8Array(96)] } as const;
const backdrop = { cube: 0, intensity: [1, 1, 1] as const, yaw: 90 };
const skyBox = { reference: [100, 0, 0], camera: { origin: [8, 8, 8], scale: 16 }, sunDirection: [1, 0, 0], sunColor: [5, 5, 5],
  gradient: null, origin: [-512, -512, -64], step: [0.5, 0.5, 0.5] } as const;
function skyScene(): MapScene {
  return { ...mapScene(), cubes: [cube], backdrop, sky: { ...skyBox, batches: [batch(0)] } };
}

it('takes no map whose textures the GPU cannot sample or whose light it cannot render, and says so', async () => {
  const lightmap = { irradiance: 2, shadow: 3, sunChannel: 0, uvScale: [1, 1] as const };
  const plain = mapScene();
  const lit: MapScene = { ...plain, lighting: { ...plain.lighting, lightmap },
    textures: [...plain.textures, { encoding: 'bc6h', mips: [level(4, 16)] }, { encoding: 'bc4', mips: [level(4, 8)] }] };
  const controller = create();
  controller.setState(free);
  // Each map needs only what its own textures are stored as.
  for (const [missing, map, drawable] of [
    [['EXT_texture_compression_rgtc'], plain, true],
    [['EXT_texture_compression_rgtc'], lit, false],
    [['EXT_texture_compression_bptc'], lit, false],
    [['EXT_texture_compression_bptc'], { ...plain, cubes: [cube], backdrop }, false],
    // A BC1 cube is read as sRGB.
    [['WEBGL_compressed_texture_s3tc_srgb'], { ...plain, cubes: [{ ...cube, encoding: 'bc1', mips: [new Uint8Array(192)] }], backdrop }, false],
    [['WEBGL_compressed_texture_s3tc_srgb'], plain, false],
    // mod2x reads its texture without decoding it.
    [['WEBGL_compressed_texture_s3tc'], plain, false],
    [['WEBGL_compressed_texture_astc'], lit, true],
    // Light is blended in half floats; either extension makes them a render target.
    [['EXT_color_buffer_float'], plain, true],
    [['EXT_color_buffer_half_float', 'EXT_color_buffer_float'], plain, false],
  ] as const) {
    gpu.unsupported.clear();
    for (const name of missing) gpu.unsupported.add(name);
    expect([missing, await show(controller, map)]).toEqual([missing, drawable]);
    expect(surfaceMeshes(mapRendered())).toHaveLength(drawable ? 6 : 0);
    expect(gpu.clearColor.mock.lastCall![0]).toBe(drawable ? 'ffffff' : '000000');
  }
  expect(controller.setMap(null)).toBe(true);
});

it('reads an absent second coordinate set as zero', async () => {
  const controller = create();
  controller.setState(free);
  await show(controller, { ...mapScene(), materials: [surface('opaque', { blend: { kind: 'decal', texture: 0, multiply: false } })],
    batches: [batch(0)] });
  expect((compile(surfaceMeshes(mapRendered())[0]!).uniforms['uv2Transform']!.value as Vector4).toArray()).toEqual([0, 0, 0, 0]);
});

/** Draws the next frame again, as a change would. */
function redraw(controller: Scene3DRenderer) {
  controller.setPresentationHeld(true);
  controller.setPresentationHeld(false);
  frame();
}

it('draws the sky and the map in linear light, tonemaps them once, then draws the overlays', async () => {
  const passes: string[] = [];
  const controller = create(vi.fn(() => passes.push('presented')));
  await show(controller, skyScene());
  passes.length = 0;
  gpu.clear.mockImplementation(() => passes.push('clear'));
  gpu.clearDepth.mockImplementation(() => passes.push('depth'));
  let bound: WebGLRenderTarget | null = null;
  gpu.target.mockImplementation((target: WebGLRenderTarget | null) => { bound = target; passes.push(target === null ? 'canvas' : 'target'); });
  // A target pass is marked by whether Three then resolves its depth.
  const resolved = () => (bound === null ? '' : bound.resolveDepthBuffer ? '+depth' : '-depth');
  gpu.render.mockImplementation((scene: Scene, camera: Camera) => passes.push((camera instanceof OrthographicCamera ? 'post'
    : 'far' in camera && camera.far === 56_756 ? 'sky' : surfaceMeshes(scene).length > 0 ? 'map' : 'overlays') + resolved()));
  redraw(controller);
  // The leading clear is the letterbox of the 16:9 aperture.
  expect(passes).toEqual(['clear', 'canvas', 'target', 'clear', 'sky-depth', 'depth', 'map+depth', 'canvas', 'post', 'overlays', 'presented']);
  const [[behind, skyCamera], [, camera]] = gpu.render.mock.calls.slice(frameStart) as [[Scene, PerspectiveCamera], [Scene, PerspectiveCamera]];
  // The pose at Source (-32, 0, 64), from the reference, a sixteenth as far, at the sky camera.
  expect(skyCamera.position.toArray()).toEqual([-132 / 16 + 8, 64 / 16 + 8, -8]);
  expect(skyCamera.quaternion.toArray()).toEqual(camera.quaternion.toArray());
  expect([skyCamera.fov, skyCamera.aspect, skyCamera.near]).toEqual([camera.fov, camera.aspect, 2]);
  const sky = surfaceMeshes(behind);
  expect(sky).toHaveLength(1);
  // The cutaway does not cut the backdrop, whose plane never cuts, and the skybox has its own sun.
  expect(material(sky[0]!).clippingPlanes!.map((plane) => plane.constant)).toEqual([1e7]);
  expect(compile(sky[0]!).uniforms['sunColor']!.value).toEqual([5, 5, 5]);
  const backdrop = behind.children[0] as Mesh;
  expect(backdrop.renderOrder).toBeLessThan(-1e9);
  const uniforms = (backdrop.material as ShaderMaterial).uniforms;
  expect((backdrop.material as ShaderMaterial).fragmentShader).not.toMatch(/mapTonemap|toneCurve/);
  const faces = (uniforms['skyCube']!.value as Texture<{ mipmaps: unknown[] }[]>).image;
  expect(faces.map((face) => face.mipmaps.length)).toEqual([2, 2, 2, 2, 2, 2]);
  expect((uniforms['skyYaw']!.value as number[])[1]).toBe(1);

  // A multisampled half-float target of the drawing buffer's size, drawn in the canvas's aperture.
  // The other target, of one pixel, only ever takes the first draws of a staged map.
  const target = gpu.target.mock.calls.map(([value]) => value as WebGLRenderTarget | null).find((value) => value !== null && value.width > 1)!;
  expect([target.width, target.height, target.samples, target.texture.type]).toEqual([800, 600, 4, HalfFloatType]);
  expect([target.viewport.toArray(), target.scissor.toArray(), target.scissorTest]).toEqual([[0, 75, 800, 450], [0, 75, 800, 450], true]);
  expect(target.depthTexture).toBeInstanceOf(DepthTexture);
  // The post pass reads it with the map's curve and hands its depth on to the overlays.
  const [postScene, postCamera] = drawn().find(([, value]) => value instanceof OrthographicCamera)!;
  expect(postCamera).toBeInstanceOf(OrthographicCamera);
  const post = (postScene.children[0] as Mesh).material as ShaderMaterial;
  const curve = tonemapCurve(skyScene().post.tonemap);
  expect((post.uniforms['toneCurve']!.value as Vector4).toArray()).toEqual([curve.p, curve.q, curve.r, curve.s]);
  expect((post.uniforms['toneRange']!.value as Vector4).toArray()).toEqual([curve.u, 2, 4, curve.gain]);
  expect([post.uniforms['sceneColor']!.value, post.uniforms['sceneDepth']!.value]).toEqual([target.texture, target.depthTexture]);
  expect([post.depthTest, post.depthFunc, post.depthWrite, post.transparent]).toEqual([true, AlwaysDepth, true, false]);
  // VRF's order: exposure, curve, encode, then the dither; the depth of the same texel.
  const shader = post.fragmentShader;
  const order = ['* toneRange.y', 'toneCurveOf(exposed)', '#include <colorspace_fragment>', 'dither(gl_FragColor.rgb)'].map((step) => shader.indexOf(step));
  expect(order.every((at, index) => at > 0 && (index === 0 || at > order[index - 1]!))).toBe(true);
  expect(shader).toContain('gl_FragDepth = texelFetch(sceneDepth, texel, 0).r;');
});

it('blooms the light of the map in a quarter-resolution chain and grades the encoded colour, as CS2 does', async () => {
  const bloom = { strengths: [0.2, 0.4, 0.1] as const, threshold: 1, thresholdWidth: 2,
    blurTints: [[1, 1, 1], [2, 2, 2], [3, 3, 3], [4, 4, 4], [5, 5, 5]] as const };
  const texels = new Uint8Array(32);
  const plain = mapScene();
  const graded: MapScene = { ...plain, post: { ...plain.post, bloom, colorCorrection: { size: 2, texels } } };
  const controller = create();
  // Linked with the rest: the post pass, then the bloom's five programs bound to one of its levels.
  expect(controller.setMap(graded)).toBe(true);
  const [bloomScene] = gpu.compile.mock.calls.at(-1) as [Scene];
  expect(bloomScene.children).toHaveLength(5);
  await vi.waitFor(() => {
    frame();
    expect(drawn()).not.toHaveLength(0);
  });
  const targets: (WebGLRenderTarget | null)[] = [];
  gpu.target.mockImplementation((target: WebGLRenderTarget | null) => targets.push(target));
  // The passes share one triangle and swap its material.
  const passes: ShaderMaterial[] = [];
  gpu.render.mockImplementation((scene: Scene, camera: Camera) => {
    if (camera instanceof OrthographicCamera) passes.push((scene.children[0] as Mesh).material as ShaderMaterial);
  });
  redraw(controller);
  // Threshold, three halvings, two blurs a level, three sums up, then the post pass.
  expect(passes).toHaveLength(1 + 3 + 8 + 3 + 1);
  const levels = targets.filter((target) => target !== null && target.samples === 0);
  expect(levels).toHaveLength(15);
  expect(levels.every((target) => target!.texture.type === HalfFloatType && !target!.depthBuffer)).toBe(true);
  // A quarter of the 800x600 drawing buffer, halving; the 800x450 aperture fills them from their origin.
  for (const target of levels.slice(0, 2)) {
    expect([target!.width, target!.height, target!.viewport.toArray()]).toEqual([200, 150, [0, 0, 200, 112]]);
  }
  expect(levels.at(-2)!.viewport.toArray()).toEqual([0, 0, 100, 56]);
  const [thresholdPass] = passes as [ShaderMaterial];
  expect((thresholdPass.uniforms['aperture']!.value as Vector4).toArray()).toEqual([0, 75, 800, 450]);
  // 1 / width, -threshold / width, the largest strength, and the exposure bias without the curve's factor.
  expect((thresholdPass.uniforms['threshold']!.value as Vector4).toArray()).toEqual([0.5, -0.5, 0.4, 2 / 2.8]);
  // The last sum: a box of the level below plus the first level, tinted by the first two weights.
  const last = passes.at(-2)!;
  expect([last.defines['TENT'], (last.uniforms['levelTint']!.value as Vector3).toArray(), last.uniforms['level']!.value])
    .toEqual([undefined, [3, 3, 3], levels[0]!.texture]);
  const post = passes.at(-1)!;
  expect([post.uniforms['bloomOn']!.value, post.uniforms['bloomColor']!.value]).toEqual([true, levels.at(-1)!.texture]);
  const mix = (post.uniforms['bloomMix']!.value as Vector4).toArray();
  [0.9, 2.8 * 0.75, 2 / 2.8, 1].forEach((expected, index) => expect(mix[index]).toBeCloseTo(expected, 6));
  // A canvas pixel's place in the first level: a quarter of its offset from the aperture's origin.
  expect((post.uniforms['bloomPlace']!.value as Vector4).toArray()).toEqual([0.25 / 200, 0.25 / 150, -0, -0.25 * 75 / 150]);
  expect((post.uniforms['bloomClamp']!.value as Vector2).toArray()).toEqual([199.5 / 200, 111.5 / 150]);
  const grade = post.uniforms['grade']!.value as Data3DTexture;
  expect([grade.image, grade.minFilter, grade.wrapR, grade.colorSpace]).toEqual([{ data: texels, width: 2, height: 2, depth: 2 }, LinearFilter, ClampToEdgeWrapping, NoColorSpace]);
  expect((post.uniforms['gradeRange']!.value as Vector3).toArray()).toEqual([0.5, 0.25, 1]);
  // VRF's order: bloom and the vignette before the curve, the encode, screened bloom, the table, the dither.
  const order = ['exposed * bloomMix.x', 'exposed = vignette(exposed)', 'toneCurveOf(exposed)', '#include <colorspace_fragment>',
    'bloom * exposure * bloomMix.z', 'textureLod(grade', 'dither(gl_FragColor.rgb)'].map((step) => post.fragmentShader.indexOf(step));
  expect(order.every((at, index) => at > 0 && (index === 0 || at > order[index - 1]!))).toBe(true);

  // A map without bloom or a table draws neither, and frees the chain.
  const freed = vi.fn();
  levels[0]!.addEventListener('dispose', freed);
  passes.length = 0;
  await show(controller, plain);
  passes.length = 0;
  redraw(controller);
  expect(passes).toEqual([post]);
  expect(freed).toHaveBeenCalled();
  expect([post.uniforms['bloomOn']!.value, post.uniforms['grade']!.value, (post.uniforms['gradeRange']!.value as Vector3).z]).toEqual([false, null, 0]);
  // Too small an aperture to bloom: a quarter of it under 16 texels.
  await show(controller, graded);
  resize([{ contentRect: { width: 60, height: 40 } }]);
  passes.length = 0;
  redraw(controller);
  expect(passes).toEqual([post]);
  expect(post.uniforms['bloomOn']!.value).toBe(false);
});

it('meters the scene for CS2 eye adaptation before the bloom and darkens the corners by the vignette', async () => {
  const bloom = { strengths: [0.2, 0.4, 0.1] as const, threshold: 1, thresholdWidth: 2,
    blurTints: [[1, 1, 1], [2, 2, 2], [3, 3, 3], [4, 4, 4], [5, 5, 5]] as const };
  const plain = mapScene();
  const adapted: MapScene = { ...plain, post: { ...plain.post, bloom,
    exposure: { min: 1, max: 0.85, compensation: 2 },
    vignette: { center: [0.25, 0], radius: 0.5, feather: 1, exponent: 2, scale: 0.5, tint: [1, 0.5, 0.25] } } };
  const controller = create();
  const linkedTo: (WebGLRenderTarget | null)[] = [];
  gpu.target.mockImplementation((target: WebGLRenderTarget | null) => linkedTo.push(target));
  expect(controller.setMap(adapted)).toBe(true);
  // The meter links bound to its own target: one channel of half floats, with every level down to one texel.
  const meterTarget = linkedTo.find((target) => target?.texture.format === RedFormat)!;
  expect([meterTarget.width, meterTarget.height, meterTarget.texture.type, meterTarget.texture.generateMipmaps, meterTarget.depthBuffer])
    .toEqual([64, 64, HalfFloatType, true, false]);
  await vi.waitFor(() => {
    frame();
    expect(drawn()).not.toHaveLength(0);
  });
  const targets: (WebGLRenderTarget | null)[] = [];
  gpu.target.mockImplementation((target: WebGLRenderTarget | null) => targets.push(target));
  const passes: ShaderMaterial[] = [];
  gpu.render.mockImplementation((scene: Scene, camera: Camera) => {
    if (camera instanceof OrthographicCamera) passes.push((scene.children[0] as Mesh).material as ShaderMaterial);
  });
  redraw(controller);
  // The meter first, of this very frame; then the bloom, which thresholds by the exposure; then the post pass.
  expect(passes).toHaveLength(1 + 1 + 3 + 8 + 3 + 1);
  expect(targets.find((target) => target !== null && target.samples === 0)).toBe(meterTarget);
  const [meter, threshold] = passes as [ShaderMaterial, ShaderMaterial];
  const post = passes.at(-1)!;
  const scene = post.uniforms['sceneColor']!.value as Texture;
  expect([meter.uniforms['sceneColor']!.value, (meter.uniforms['aperture']!.value as Vector4).toArray()]).toEqual([scene, [0, 75, 800, 450]]);
  for (const reader of [threshold, post]) {
    expect(reader.uniforms['meter']!.value).toBe(meterTarget.texture);
    expect((reader.uniforms['exposureRange']!.value as Vector4).toArray()).toEqual([1, 0.85, 2, 1]);
    expect(reader.defines['METER_LEVEL']).toBe('6');
  }
  // The vignette in the aperture, its feather added to its radius.
  expect((post.uniforms['aperture']!.value as Vector4).toArray()).toEqual([0, 75, 800, 450]);
  expect((post.uniforms['vignetteShape']!.value as Vector4).toArray()).toEqual([0.25, 0, 0.5, 1.5]);
  expect((post.uniforms['vignetteTint']!.value as Vector4).toArray()).toEqual([1, 0.5, 0.25, 2]);
  expect(post.uniforms['vignetteScale']!.value).toBe(0.5);
  const order = ['float exposure = mapExposure();', 'exposed = vignette(exposed)', 'toneCurveOf(exposed)']
    .map((step) => post.fragmentShader.indexOf(step));
  expect(order.every((at, index) => at > 0 && (index === 0 || at > order[index - 1]!))).toBe(true);

  // Without eye adaptation nothing is metered and the exposure is one; without a vignette none is drawn.
  await show(controller, plain);
  passes.length = 0;
  redraw(controller);
  expect(passes).toEqual([post]);
  expect((post.uniforms['exposureRange']!.value as Vector4).toArray()).toEqual([1, 1, 1, 0]);
  expect((post.uniforms['vignetteShape']!.value as Vector4).z).toBe(0);
});

it('draws a sky cube without a 3D skybox, and one pass into the target without either', async () => {
  const controller = create();
  controller.setState(free);
  await show(controller, { ...skyScene(), sky: null });
  expect(drawn()).toHaveLength(4);
  expect(drawn()[0]![1].position.toArray()).toEqual([0, 0, 0]);
  expect(gpu.clearDepth).toHaveBeenCalledTimes(1);
  await show(controller, mapScene());
  expect(drawn()).toHaveLength(3);
  expect(gpu.clearDepth).toHaveBeenCalledTimes(1);
});

it('readies a map off the critical path and keeps the last frame until it is drawn complete', async () => {
  const presented = vi.fn();
  const controller = create(presented);
  controller.setState(free);
  frame();
  expect(presented).toHaveBeenCalledTimes(1);
  const linking: (() => void)[] = [];
  gpu.compile.mockImplementation(() => new Promise<void>((resolve) => { linking.push(resolve); }));
  let bound: WebGLRenderTarget | null = null;
  gpu.target.mockClear();
  gpu.target.mockImplementation((target: WebGLRenderTarget | null) => { bound = target; });
  const warmed: Mesh[][] = [];
  const everyMesh = (scene: Object3D) => {
    const meshes: Mesh[] = [];
    scene.traverse((object) => { if (object instanceof Mesh) meshes.push(object); });
    return meshes;
  };
  gpu.render.mockImplementation((scene: Scene) => {
    if (bound !== null && bound.width === 1) warmed.push(everyMesh(scene).filter((mesh) => mesh.visible && !mesh.frustumCulled));
  });
  expect(controller.setMap(skyScene())).toBe(true);
  // Map and skybox link for a linear target, the post pass for the canvas.
  expect(gpu.compile).toHaveBeenCalledTimes(3);
  const [[root], [sky]] = gpu.compile.mock.calls as [[Object3D], [Scene]];
  expect(gpu.target.mock.calls.slice(0, 2).map(([target]) => (target as WebGLRenderTarget | null)?.texture.type ?? null))
    .toEqual([HalfFloatType, null]);
  expect(gpu.target.mock.invocationCallOrder[0]).toBeLessThan(gpu.compile.mock.invocationCallOrder[0]!);
  // Nothing is drawn while the programs link: the slot keeps its last image.
  controller.setState({ ...free, tick: 101 });
  for (let index = 0; index < 3; index += 1) frame();
  expect([presented.mock.calls.length, gpu.size.mock.calls.length]).toEqual([1, 1]);
  for (const resolve of linking) resolve();
  await vi.waitFor(() => {
    frame();
    expect(presented).toHaveBeenCalledTimes(2);
  });
  // Every mesh was drawn once on its own beforehand, so that the first frame uploads and builds nothing.
  const meshes = [...everyMesh(root), ...everyMesh(sky)];
  expect(warmed.every((group) => group.length === 1)).toBe(true);
  expect(new Set(warmed.flat())).toEqual(new Set(meshes));
  // The backdrop, which surrounds every camera, is never culled.
  expect(meshes.map((mesh) => [mesh.visible, mesh.frustumCulled])).toEqual(meshes.map((mesh) => [true, mesh.renderOrder > -1e9]));
});

it('reports each program that did not link once where Three does not check them at their first draw', async () => {
  const error = vi.spyOn(console, 'error').mockImplementation(() => {});
  const broken = {};
  gpu.programs.push({ program: {}, cacheKey: 'basic,MAP_LIGHTS' }, { program: broken, cacheKey: 'basic,MAP_WATER' });
  gpu.linkFailed.add(broken);
  const controller = create();
  controller.setState(free);
  (controller as unknown as { renderer: { debug: { checkShaderErrors: boolean } } }).renderer.debug.checkShaderErrors = false;
  await show(controller, mapScene());
  await show(controller, { ...mapScene(), batches: [batch(0)] });
  expect(error).toHaveBeenCalledTimes(1);
  expect(error.mock.calls[0]![0]).toMatch(/did not link \(basic,MAP_WATER\): ERROR: 0:7/);
  error.mockRestore();
});

it('drops a map that is replaced while it is readied', async () => {
  const controller = create();
  controller.setState(free);
  const linking: (() => void)[] = [];
  gpu.compile.mockImplementation(() => new Promise<void>((resolve) => { linking.push(resolve); }));
  controller.setMap(mapScene());
  const [[first]] = gpu.compile.mock.calls as [[Object3D]];
  const released = vi.fn();
  for (const mesh of surfaceMeshes(first)) material(mesh).addEventListener('dispose', released);
  gpu.compile.mockResolvedValue(undefined);
  const replacement = { ...mapScene(), batches: [batch(0)] };
  const showing = show(controller, replacement);
  expect(released).toHaveBeenCalledTimes(6);
  await showing;
  for (const resolve of linking) resolve();
  await new Promise((resolve) => { setTimeout(resolve, 20); });
  redraw(controller);
  expect(surfaceMeshes(mapRendered())).toHaveLength(1);
  expect(first.parent).toBeNull();
});

it('drops a map replaced during a warm-up that never yields', async () => {
  const controller = create();
  controller.setState(free);
  const first = mapScene();
  const replacement = { ...mapScene(), batches: [batch(0)] };
  let replaced = false;
  gpu.render.mockImplementation(() => {
    if (replaced) return;
    replaced = true;
    controller.setMap(replacement);
  });
  controller.setMap(first);
  const [[root]] = gpu.compile.mock.calls as [[Object3D]];
  await vi.waitFor(() => { expect(replaced).toBe(true); });
  gpu.render.mockImplementation(() => {});
  await vi.waitFor(() => {
    frame();
    expect(surfaceMeshes(mapRendered())).toHaveLength(1);
  });
  expect(root.parent).toBeNull();
});

it('lets go of a map being readied when the context is lost, whose programs never report linked', () => {
  const lost = vi.fn();
  const canvas = document.createElement('canvas');
  const controller = new Scene3DRenderer(canvas, vi.fn(), lost, vi.fn());
  controllers.push(controller);
  gpu.compile.mockReturnValue(new Promise(() => {}));
  controller.setMap(mapScene());
  const [[root]] = gpu.compile.mock.calls as [[Object3D]];
  const released = vi.fn();
  for (const mesh of surfaceMeshes(root)) material(mesh).addEventListener('dispose', released);
  const [post] = gpu.compile.mock.calls.at(-1) as [Scene];
  ((post.children[0] as Mesh).material as ShaderMaterial).addEventListener('dispose', released);
  canvas.dispatchEvent(new Event('webglcontextlost', { cancelable: true }));
  expect([released.mock.calls.length, lost.mock.calls.length]).toEqual([7, 1]);
  // A map that arrives afterwards waits on nothing.
  gpu.compile.mockClear();
  controller.setMap(mapScene());
  expect(gpu.compile).not.toHaveBeenCalled();
});

const WATER = { waves: 0, debris: null, depth: 40, maxDepth: 1, fogColor: [1, 1, 1], fogStrength: 1, decayColor: [1, 1, 1], decayStrength: 1,
    fogShadowStrength: 0, darkening: 1, waveScale: [24, 16], direction: 1.5, speed: 0.8, iterations: 3, frequencyWeights: [0.1, 0.2, 0.3],
    phaseOffset: 0.4, sharpness: 0.5, normalStrength: 1, roughness: [0.2, 0.8], debrisRange: [0, 1], debrisScale: 200, debrisSharpness: 10,
    debrisReflectance: 0, debrisTint: [1, 1, 1], reflectance: 0.1, fresnelExponent: 5, specularPower: 300, specularNormalMultiple: 2,
    bloomBoostStrength: 100, bloomBoostThreshold: 0.7, reflectionType: 0, simpleSkyReflection: [0.5, 0.5, 0.5], environmentBrightness: 1, glossiness: 0.75, reflectionDistance: 0.5, capture: null } satisfies MapWater;

it('moves animated surfaces from the owner\'s tick only, before the frame is drawn', async () => {
  const water = WATER;
  const map = { ...mapScene(), materials: [surface('opaque', { scroll: [0.25, 0] }), surface('blend', { texture: null, water })],
    batches: [batch(0), batch(1)] };
  const controller = create();
  let tick = 0;
  controller.setState({ ...free, readTick: () => tick });
  await show(controller, map);
  const [scrolled, pool] = surfaceMeshes(mapRendered());
  const offset = compile(scrolled!).uniforms['uvRowU']!.value as Vector3;
  const waves = compile(pool!).uniforms['waveOffset']!.value as Float32Array;
  // Over the overlays, under other transparent effects.
  expect(pool!.renderOrder).toBe(-0.5);
  expect(material(pool!).depthWrite).toBe(false);
  // Premultiplied linear light: what lies behind keeps its share.
  expect([material(pool!).blending, material(pool!).blendSrc, material(pool!).blendDst]).toEqual([CustomBlending, OneFactor, OneMinusSrcAlphaFactor]);
  expect(compile(pool!).fragmentShader).toContain('return vec4(mapFog(colour, 1.0 - keep), 1.0 - keep);');
  expect([offset.z, Array.from(waves)]).toEqual([2.25, [0, 0, 0, 0, 0, 0, 0, 0]]);
  const drawn: number[] = [];
  gpu.render.mockImplementation((scene: Scene) => { if (surfaceMeshes(scene).length > 0) drawn.push(offset.z); });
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

it('fogs the map and its skybox each in its own space, and reflects water as its type asks', async () => {
  const fogCube = { encoding: 'bc1', sourceSize: 32, size: 8, mips: [new Uint8Array(192), new Uint8Array(48)] } as const;
  const gradient = { start: 100, end: 1100, exponent: 1.5, heightStart: 600, heightEnd: -200, heightExponent: 2, color: [0.5, 0.5, 0.5],
    opacity: 0.4 } as const;
  const cubemap = { start: 200, end: 4200, exponent: 2, heightStart: 0, heightEnd: 0, heightExponent: 0, lodBias: 0.5, opacity: 0.75,
    brightness: 2, yaw: 90, cube: 1 };
  const capture = { cube: 0, origin: [0, 0, 0], rotation: [[1, 0, 0], [0, 1, 0], [0, 0, 1]], mins: [-1, -1, -1], maxs: [1, 1, 1],
    normalization: [0, 0, 0, 1] } as const;
  const pool = (reflectionType: 0 | 1, reflected: typeof capture | null) =>
    surface('blend', { texture: null, water: { ...WATER, reflectionType, capture: reflected } });
  const sky = skyScene();
  const map: MapScene = {
    ...sky, cubes: [cube, fogCube], fog: { gradient, cubemap },
    materials: [surface('opaque'), pool(1, capture), pool(0, null), pool(1, null), surface('additive', { fog: 'fade', unlit: true }),
      surface('additive', { unlit: true }), surface('blend', { fog: 'glass' }), surface('mod2x', { unlit: true })],
    batches: [batch(0), batch(1), batch(2), batch(3), batch(4, true, null, null), batch(5, true, null, null), batch(6, true, null, null),
      batch(7, true, null, null)],
    sky: { ...sky.sky!, gradient: { ...gradient, start: 10 }, batches: [batch(3)] },
  };
  const controller = create();
  controller.setState(free);
  await show(controller, map);
  const meshes = surfaceMeshes(mapRendered());
  const [opaque, captured, flat, dark, additive, tintedAdditive, glass, decal] = meshes.map(compile);
  // Measured in map units; the height term is zero at -200 and grows upwards.
  expect(opaque!.uniforms['fogSpace']!.value).toEqual([1, 0]);
  expect(opaque!.uniforms['fogGradient']!.value).toEqual([1 / 1000, -0.1, 1 / 800, 0.25]);
  expect(opaque!.uniforms['fogGradientShape']!.value).toEqual([1.5, 2, 0.4, 100]);
  expect(opaque!.uniforms['fogCubeDistance']!.value).toEqual([-0.05, 1 / 4000, 2, 0.5]);
  // No height range leaves the height term one.
  expect(opaque!.uniforms['fogCubeHeight']!.value).toEqual([1, 0, 0, 0]);
  // Turned a quarter; read from the 8 texel level of the 32 texel texture, two levels above the shipped ones.
  const [cos, sin, blurriest, skipped] = opaque!.uniforms['fogCubeLevels']!.value as number[];
  expect([Math.abs(cos!) < 1e-12, sin, blurriest, skipped]).toEqual([true, 1, 2, 2]);
  const texture = opaque!.uniforms['fogCube']!.value as CompressedTexture;
  expect([texture.format, texture.colorSpace]).toEqual([RGB_S3TC_DXT1_Format, SRGBColorSpace]);
  expect(opaque!.fragmentShader).toContain('outgoingLight = mapFog(outgoingLight, 1.0);');
  // Each shader picks its fog, by a uniform: an additive complex fades, an additive overlay takes the fog's colour,
  // glass dims the light through it, and a decal's sRGB factor is tinted in linear light.
  expect([additive, tintedAdditive, glass, decal].map((shader) => shader!.uniforms['fogMode']!.value)).toEqual([1, 0, 4, 0]);
  expect(additive!.fragmentShader).toContain('diffuseColor.a *= mapFogAttenuation();');
  expect(tintedAdditive!.fragmentShader).toContain('outgoingLight = mapFog(outgoingLight, 1.0);');
  expect(glass!.fragmentShader).toContain('outgoingLight = mix(mapFog(dust, 1.0), dust, diffuseColor.a) / glassCoverage;');
  expect(material(meshes[7]!).defines).toEqual({ MAP_MODULATE: '0.5' });
  expect(decal!.fragmentShader).toContain('sRGBTransferOETF(vec4(mapFog(sRGBTransferEOTF(vec4(modulated.rgb, 1.0)).rgb, 1.0), 1.0)).rgb');

  // The environment map, a flat colour, and nothing where none covers the water.
  const defined = (index: number, name: string) => name in material(meshes[index]!).defines!;
  const reflections = [captured, flat, dark].map((compiled, index) => [
    defined(index + 1, 'MAP_WATER_CAPTURE'), defined(index + 1, 'MAP_WATER_REFLECTION'),
    (compiled!.uniforms['waterReflection']!.value as Vector4).toArray(),
  ]);
  expect(reflections).toEqual([[true, false, [0, 0, 0, 1]], [false, false, [0.5, 0.5, 0.5, 1]], [false, false, [0, 0, 0, 1]]]);
  expect((captured!.uniforms['captureLevels']!.value as Vector4).toArray()).toEqual([0.25, 0.5, 1, 1]);
  expect((captured!.uniforms['captureCube']!.value as Texture<unknown[]>).image).toHaveLength(6);

  // The skybox: its own gradient, measured in its own units, and its water reflects the sky cube.
  const [skyMesh] = surfaceMeshes(drawn()[0]![0]);
  const skyPool = compile(skyMesh!);
  expect(skyPool.uniforms['fogSpace']!.value).toEqual([16, -128]);
  expect((skyPool.uniforms['fogGradientShape']!.value as number[])[3]).toBe(10);
  expect(skyPool.uniforms['fogCube']!.value).toBe(texture);
  expect(Object.keys(material(skyMesh!).defines!)).toContain('MAP_WATER_REFLECTION');
  expect(Object.keys(material(skyMesh!).defines!)).not.toContain('MAP_WATER_CAPTURE');
});
