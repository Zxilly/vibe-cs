import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import {
  AdditiveBlending, CustomBlending, DoubleSide, DstColorFactor, FrontSide, LinearFilter,
  LinearMipmapLinearFilter, NoColorSpace, OneFactor, RedFormat, RepeatWrapping, RGB_S3TC_DXT1_Format, ShaderLib,
  SRGBColorSpace, SrcColorFactor, ZeroFactor,
  type Color, type CompressedTexture, type DataTexture, type Mesh, type MeshBasicMaterial, type Object3D,
  type PerspectiveCamera, type Scene, type Texture, type Vector4, type WebGLProgramParametersWithUniforms, type WebGLRenderer,
} from 'three';

import type { MapAlphaMode, MapScene, MapWater } from '../../data/mapSceneBinary';
import type { CameraSample, ReplayFrameRecord } from '../../shared/desktop/dto';
import { Scene3DRenderer } from './Scene3DRenderer';
import type { Scene3DState } from './types';

// Keep the real scene graph, camera projection and OrbitControls. Only the GPU
// boundary is replaced; the browser acceptance separately exercises WebGL.
const gpu = vi.hoisted(() => ({ render: vi.fn(), viewport: vi.fn(), size: vi.fn(), dispose: vi.fn(), lose: vi.fn(), clearColor: vi.fn(),
  clear: vi.fn(), clearDepth: vi.fn(), unsupported: new Set<string>() }));
