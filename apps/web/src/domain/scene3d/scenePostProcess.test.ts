import { afterEach, expect, it, vi } from 'vitest';
import { DepthTexture, Group, Mesh, PerspectiveCamera, Scene, Texture, Vector2, type BufferGeometry, type MeshBasicMaterial,
  type ShaderMaterial, type WebGLRenderer, type WebGLRenderTarget } from 'three';

import type { MapLighting } from '../../data/mapSceneBinary';
import { ScenePostProcess } from './scenePostProcess';
import { SourceBloom, sourceEffectsOnlyBloom } from './sourceBloom';
import { SourceExposure } from './sourceExposure';

const lighting: MapLighting = {
  sunColor: [1, 1, 1], sunDirection: [0, 1, 0], colorCorrection: null, bloom: null, lightmap: null,
  exposure: { enabled: false, min: 1, max: 1, speedUp: 0, speedDown: 0, biasScale: 1, compensation: 1 },
  tonemap: { scale: 2.8, shoulder: 0.15, linearStrength: 0.5, linearAngle: 0.1,
    toeStrength: 0.2, toeNum: 0.02, toeDen: 0.3, white: 4 },
};

function gpu(samples: number[] = []) {
  let target: WebGLRenderTarget | null = null;
  const draws = vi.fn((scene: Scene) => {
    const { material } = scene.children[0] as Mesh<never, ShaderMaterial>;
    return { target, material, ao: 'AMBIENT_OCCLUSION' in material.defines };
  });
  const resolve = vi.fn();
  const allocate = vi.fn();
  const gl = {
    getInternalformatParameter: () => Int32Array.from(samples),
    createFramebuffer: () => ({}), createRenderbuffer: () => ({}),
    bindRenderbuffer: vi.fn(), framebufferRenderbuffer: vi.fn(),
    renderbufferStorageMultisample: allocate, blitFramebuffer: resolve,
    deleteFramebuffer: vi.fn(), deleteRenderbuffer: vi.fn(),
    COLOR_BUFFER_BIT: 0x4000, DEPTH_BUFFER_BIT: 0x100,
  };
  const renderer = {
    autoClear: true,
    getContext: () => gl,
    getRenderTarget: () => target,
    getActiveCubeFace: () => 0,
    getActiveMipmapLevel: () => 0,
    setRenderTarget: (next: WebGLRenderTarget | null) => { target = next; },
    setRenderTargetFramebuffer: vi.fn(),
    state: { bindFramebuffer: vi.fn() },
    properties: { remove: vi.fn() },
    render: draws,
  } as unknown as WebGLRenderer;
  return { renderer, draws, allocate, resolve, gl };
}

afterEach(() => vi.restoreAllMocks());

it('resolves depth when sampled and color once at presentation, retaining MSAA between draws', () => {
  const { renderer, allocate, resolve, gl } = gpu([4, 2]);
  const post = new ScenePostProcess(lighting, renderer);
  post.begin(renderer, 8, 6);
  const drawTarget = renderer.getRenderTarget();
  expect(allocate.mock.calls.map(([, samples]) => samples)).toEqual([2, 2]);
  expect(resolve).not.toHaveBeenCalled();
  expect(post.sampleSceneDepth(renderer, true).isDepthTexture).toBe(true);
  expect(renderer.getRenderTarget()).toBe(drawTarget);
  expect(resolve.mock.calls.map((call) => call[8])).toEqual([gl.DEPTH_BUFFER_BIT]);
  post.present(renderer, null, new PerspectiveCamera(), 0);
  expect(renderer.getRenderTarget()).toBeNull();
  expect(resolve.mock.calls.map((call) => call[8])).toEqual([gl.DEPTH_BUFFER_BIT, gl.COLOR_BUFFER_BIT]);
  post.dispose();
  expect(gl.deleteFramebuffer).toHaveBeenCalledOnce();
  expect(gl.deleteRenderbuffer).toHaveBeenCalledTimes(2);
});

it('shares one opaque color and depth resolve between water and the other depth consumers', () => {
  const { renderer, resolve, gl } = gpu([4, 2]);
  const post = new ScenePostProcess(lighting, renderer);
  const scene = new Scene();
  const camera = new PerspectiveCamera(60, 1, 2, 500);
  const water = {
    tOpaqueColor: { value: null as Texture | null }, tOpaqueDepth: { value: null as DepthTexture | null },
    uScreenSize: { value: new Vector2() }, uCameraNearFar: { value: new Vector2() },
    hasOpaqueScene: { value: false },
  };
  const prepareTransparency = vi.fn();
  post.begin(renderer, 8, 6);
  const drawTarget = renderer.getRenderTarget();
  vi.mocked(renderer).render.mockImplementationOnce(() => {
    const capture = scene.getObjectByName('Opaque scene capture') as Mesh<BufferGeometry, MeshBasicMaterial>;
    capture.onBeforeRender(renderer, scene, camera, capture.geometry, capture.material, new Group());
  });
  const depth = post.renderWithOpaqueScene(renderer, scene, camera, water, new Mesh(), prepareTransparency);
  expect(resolve.mock.calls.map((call) => call[8])).toEqual([gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT]);
  expect(water.tOpaqueColor.value?.image).toMatchObject({ width: 8, height: 6 });
  expect(water.tOpaqueDepth.value).toBe(depth);
  expect(water.hasOpaqueScene.value).toBe(true);
  expect(prepareTransparency).toHaveBeenCalledExactlyOnceWith(depth);
  expect(renderer.getRenderTarget()).toBe(drawTarget);
  post.dispose();
});

