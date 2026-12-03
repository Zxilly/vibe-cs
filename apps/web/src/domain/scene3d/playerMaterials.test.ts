import { ShaderLib, Texture, type WebGLProgramParametersWithUniforms, type WebGLRenderer } from 'three';
import { expect, it, vi } from 'vitest';

import type { SkinnedMaterial } from '../../data/playerAssetBinary';
import { createPlayerMaterial, playerLightingUniforms, viewmodelLightingUniforms } from './playerMaterials';

const material: SkinnedMaterial = {
  texture: 0, normal: 1, normalRoughnessInBlue: false, roughnessMetalness: 2,
  metalnessRange: [0, 1], metalnessTransitionBias: 2, occlusion: 2, occlusionChannel: 'b',
  tint: [1, 1, 1], alpha: 'opaque', alphaCutoff: 0.5, additive: false, twoSided: false, metal: 'none', label: null,
};

it('shares directional probes and samples the packed roughness, metalness, AO and cloth in linear space', () => {
  const world = playerLightingUniforms();
  const eye = viewmodelLightingUniforms();
  const lookup = vi.fn(() => new Texture());
  const native = createPlayerMaterial(material, lookup, world, undefined, eye);
  const shader = { ...ShaderLib.basic, uniforms: {} } as WebGLProgramParametersWithUniforms;
  native.onBeforeCompile(shader, {} as WebGLRenderer);
  expect(lookup.mock.calls).toEqual([[0, true], [1, false], [2, false]]);
  expect(native.defines?.['PLAYER_PACKED_SURFACE']).toBe('');
  expect(shader.uniforms['actorProbeCube']).toBe(world.actorProbeCube);
  expect(shader.uniforms['viewmodelSunShadow']).toBe(eye.viewmodelSunShadow);
  const fragment = shader.fragmentShader;
  expect(fragment.indexOf('playerNormal = mappedSurfaceNormal')).toBeLessThan(
    fragment.indexOf('evaluateDirectionalActorProbe(probePosition, playerNormal)'),
  );
  expect(fragment).toContain('indirectFresnel * reflected * computeSpecularAO');
  expect(fragment).toContain('visibility *= viewmodelSunVisibility');
  native.dispose();
});
