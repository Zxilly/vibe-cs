import { afterEach, expect, it, vi } from 'vitest';
import { DepthTexture, PerspectiveCamera, Scene, Texture, type Mesh,
  type ShaderMaterial, type WebGLRenderer, type WebGLRenderTarget } from 'three';

import type { MapLighting } from '../../data/mapSceneBinary';
import { ScenePostProcess } from './scenePostProcess';
import { SourceBloom, sourceEffectsOnlyBloom } from './sourceBloom';
import { SourceExposure } from './sourceExposure';

const lighting: MapLighting = {
  sunColor: [1, 1, 1], sunDirection: [0, 1, 0], colorCorrection: null, bloom: null, lightmap: null,
  exposure: { enabled: false, min: 1, max: 1, speedUp: 0, speedDown: 0, biasScale: 1 },
  tonemap: { scale: 2.8, shoulder: 0.15, linearStrength: 0.5, linearAngle: 0.1,
    toeStrength: 0.2, toeNum: 0.02, toeDen: 0.3, white: 4 },
};

function gpu() {
  let target: WebGLRenderTarget | null = null;
  const draws = vi.fn((scene: Scene) => {
    const { material } = scene.children[0] as Mesh<never, ShaderMaterial>;
    return { target, material, ao: 'AMBIENT_OCCLUSION' in material.defines };
  });
  const renderer = {
    autoClear: true,
    getContext: () => ({ getInternalformatParameter: () => new Int32Array([4, 2, 1]) }),
    getRenderTarget: () => target,
    getActiveCubeFace: () => 0,
    getActiveMipmapLevel: () => 0,
    setRenderTarget: (next: WebGLRenderTarget | null) => { target = next; },
    render: draws,
  } as unknown as WebGLRenderer;
  return { renderer, draws };
}

afterEach(() => vi.restoreAllMocks());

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
    [...draws.mock.invocationCallOrder, ...exposure.mock.invocationCallOrder, ...bloom.mock.invocationCallOrder].sort((a, b) => a - b),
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

it('forwards authored metering settings to enabled auto-exposure', () => {
  const { renderer } = gpu();
  const metering = vi.spyOn(SourceExposure.prototype, 'setMetering');
  const post = new ScenePostProcess({
    ...lighting, exposure: { ...lighting.exposure, enabled: true, max: 2 },
  }, renderer);
  const bounds = { minShadowLum: 0, maxShadowLum: 0.5, minHighlightLum: 2, maxHighlightLum: 8 };
  post.setExposureMetering(bounds);
  expect(metering).toHaveBeenLastCalledWith(bounds);
  post.setExposureMetering(null);
  expect(metering).toHaveBeenLastCalledWith(null);
  post.dispose();
});