it('renders only the composite when depth is absent and clears AO when disconnected', () => {
  const { renderer, draws } = gpu();
  const post = new ScenePostProcess(lighting, renderer);
  const camera = new PerspectiveCamera();
  post.begin(renderer, 8, 6);
  post.present(renderer, null, camera, null);
  expect(draws).toHaveBeenCalledOnce();
  expect(draws.mock.results[0]!.value).toMatchObject({ ao: false, target: null });

  const depth = new DepthTexture(8, 6);
  post.setAmbientOcclusionDepth(depth, camera, 0.6);
  post.begin(renderer, 8, 6);
  post.present(renderer, null, camera, 0);
  expect(draws).toHaveBeenCalledTimes(5);
  const active = draws.mock.results[4]!.value;
  expect(active).toMatchObject({ ao: true, target: null });
  expect(active.material.uniforms.aoDepth?.value).toBe(depth);
  expect(active.material.uniforms.aoVisibility?.value).toBe(draws.mock.results[3]!.value.target?.texture);
  expect(active.material.uniforms.aoStrength?.value).toBe(0.6);

  post.setAmbientOcclusionDepth(null);
  post.begin(renderer, 8, 6);
  post.present(renderer, null, camera, 0);
  expect(draws).toHaveBeenCalledTimes(6);
  expect(draws.mock.results[5]!.value).toMatchObject({ ao: false, target: null });
  expect(active.material.uniforms.aoDepth?.value).toBeNull();
  post.dispose();
});

it('uses CS2 LUT texel centers and defaults to an unfaded display', () => {
  const { renderer, draws } = gpu();
  const post = new ScenePostProcess({ ...lighting, colorCorrection: { size: 32, data: new Uint8Array(32 ** 3 * 4) } }, renderer);
  post.begin(renderer, 8, 6);
  post.present(renderer, null, new PerspectiveCamera(), null);
  const { uniforms } = draws.mock.results[0]!.value.material;
  expect(uniforms.correctionUv!.value.toArray()).toEqual([0.96875, 0.015625]);
  expect(uniforms.viewFadeColor!.value.toArray()).toEqual([0, 0, 0, 0]);
  expect(uniforms.fullScreenGamma!.value).toBe(2.2);
  post.setView({ fadeColor: [1, 0.5, 0.25, 0.6], fadeMode: 1, colorCorrectionDefaultWeight: 0.2, fullScreenGamma: 2.4 });
  expect(uniforms.viewFadeColor!.value.toArray()).toEqual([1, 0.5, 0.25, 0.6]);
  expect(uniforms.fadeMode!.value).toBe(1);
  expect(uniforms.colorCorrectionDefaultWeight!.value).toBe(0.2);
  expect(uniforms.fullScreenGamma!.value).toBe(2.4);
  post.dispose();
});

it('runs AO once before metering and bloom and keeps their original HDR input', () => {
  const { renderer, draws } = gpu();
  const exposure = vi.spyOn(SourceExposure.prototype, 'render').mockReturnValue(new Texture());
  const bloom = vi.spyOn(SourceBloom.prototype, 'render').mockReturnValue(new Texture());
  const post = new ScenePostProcess({
    ...lighting, bloom: sourceEffectsOnlyBloom,
    exposure: { ...lighting.exposure, enabled: true, max: 2 },
  }, renderer);
  const camera = new PerspectiveCamera();
  const depth = new DepthTexture(8, 6);
  post.setAmbientOcclusionDepth(depth, camera);
  post.begin(renderer, 8, 6);
  const source = renderer.getRenderTarget()!.texture;
  post.applyAmbientOcclusion(renderer, depth, camera, 0.8);
  post.present(renderer, null, camera, 0);
  const [estimate, horizontal, vertical, composite] = draws.mock.invocationCallOrder;
  expect(draws).toHaveBeenCalledTimes(4);
  expect([estimate, horizontal, vertical, exposure.mock.invocationCallOrder[0],
    bloom.mock.invocationCallOrder[0], composite]).toEqual(
    [...draws.mock.invocationCallOrder, ...exposure.mock.invocationCallOrder, ...bloom.mock.invocationCallOrder].toSorted((a, b) => a - b),
  );
  expect(exposure.mock.calls[0]?.[1]).toBe(source);
  expect(bloom.mock.calls[0]?.[1]).toBe(source);
  expect(draws.mock.results[3]!.value.material.uniforms.aoStrength?.value).toBe(0.8);
  post.dispose();
});

it('skips the AO draws when strength is zero', () => {
  const { renderer, draws } = gpu();
  const post = new ScenePostProcess(lighting, renderer);
  const camera = new PerspectiveCamera();
  post.setAmbientOcclusionDepth(new DepthTexture(8, 6), camera, 0);
  post.begin(renderer, 8, 6);
  post.present(renderer, null, camera, null);
  expect(draws).toHaveBeenCalledOnce();
  expect(draws.mock.results[0]!.value.ao).toBe(false);
  post.dispose();
});

it('limits directly applied AO to the current frame', () => {
  const { renderer, draws } = gpu();
  const post = new ScenePostProcess(lighting, renderer);
  const camera = new PerspectiveCamera();
  const depth = new DepthTexture(8, 6);
  post.begin(renderer, 8, 6);
  post.applyAmbientOcclusion(renderer, depth, camera);
  post.present(renderer, null, camera, null);
  expect(draws.mock.results[3]!.value.ao).toBe(true);
  expect(draws.mock.results[3]!.value.material.uniforms.aoStrength?.value).toBe(0.35);
  post.begin(renderer, 8, 6);
  post.present(renderer, null, camera, 0);
  expect(draws).toHaveBeenCalledTimes(5);
  expect(draws.mock.results[4]!.value.ao).toBe(false);
  post.dispose();
});
