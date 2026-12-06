import { expect, it, vi } from 'vitest';
import {
  DepthTexture, FloatType, NearestFilter, PerspectiveCamera, RenderTarget, RGFormat,
} from 'three';
import { Fn, uv, vec3, vec4 } from 'three/tsl';
import {
  NodeMaterial, QuadMesh, WGSLNodeBuilder, WebGPURenderer,
} from 'three/webgpu';

import {
  SourceAmbientOcclusionPass, createAmbientOcclusionCompositeUniforms, tslAmbientOcclusionVisibility,
} from './sourceAmbientOcclusion';

function compileMaterialToWgsl(material: NodeMaterial): string {
  const quad = new QuadMesh(material);
  const canvas = { width: 1, height: 1, style: {} } as unknown as HTMLCanvasElement;
  const renderer = new WebGPURenderer({ canvas });
  (renderer.backend as unknown as { renderer: WebGPURenderer }).renderer = renderer;
  renderer.hasFeature = () => false;
  const builder = new WGSLNodeBuilder(quad, renderer) as unknown as {
    camera: PerspectiveCamera;
    build(): void;
    fragmentShader: string;
  };
  builder.camera = new PerspectiveCamera();
  builder.build();
  return builder.fragmentShader;
}

function gpu() {
  const backbuffer = new RenderTarget(4, 4);
  let state = { target: backbuffer, face: 3, mip: 2 };
  const draws = vi.fn((quad: QuadMesh) => ({
    ...state,
    quad,
    material: quad.material as NodeMaterial,
  }));
  const renderer = {
    autoClear: true,
    getRenderTarget: () => state.target,
    getActiveCubeFace: () => state.face,
    getActiveMipmapLevel: () => state.mip,
    setRenderTarget: (target: RenderTarget, face = 0, mip = 0) => { state = { target, face, mip }; },
    render: draws,
  } as unknown as WebGPURenderer;
  return { renderer, backbuffer, draws, state: () => state };
}

it('compiles SAO estimate, bilateral blur, and full-res composite nodes cleanly to WGSL', () => {
  const pass = new SourceAmbientOcclusionPass();
  try {
    const estimateWgsl = compileMaterialToWgsl(pass.estimateMaterial);
    expect(estimateWgsl).toContain('textureLoad');
    expect(estimateWgsl).toContain('dpdx');
    expect(estimateWgsl).toContain('dpdy');
    expect(estimateWgsl).toContain('3.996364116668701');
    expect(estimateWgsl).toContain('0.0002');

    const blurWgsl = compileMaterialToWgsl(pass.blurMaterial);
    expect(blurWgsl).toContain('textureLoad');
    expect(blurWgsl).toContain('0.15317');
    expect(blurWgsl).toContain('0.444893');

    const aoUniforms = createAmbientOcclusionCompositeUniforms();
    const composite = new NodeMaterial();
    composite.fragmentNode = Fn(() => {
      const vis = tslAmbientOcclusionVisibility(uv(), vec3(0.5, 0.4, 0.3), aoUniforms);
      return vec4(vis, vis, vis, 1.0);
    })();
    const compositeWgsl = compileMaterialToWgsl(composite);
    expect(compositeWgsl).toContain('textureLoad');
    expect(compositeWgsl).toContain('2000');
    composite.dispose();
  } finally {
    pass.dispose();
  }
});

it('reuses two half-resolution RG32F targets for estimation and H/V blur, with no feedback', () => {
  const { renderer, draws, state, backbuffer } = gpu();
  const pass = new SourceAmbientOcclusionPass();
  const depth = new DepthTexture(1728, 972);
  const camera = new PerspectiveCamera(60, 16 / 9, 2, 50_000);
  const snapshots: { depth: unknown; input: unknown; axis: number[]; ray: number[] }[] = [];
  draws.mockImplementation((quad: QuadMesh) => {
    snapshots.push({
      depth: pass.uniforms.sceneDepth.value,
      input: pass.uniforms.inputTexture.value,
      axis: pass.uniforms.axis.value.toArray(),
      ray: pass.uniforms.viewRay.value.toArray(),
    });
    return { ...state(), quad, material: quad.material as NodeMaterial };
  });

  const output = pass.render(renderer, depth, camera);
  const estimate = draws.mock.results[0]!.value;
  const horizontal = draws.mock.results[1]!.value;
  const vertical = draws.mock.results[2]!.value;
  expect([estimate.target.width, estimate.target.height]).toEqual([864, 486]);
  expect(estimate.target.texture).toMatchObject({ format: RGFormat, type: FloatType, minFilter: NearestFilter });
  expect(estimate.target.depthBuffer).toBe(false);
  expect(snapshots[0]!.depth).toBe(depth);
  expect(snapshots[1]!.axis).toEqual([1, 0]);
  expect(snapshots[2]!.axis).toEqual([0, 1]);
  expect(snapshots[1]!.input).toBe(estimate.target.texture);
  expect(horizontal.target).not.toBe(estimate.target);
  expect(vertical.material).toBe(horizontal.material);
  expect(snapshots[2]!.input).toBe(horizontal.target.texture);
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
  expect(pass.uniforms.viewRay.value.toArray()).toEqual([
    1 / matrix[0], 1 / matrix[5], matrix[8] / matrix[0], matrix[9] / matrix[5],
  ]);
  expect(pass.depthProjection.toArray()).toEqual([1, 0.999]);

  const dispose = vi.fn();
  estimate.target.addEventListener('dispose', dispose);
  estimate.material.addEventListener('dispose', dispose);
  const horizontal = draws.mock.results[4]!.value;
  horizontal.target.addEventListener('dispose', dispose);
  horizontal.material.addEventListener('dispose', dispose);
  pass.dispose();
  expect(dispose).toHaveBeenCalledTimes(4);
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
