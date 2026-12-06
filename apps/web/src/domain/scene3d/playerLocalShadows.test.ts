import {
  Bone, BoxGeometry, DepthFormat, Group, LessEqualCompare, LinearFilter, Mesh, PerspectiveCamera,
  Skeleton, SkinnedMesh, UnsignedIntType, Vector3, WebGLCoordinateSystem, WebGPUCoordinateSystem,
  type Camera, type Matrix4, type Scene,
} from 'three';
import { int, normalWorld, positionWorld, vec4 } from 'three/tsl';
import { MeshBasicNodeMaterial, RenderTarget, WGSLNodeBuilder, WebGPURenderer } from 'three/webgpu';
import { describe, expect, it, vi } from 'vitest';

import type { BakedLocalLight } from './mapLocalLights';
import {
  MAX_LOCAL_DYNAMIC_SHADOWS, PLAYER_LOCAL_SHADOW_ATLAS_SIZE, PLAYER_LOCAL_SHADOW_TILE,
  PlayerLocalShadowPass, tslLocalDynamicShadowVisibility,
} from './playerLocalShadows';

function gpu(coordinateSystem: typeof WebGLCoordinateSystem | typeof WebGPUCoordinateSystem = WebGPUCoordinateSystem) {
  const before = new RenderTarget(2, 2);
  let bound: RenderTarget | null = before;
  const draws: { meshes: Mesh[]; fov: number; forward: Vector3; viewport: number[]; scissor: number[] }[] = [];
  const setRenderTarget = vi.fn((target: RenderTarget | null) => { bound = target; });
  const clear = vi.fn();
  const initRenderTarget = vi.fn<(target: RenderTarget) => void>();
  const render = vi.fn((scene: Scene, camera: Camera) => {
    const meshes: Mesh[] = [];
    scene.traverseVisible((child) => { if (child instanceof Mesh) meshes.push(child); });
    const fov = camera instanceof PerspectiveCamera ? camera.fov : 0;
    const forward = camera.getWorldDirection(new Vector3());
    draws.push({
      meshes,
      fov,
      forward,
      viewport: bound?.viewport.toArray() ?? [],
      scissor: bound?.scissor.toArray() ?? [],
    });
  });
  const renderer = {
    coordinateSystem,
    autoClear: true,
    xr: { enabled: true },
    getRenderTarget: () => bound,
    getActiveCubeFace: () => 1,
    getActiveMipmapLevel: () => 2,
    setRenderTarget,
    initRenderTarget,
    clear,
    render,
  } as unknown as WebGPURenderer;
  return { renderer, before, setRenderTarget, initRenderTarget, clear, render, draws };
}

function wgslRenderer(): WebGPURenderer {
  const renderer = new WebGPURenderer({ canvas: { width: 1, height: 1, style: {} } as unknown as HTMLCanvasElement });
  (renderer as unknown as { hasCompatibility(): boolean; hasFeature(): boolean }).hasCompatibility = () => true;
  (renderer as unknown as { hasCompatibility(): boolean; hasFeature(): boolean }).hasFeature = () => true;
  const backend = renderer.backend as unknown as { renderer: unknown; device: unknown };
  backend.renderer = renderer;
  backend.device = { limits: { maxStorageBufferBindingSize: 134_217_728, maxUniformBufferBindingSize: 65_536 } };
  return renderer;
}

function actor(x = 0, y = 0, z = 0) {
  const root = new Group();
  root.position.set(x, y, z);
  const torso = new SkinnedMesh(new BoxGeometry(12, 42, 10));
  const bone = new Bone();
  torso.add(bone);
  root.add(torso);
  torso.bind(new Skeleton([bone]));
  const weapon = new Mesh(new BoxGeometry(6, 4, 16));
  weapon.position.set(0, 52, -10);
  root.add(weapon);
  return { root, torso, bone, weapon, radius: 24, height: 72, meshes: [{ mesh: torso }, { mesh: weapon }], active: true };
}

function makeLight(overrides: Partial<BakedLocalLight> = {}): BakedLocalLight {
  return {
    kind: 'Spot',
    // Source coordinates: (x, y, z) -> Three world (x, z, -y).
    position: [0, 0, 128],
    direction: [0, 0, -1],
    right: [1, 0, 0],
    up: [0, 1, 0],
    color: [1, 1, 1],
    lumens: 1000,
    range: 256,
    falloff: [1, 0, 0],
    shapeSize: {
      width: 32,
      height: 32,
      inverseNear: 0,
      shear: [0, 0],
      softX: 0.1,
      softY: 0.1,
      skirt: 0.1,
      skirtNear: 0,
      roundness: 0,
      innerAngle: 30,
      outerAngle: 50,
      angleSegmentHalfLength: 0,
    },
    bakedShadowIndex: null,
    minRoughness: 0.04,
    distanceFade: null,
    priority: 0,
    renderDiffuse: true,
    renderSpecular: true,
    illumination: null,
    cookie: null,
    ...overrides,
  };
}

