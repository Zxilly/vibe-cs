import { Texture, WebGLRenderTarget, type WebGLRenderer } from 'three';
import { expect, it } from 'vitest';

import { foliageCoverageAvailable, mipCoverageUniforms, registerFoliageMultisampleTarget } from './mapFoliageCoverage';

it('selects coverage only on a multisampled framebuffer', () => {
  let target: WebGLRenderTarget | null = null;
  let antialias = false;
  const renderer = {
    getRenderTarget: () => target,
    getContextAttributes: () => ({ antialias }),
  } as unknown as WebGLRenderer;

  expect(foliageCoverageAvailable(renderer)).toBe(false);
  antialias = true;
  expect(foliageCoverageAvailable(renderer)).toBe(true);

  target = new WebGLRenderTarget();
  expect(foliageCoverageAvailable(renderer)).toBe(false);
  target.samples = 4;
  expect(foliageCoverageAvailable(renderer)).toBe(true);
  target.samples = 0;
  registerFoliageMultisampleTarget(target);
  expect(foliageCoverageAvailable(renderer)).toBe(true);
  target.dispose();
});

it('binds the stored mip thresholds in order with the texture sampling settings', () => {
  const texture = new Texture();
  texture.anisotropy = 16;
  const uniforms = mipCoverageUniforms(texture, [0.5, 0.375, 0.25]);
  expect([...uniforms.mapAlphaCutoffs.value]).toEqual([0.5, 0.375, 0.25]);
  expect(uniforms.mapAlphaAnisotropy.value).toBe(16);
  texture.dispose();
});
