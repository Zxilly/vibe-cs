import { expect, it, vi } from 'vitest';
import {
  DepthTexture, NearestFilter, PerspectiveCamera, RGBAFormat, UnsignedByteType, WebGLRenderTarget,
  type Mesh, type RawShaderMaterial, type Scene, type WebGLRenderer,
} from 'three';

import { SourceAmbientOcclusionPass } from './sourceAmbientOcclusion';

function gpu() {
  const backbuffer = new WebGLRenderTarget(4, 4);
  let state = { target: backbuffer, face: 3, mip: 2 };
  const draws = vi.fn((scene: Scene) => {
    const mesh = scene.children[0] as Mesh<never, RawShaderMaterial>;
    const uniforms = mesh.material.uniforms;
    return {
      ...state, mesh, material: mesh.material,
      depth: uniforms.sceneDepth?.value, input: uniforms.inputTexture?.value,
      axis: uniforms.axis?.value.toArray(), ray: uniforms.viewRay?.value.toArray(),
    };
  });
  const renderer = {
    autoClear: true,
    getRenderTarget: () => state.target,
    getActiveCubeFace: () => state.face,
    getActiveMipmapLevel: () => state.mip,
    setRenderTarget: (target: WebGLRenderTarget, face = 0, mip = 0) => { state = { target, face, mip }; },
    render: draws,
  } as unknown as WebGLRenderer;
  return { renderer, backbuffer, draws, state: () => state };
}

it('reuses two half-resolution RGBA8 targets for estimation and H/V blur, with no feedback', () => {
  const { renderer, draws, state, backbuffer } = gpu();
  const pass = new SourceAmbientOcclusionPass();
  const depth = new DepthTexture(1728, 972);
  const camera = new PerspectiveCamera(60, 16 / 9, 2, 50_000);
  const output = pass.render(renderer, depth, camera);
  const estimate = draws.mock.results[0]!.value;
  const horizontal = draws.mock.results[1]!.value;
  const vertical = draws.mock.results[2]!.value;
  expect([estimate.target.width, estimate.target.height]).toEqual([864, 486]);
  expect(estimate.target.texture).toMatchObject({ format: RGBAFormat, type: UnsignedByteType, minFilter: NearestFilter });
  expect(estimate.target.depthBuffer).toBe(false);
  expect(estimate.depth).toBe(depth);
  expect(horizontal.axis).toEqual([1, 0]);
  expect(vertical.axis).toEqual([0, 1]);
  expect(horizontal.input).toBe(estimate.target.texture);
  expect(horizontal.target).not.toBe(estimate.target);
  expect(vertical.material).toBe(horizontal.material);
  expect(vertical.input).toBe(horizontal.target.texture);
  expect(vertical.target).toBe(estimate.target);
  expect(output).toBe(estimate.target.texture);
  expect(state()).toEqual({ target: backbuffer, face: 3, mip: 2 });
  expect(renderer.autoClear).toBe(true);
  pass.dispose();
});

it('refreshes perspective projection and odd dimensions while retaining the draw resources', () => {
  const { renderer, draws } = gpu();
  const pass = new SourceAmbientOcclusionPass();
  const camera = new PerspectiveCamera(70, 1, 1, 1000);
  const first = pass.render(renderer, new DepthTexture(1, 1), camera);
  camera.setViewOffset(11, 7, 2, 0, 9, 7);
  const second = pass.render(renderer, new DepthTexture(9, 7), camera);
  const estimate = draws.mock.results[3]!.value;
  expect(second).toBe(first);
  expect([estimate.target.width, estimate.target.height]).toEqual([5, 4]);
  const matrix = camera.projectionMatrix.elements;
  expect(estimate.ray).toEqual([1 / matrix[0], 1 / matrix[5], matrix[8] / matrix[0], matrix[9] / matrix[5]]);
  expect(pass.depthProjection.toArray()).toEqual([1, 0.999]);
  const dispose = vi.fn();
  estimate.target.addEventListener('dispose', dispose);
  estimate.mesh.geometry.addEventListener('dispose', dispose);
  estimate.material.addEventListener('dispose', dispose);
  const horizontal = draws.mock.results[4]!.value;
  horizontal.target.addEventListener('dispose', dispose);
  horizontal.material.addEventListener('dispose', dispose);
  pass.dispose();
  expect(dispose).toHaveBeenCalledTimes(5);
});

it('restores the renderer when a draw fails and skips unsized depth inputs', () => {
  const { renderer, draws, state, backbuffer } = gpu();
  const pass = new SourceAmbientOcclusionPass();
  const camera = new PerspectiveCamera();
  expect(() => pass.render(renderer, new DepthTexture(0, 0), camera)).toThrow(RangeError);
  expect(draws).not.toHaveBeenCalled();
  draws.mockImplementationOnce(() => { throw new Error('draw failed'); });
  expect(() => pass.render(renderer, new DepthTexture(2, 2), camera)).toThrow('draw failed');
  expect(state()).toEqual({ target: backbuffer, face: 3, mip: 2 });
  expect(renderer.autoClear).toBe(true);
  pass.dispose();
});