describe('PlayerLocalShadowPass', () => {
  it('incurs zero GPU cost when disabled or when no active lights overlap alive players', () => {
    const pass = new PlayerLocalShadowPass();
    const device = gpu();
    const local = actor(0, 0, 0);
    const overhead = makeLight({ position: [0, 0, 128], range: 256 });
    const distant = makeLight({ position: [2000, 0, 128], range: 200 });
    pass.setCasters([local]);

    // Disabled by default -> zero GPU calls.
    expect(pass.render(device.renderer, [overhead])).toBe(0);
    expect(pass.uniforms.mapLocalShadowCount.value).toBe(0);
    expect(pass.uniforms.mapLocalShadowSlots.value.toArray()).toEqual([-1, -1, -1, -1]);
    expect(device.initRenderTarget).not.toHaveBeenCalled();
    expect(device.setRenderTarget).not.toHaveBeenCalled();
    expect(device.render).not.toHaveBeenCalled();

    // Enabled, but light is out of range -> still zero GPU calls.
    pass.setEnabled(true);
    expect(pass.render(device.renderer, [distant])).toBe(0);
    expect(pass.uniforms.mapLocalShadowCount.value).toBe(0);
    expect(device.render).not.toHaveBeenCalled();

    // Inactive player -> zero GPU calls.
    local.active = false;
    expect(pass.render(device.renderer, [overhead])).toBe(0);
    expect(device.render).not.toHaveBeenCalled();

    pass.dispose();
  });

  it('prioritizes bakedShadowIndex, then directional lights over Omni, then closest to players, capped at 4 tiles', () => {
    const pass = new PlayerLocalShadowPass();
    const device = gpu();
    const player = actor(0, 0, 0);
    pass.setEnabled(true);
    pass.setCasters([player]);

    const lights: BakedLocalLight[] = [
      // 0: Close Omni, no baked shadow
      makeLight({ kind: 'Omni', position: [20, 0, 80], range: 300, bakedShadowIndex: null }),
      // 1: Farther Barn, no baked shadow
      makeLight({ kind: 'Barn', position: [0, 0, 180], range: 300, bakedShadowIndex: null }),
      // 2: Far Omni WITH baked shadow (should outrank non-baked lights)
      makeLight({ kind: 'Omni', position: [120, 0, 120], range: 300, bakedShadowIndex: 2 }),
      // 3: Close Spot, no baked shadow
      makeLight({ kind: 'Spot', position: [0, 0, 100], range: 300, bakedShadowIndex: null }),
      // 4: Rect WITH baked shadow (top priority: baked + directional)
      makeLight({ kind: 'Rect', position: [0, 0, 150], range: 300, bakedShadowIndex: 1 }),
      // 5: Farther Omni, no baked shadow (should be dropped beyond 4)
      makeLight({ kind: 'Omni', position: [140, 0, 100], range: 300, bakedShadowIndex: null }),
    ];

    const count = pass.render(device.renderer, lights);
    expect(count).toBe(MAX_LOCAL_DYNAMIC_SHADOWS);
    expect(pass.uniforms.mapLocalShadowCount.value).toBe(4);
    // Expected order: 4 (baked Rect), 2 (baked Omni), 3 (close Spot), 1 (farther Barn).
    expect(pass.uniforms.mapLocalShadowSlots.value.toArray()).toEqual([4, 2, 3, 1]);
    expect(device.draws).toHaveLength(4);
    expect(device.draws.map((d) => d.viewport)).toEqual([
      [0, 0, PLAYER_LOCAL_SHADOW_TILE, PLAYER_LOCAL_SHADOW_TILE],
      [PLAYER_LOCAL_SHADOW_TILE, 0, PLAYER_LOCAL_SHADOW_TILE, PLAYER_LOCAL_SHADOW_TILE],
      [0, PLAYER_LOCAL_SHADOW_TILE, PLAYER_LOCAL_SHADOW_TILE, PLAYER_LOCAL_SHADOW_TILE],
      [PLAYER_LOCAL_SHADOW_TILE, PLAYER_LOCAL_SHADOW_TILE, PLAYER_LOCAL_SHADOW_TILE, PLAYER_LOCAL_SHADOW_TILE],
    ]);

    const atlas = device.initRenderTarget.mock.calls[0]![0];
    expect([atlas.width, atlas.height]).toEqual([PLAYER_LOCAL_SHADOW_ATLAS_SIZE, PLAYER_LOCAL_SHADOW_ATLAS_SIZE]);
    expect(atlas.depthTexture).toBe(pass.depthTexture);
    expect(pass.depthTexture).toMatchObject({
      format: DepthFormat,
      type: UnsignedIntType,
      compareFunction: LessEqualCompare,
      minFilter: LinearFilter,
      magFilter: LinearFilter,
    });
    expect(device.renderer.getRenderTarget()).toBe(device.before);
    expect(device.setRenderTarget).toHaveBeenLastCalledWith(device.before, 1, 2);
    expect(device.renderer.autoClear).toBe(true);
    expect(device.renderer.xr.enabled).toBe(true);

    pass.dispose();
  });

  it('aims Omni lights with a 95-degree frustum toward the weighted player centroid and projects into [0, 1]^3', () => {
    for (const coordinateSystem of [WebGPUCoordinateSystem, WebGLCoordinateSystem] as const) {
      const pass = new PlayerLocalShadowPass();
      const device = gpu(coordinateSystem);
      const nearPlayer = actor(60, 0, 0);
      const farPlayer = actor(160, 0, 0);
      pass.setEnabled(true);
      pass.setCasters([nearPlayer, farPlayer]);

      // Light at Source (0, 0, 100) -> Three world (0, 100, 0).
      const omni = makeLight({ kind: 'Omni', position: [0, 0, 100], range: 300 });
      expect(pass.render(device.renderer, [omni])).toBe(1);

      const draw = device.draws[0]!;
      expect(draw.fov).toBe(95);
      // Camera direction points toward +X, -Y (towards the players at y = 36, x in [60, 160]).
      const { forward } = draw;
      expect(forward.x).toBeGreaterThan(0.7);
      expect(forward.y).toBeLessThan(-0.3);

      const matrix = (pass.uniforms.mapLocalShadowMatrices.array as Matrix4[])[0]!;
      const projected = new Vector3(60, 36, 0).applyMatrix4(matrix);
      expect(projected.x).toBeGreaterThan(0.05);
      expect(projected.x).toBeLessThan(0.95);
      expect(projected.y).toBeGreaterThan(0.05);
      expect(projected.y).toBeLessThan(0.95);
      expect(projected.z).toBeGreaterThan(0);
      expect(projected.z).toBeLessThan(1);

      pass.dispose();
    }
  });

  it('renders hidden POV root casters while respecting hidden sub-meshes and restores state on errors', () => {
    const pass = new PlayerLocalShadowPass();
    const device = gpu();
    const pov = actor(0, 0, 0);
    pov.root.visible = false;
    pov.weapon.visible = false;
    pass.setEnabled(true);
    pass.setCasters([pov]);

    const spot = makeLight({ kind: 'Spot', position: [0, 0, 120], range: 256 });
    expect(pass.render(device.renderer, [spot], pov.root)).toBe(1);
    expect(device.draws[0]!.meshes).toHaveLength(1);
    expect(device.draws[0]!.meshes[0]).toBeInstanceOf(SkinnedMesh);
    expect(pov.root.visible).toBe(false);

    // Draw error clears shadow count and restores target & flags.
    device.render.mockImplementationOnce(() => { throw new Error('device lost'); });
    expect(() => pass.render(device.renderer, [spot], pov.root)).toThrow('device lost');
    expect(pass.uniforms.mapLocalShadowCount.value).toBe(0);
    expect(pass.uniforms.mapLocalShadowSlots.value.toArray()).toEqual([-1, -1, -1, -1]);
    expect(device.renderer.getRenderTarget()).toBe(device.before);
    expect(device.renderer.autoClear).toBe(true);
    expect(device.renderer.xr.enabled).toBe(true);

    // Disabling clears active count immediately.
    expect(pass.render(device.renderer, [spot], pov.root)).toBe(1);
    pass.setEnabled(false);
    expect(pass.uniforms.mapLocalShadowCount.value).toBe(0);

    pass.dispose();
  });

  it('compiles tslLocalDynamicShadowVisibility cleanly to WGSL with tile-clamped 4-tap PCF', () => {
    const pass = new PlayerLocalShadowPass();
    const material = new MeshBasicNodeMaterial();
    const vis = tslLocalDynamicShadowVisibility(int(0), positionWorld, normalWorld, pass.uniforms);
    material.colorNode = vec4(vis, vis, vis, 1.0);
    const mesh = new Mesh(new BoxGeometry(1, 1, 1), material);

    const builder = new WGSLNodeBuilder(mesh, wgslRenderer()) as unknown as {
      camera: PerspectiveCamera;
      build(): void;
      fragmentShader: string;
    };
    builder.camera = new PerspectiveCamera();
    builder.build();

    expect(builder.fragmentShader).toContain('textureSampleCompare');
    expect(builder.fragmentShader).toContain('clamp(');

    mesh.geometry.dispose();
    material.dispose();
    pass.dispose();
  });
});