vi.mock('three', async (original) => ({
  ...await original<typeof import('three')>(),
  WebGLRenderer: class {
    setPixelRatio() {}
    extensions = { has: (name: string) => !gpu.unsupported.has(name) };
    setSize = gpu.size;
    setViewport = gpu.viewport;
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
  gpu.unsupported.clear();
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

const level = (width: number, bytes: number) => ({ width, height: width, data: new Uint8Array(bytes) });
const surface = (alpha: MapAlphaMode, extra = {}) => ({ texture: 0, tintMask: null, alpha, alphaCutoff: alpha === 'cutout' ? 0.5 : 0,
  opacity: 0.5, twoSided: false, uvScale: [2, 4] as const, uvOffset: [0.25, 0.5] as const,
  unlit: alpha === 'additive' || alpha === 'multiply' || alpha === 'mod2x', scroll: [0, 0] as const,
  animation: null, blend: null, water: null, ...extra });
const batch = (index: number, overlay = false, tints: Uint8Array | null = null, light: Uint8Array | null = new Uint8Array(12)) => ({
  material: index, overlay, order: overlay ? index : 0,
  uvOrigin: [1, 2] as const, uvStep: [0.1, 0.2] as const, positions: new Uint16Array([0, 0, 0, 100, 0, 0, 0, 200, 10]),
  uvs: new Uint16Array(6), uvs2: null, tints, paint: null, colors: null, lightmapUvs: null, light,
  indices: new Uint16Array([0, 1, 2]) });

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
    lighting: { sunDirection: [0, 0.6, 0.8], sunColor: [3, 2, 1], lightmap: null,
      tonemap: { scale: 2, shoulder: 0.15, linearStrength: 0.5, linearAngle: 0.1, toeStrength: 0.2, toeNum: 0.02, toeDen: 0.3, white: 4 } },
    sky: null, backdrop: null,
  };
}

function mapMeshes(scene: Scene): Mesh[] {
  const meshes: Mesh[] = [];
  scene.traverse((object) => {
    if ((object as Mesh).isMesh && (object as Mesh).geometry.getAttribute('tint') !== undefined) meshes.push(object as Mesh);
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

it('layers depth-writing and blended overlays by their order', () => {
  const controller = create();
  const map = mapScene();
  const [blended, cutout] = [map.batches[2]!, map.batches[1]!];
  controller.setState(free);
  controller.setMap({ ...map, batches: [{ ...blended, order: 0 }, { ...cutout, overlay: true, order: 1 }] });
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
  frame();
  const [soft, hard] = mapMeshes(rendered());
  expect(soft!.renderOrder).toBeGreaterThan(hard!.renderOrder);
});

it('builds textured meshes over the shared arrays with a material per alpha mode', () => {
  const controller = create();
  const map = mapScene();
  controller.setState(free);
  controller.setMap(map);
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
  expect(colour.mipmaps!.map((mip) => mip.width)).toEqual([16, 8, 4]);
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

it('patches the installed Three shaders for UVs, light, tint masks and modulation', () => {
  const controller = create();
  controller.setState(free);
  controller.setMap(mapScene());
  frame();
  const meshes = mapMeshes(rendered());
  const lit = compile(meshes[0]!);
  expect(lit.vertexShader).toContain('vMapUv = MAP_UV * uvTransform.xy + uvTransform.zw;');
  expect(lit.vertexShader).not.toContain('#include <uv_vertex>');
  expect(lit.fragmentShader).toContain('texture2D(tintMask, vMapUv).r');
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
    { MAP_LIGHT_VERTEX: '' }, { MAP_LIGHT_VERTEX: '' }, { MAP_LIGHT_VERTEX: '' }, {}, { MAP_MODULATE: '1.0' }, { MAP_MODULATE: '0.5' },
  ]);
  expect(meshes[0]!.geometry.getAttribute('mapLight').array).toBeInstanceOf(Uint8Array);
  expect(meshes[3]!.geometry.getAttribute('mapLight')).toBeUndefined();
  expect(compile(meshes[4]!).fragmentShader).toContain('mix(vec3(MAP_MODULATE), outgoingLight, diffuseColor.a)');
  // The doubled factor is encoded like any light factor, then halved for the blend.
  expect(compile(meshes[5]!).fragmentShader).toContain('gl_FragColor.rgb *= 2.0;\n#include <colorspace_fragment>\ngl_FragColor.rgb *= 0.5;');
  // One source for all; Three keys the programs by their defines.
  expect(new Set(meshes.map((mesh) => material(mesh).customProgramCacheKey()))).toEqual(new Set(['map-scene']));
});

it('cuts every map material with one plane and releases the map it replaces', () => {
  const controller = create();
  controller.setState(free);
  controller.setMap(mapScene());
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

it('shows sky and utilities only with a map, and keeps the letterbox dark', () => {
  const controller = create();
  const projectile = { id: 'smoke', kind: 'smoke', owner_id: 'target', phase: 'flying' as const, position: [10, 20, 30] as [number, number, number],
    radius: null, start_tick: 90, end_tick: 200, active: true, masks_vision: false };
  controller.setState({ ...free, frames: [{ ...frames[0]!, projectiles: [projectile] }] });
  const smoke = () => rendered().children.some((object) => object.position.x === 10 && object.position.z === -20);
  const behind = () => gpu.clearColor.mock.lastCall![0] as string;
  frame();
  expect([behind(), smoke()]).toEqual(['000000', false]);
  controller.setMap(mapScene());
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

const cube = { size: 8, mips: [new Uint8Array(384), new Uint8Array(96)], intensity: [1, 1, 1] as const, yaw: 90 };
function skyScene(): MapScene {
  return { ...mapScene(), backdrop: cube, sky: { reference: [100, 0, 0], camera: { origin: [8, 8, 8], scale: 16 },
    sunDirection: [1, 0, 0], sunColor: [5, 5, 5], origin: [-512, -512, -64], step: [0.5, 0.5, 0.5], batches: [batch(0)] } };
}

it('takes no map whose textures the GPU cannot sample, and says so', () => {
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
    gpu.unsupported.add(missing);
    expect([missing, controller.setMap(map)]).toEqual([missing, drawable]);
    frame();
    expect(mapMeshes(rendered())).toHaveLength(drawable ? 6 : 0);
    expect(gpu.clearColor.mock.lastCall![0]).toBe(drawable ? 'ffffff' : '000000');
  }
  expect(controller.setMap(null)).toBe(true);
});

it('reads an absent second coordinate set as zero', () => {
  const controller = create();
  controller.setState(free);
  controller.setMap({ ...mapScene(), materials: [surface('opaque', { blend: { kind: 'decal', texture: 0, multiply: false } })],
    batches: [batch(0)] });
  frame();
  expect((compile(mapMeshes(rendered())[0]!).uniforms['uv2Transform']!.value as Vector4).toArray()).toEqual([0, 0, 0, 0]);
});

it('draws the sky behind the map in its own pass with a scaled camera', () => {
  const passes: string[] = [];
  gpu.clear.mockImplementation(() => passes.push('clear'));
  gpu.clearDepth.mockImplementation(() => passes.push('depth'));
  gpu.render.mockImplementation((_: Scene, camera: PerspectiveCamera) => passes.push(camera.far === 56_756 ? 'sky' : 'map'));
  const controller = create(vi.fn(() => passes.push('presented')));
  controller.setMap(skyScene());
  frame();
  // The leading clear is the letterbox of the 16:9 aperture.
  expect(passes).toEqual(['clear', 'clear', 'sky', 'depth', 'map', 'presented']);
  const [[behind, skyCamera], [, camera]] = gpu.render.mock.calls as [[Scene, PerspectiveCamera], [Scene, PerspectiveCamera]];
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
  const faces = (uniforms['skyCube']!.value as Texture).image as unknown as { mipmaps: unknown[] }[];
  expect(faces.map((face) => face.mipmaps.length)).toEqual([2, 2, 2, 2, 2, 2]);
  expect((uniforms['skyYaw']!.value as number[])[1]).toBe(1);
});

it('draws a sky cube without a 3D skybox, and one pass without either', () => {
  const controller = create();
  controller.setState(free);
  controller.setMap({ ...skyScene(), sky: null });
  frame();
  expect(gpu.render).toHaveBeenCalledTimes(2);
  expect((gpu.render.mock.calls[0]![1] as PerspectiveCamera).position.toArray()).toEqual([0, 0, 0]);
  expect(gpu.clearDepth).toHaveBeenCalledTimes(1);
  controller.setMap(mapScene());
  frame();
  expect(gpu.render).toHaveBeenCalledTimes(3);
  expect(gpu.clearDepth).toHaveBeenCalledTimes(1);
});

it('moves animated surfaces from the owner\'s tick only, before the frame is drawn', () => {
  const water = { waves: 0, debris: null, depth: 40, maxDepth: 1, fogColor: [1, 1, 1], fogStrength: 1, decayColor: [1, 1, 1], decayStrength: 1,
    fogShadowStrength: 0, darkening: 1, waveScale: [24, 16], direction: 1.5, speed: 0.8, iterations: 3, frequencyWeights: [0.1, 0.2, 0.3],
    phaseOffset: 0.4, sharpness: 0.5, normalStrength: 1, roughness: [0.2, 0.8], debrisRange: [0, 1], debrisScale: 200, debrisSharpness: 10,
    debrisReflectance: 0, debrisTint: [1, 1, 1], reflectance: 0.1, fresnelExponent: 5, specularPower: 300 } satisfies MapWater;
  const map = { ...mapScene(), materials: [surface('opaque', { scroll: [0.25, 0] }), surface('blend', { texture: null, water })],
    batches: [batch(0), batch(1)] };
  const controller = create();
  let tick = 0;
  controller.setState({ ...free, readTick: () => tick });
  controller.setMap(map);
  frame();
  const [scrolled, pool] = mapMeshes(rendered());
  const offset = compile(scrolled!).uniforms['uvTransform']!.value as Vector4;
  const waves = compile(pool!).uniforms['waveOffset']!.value as Float32Array;
  // Over the overlays, under other transparent effects.
  expect(pool!.renderOrder).toBe(-0.5);
  expect(material(pool!).depthWrite).toBe(false);
  expect([offset.z, Array.from(waves)]).toEqual([2.25, [0, 0, 0, 0, 0, 0, 0, 0]]);
  const drawn: number[] = [];
  gpu.render.mockImplementation(() => drawn.push(offset.z));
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
