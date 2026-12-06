import { BoxGeometry, DataTexture, Mesh, PerspectiveCamera, RenderTarget, Texture } from 'three';
import { Fn, texture, uniform, uv, vec4 } from 'three/tsl';
import { MeshBasicNodeMaterial, WGSLNodeBuilder, WebGPURenderer } from 'three/webgpu';
import { expect, it } from 'vitest';

import {
  foliageCoverageAvailable, mipCoverageUniforms, registerFoliageMultisampleTarget, tslMapAlphaTest,
} from './mapFoliageCoverage';

it('selects coverage only on a multisampled framebuffer', () => {
  let target: RenderTarget | null = null;
  let samples = 0;
  const renderer = {
    getRenderTarget: () => target,
    get samples() { return samples; },
  };

  expect(foliageCoverageAvailable(renderer)).toBe(false);
  samples = 4;
  expect(foliageCoverageAvailable(renderer)).toBe(true);

  target = new RenderTarget(16, 16);
  expect(foliageCoverageAvailable(renderer)).toBe(false);
  target.samples = 4;
  expect(foliageCoverageAvailable(renderer)).toBe(true);
  target.samples = 0;
  registerFoliageMultisampleTarget(target);
  expect(foliageCoverageAvailable(renderer)).toBe(true);
  target.dispose();
});

it('binds the stored mip thresholds in order with the texture sampling settings', () => {
  const tex = new Texture();
  tex.anisotropy = 16;
  const uniforms = mipCoverageUniforms(tex, [0.5, 0.375, 0.25]);
  expect(uniforms.mapAlphaCutoffs.array).toEqual([0.5, 0.375, 0.25]);
  expect(uniforms.mapAlphaAnisotropy.value).toBe(16);
  expect(uniforms.cutoffCount).toBe(3);
  tex.dispose();
});

it('compiles foliage depth-only, mip cutoff, and alpha-to-coverage TSL graphs to WGSL', () => {
  const tex = new DataTexture(new Uint8Array([255, 255, 255, 180]), 1, 1);
  tex.anisotropy = 8;
  const mip = mipCoverageUniforms(tex, [0.5, 0.375, 0.25]);
  const mapNode = texture(tex);
  const depthOnly = uniform(false);
  const alphaTest = uniform(0.5);
  const edgeStrength = uniform(0.6);

  const material = new MeshBasicNodeMaterial();
  material.fragmentNode = Fn(() => {
    const sample = mapNode.sample(uv());
    const coverage = tslMapAlphaTest({
      mapTexNode: mapNode,
      mapUvNode: uv(),
      coverageUvNode: uv(),
      diffuseAlphaNode: sample.a,
      alphaTestNode: alphaTest,
      mapDepthOnlyNode: depthOnly,
      mipUniforms: mip,
      foliageSurface: true,
      alphaToCoverage: true,
      alphaEdgeStrengthNode: edgeStrength,
    });
    return vec4(sample.rgb, coverage);
  })();

  const mesh = new Mesh(new BoxGeometry(1, 1, 1), material);
  const renderer = new WebGPURenderer({ canvas: { width: 1, height: 1, style: {} } as unknown as HTMLCanvasElement });
  (renderer as unknown as { hasFeature: () => boolean; backend: { renderer: unknown } }).hasFeature = () => true;
  (renderer as unknown as { backend: { renderer: unknown } }).backend.renderer = renderer;
  const builder = new WGSLNodeBuilder(mesh, renderer) as unknown as {
    camera: PerspectiveCamera;
    build(): void;
    fragmentShader: string;
  };
  builder.camera = new PerspectiveCamera();
  builder.build();

  expect(builder.fragmentShader).toContain('discard');
  expect(builder.fragmentShader).toContain('textureDimensions');
  expect(builder.fragmentShader).toContain('fwidth');

  mesh.geometry.dispose();
  material.dispose();
  tex.dispose();
});
