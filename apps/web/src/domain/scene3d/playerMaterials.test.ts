import { DataTexture, HalfFloatType, RGFormat, ShaderLib, Texture, type WebGLProgramParametersWithUniforms, type WebGLRenderer } from 'three';
import { expect, it, vi } from 'vitest';

import type { SkinnedMaterial } from '../../data/playerAssetBinary';
import type { MapSceneObjects } from './mapSceneObjects';
import { createPlayerMaterial, playerLightingUniforms, setPlayerAtmosphere, viewmodelLightingUniforms } from './playerMaterials';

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
  expect(shader.uniforms['brdfLut']).toBe(world.brdfLut);
  const fragment = shader.fragmentShader;
  expect(fragment.indexOf('playerNormal = mappedSurfaceNormal')).toBeLessThan(
    fragment.indexOf('evaluateDirectionalActorProbe(probePosition, playerNormal)'),
  );
  expect(fragment).toContain('indirectFresnel * reflected * computeSpecularAO');
  expect(fragment).toContain('visibility *= viewmodelSunVisibility');
  native.dispose();
});

it('uses the authored weapon metalness transition and the map BRDF lookup', () => {
  const world = playerLightingUniforms();
  const weapon = createPlayerMaterial({ ...material, metalnessTransitionBias: 1.332 }, () => new Texture(),
    world, undefined, undefined, true);
  const shader = { ...ShaderLib.basic, uniforms: {} } as WebGLProgramParametersWithUniforms;
  weapon.onBeforeCompile(shader, {} as WebGLRenderer);
  expect(weapon.defines?.['PLAYER_WEAPON']).toBe('');
  expect(shader.uniforms['playerMetalnessTransitionBias']!.value).toBe(1.332);
  expect(shader.uniforms['brdfLut']).toBe(world.brdfLut);
  expect(shader.fragmentShader).toContain('endpoints.y - endpoints.x');
  expect(shader.fragmentShader).toContain('return f0 * dfg.x + dfg.y;');
  expect(shader.fragmentShader).toContain('fresnel * ndfVis * noL * compensation');
  expect(shader.fragmentShader).toContain('vec3 dielectric = vec3(0.02);');
  const lut = new DataTexture(new Uint16Array(64 * 64 * 2), 64, 64, RGFormat, HalfFloatType);
  setPlayerAtmosphere(world, { environmentBrdf: lut } as unknown as MapSceneObjects);
  expect(shader.uniforms['brdfLut']!.value).toBe(lut);
  expect(world.hasPlayerBrdf.value).toBe(true);
  setPlayerAtmosphere(world, null);
  expect(world.brdfLut.value).toBeNull();
  expect(world.hasPlayerBrdf.value).toBe(false);
  lut.dispose();
  weapon.dispose();
});

it('uses both authored gloss axes and applies masked skin diffuse independently of the sun specular gate', () => {
  const lookup = vi.fn(() => new Texture());
  const native = createPlayerMaterial({
    ...material,
    anisotropicGloss: 3,
    skinScattering: { mask: 4, diffuseFalloff: 5, curvatureScale: 1.5, normalSoftness: [0.4, 0.3, 0.2] },
  }, lookup, playerLightingUniforms());
  const shader = { ...ShaderLib.basic, uniforms: {} } as WebGLProgramParametersWithUniforms;
  native.onBeforeCompile(shader, {} as WebGLRenderer);
  expect(lookup.mock.calls).toEqual([[0, true], [1, false], [2, false], [3, false], [4, false], [5, true]]);
  expect(shader.uniforms['playerCurvatureScale']!.value).toBe(1.5);
  expect(native.defines?.['PLAYER_ANISOTROPY']).toBe('');
  expect(native.defines?.['PLAYER_SKIN']).toBe('');
  expect(shader.fragmentShader).toContain('dot(h, tangent) / alpha.x, dot(h, bitangent) / alpha.y');
  expect(shader.fragmentShader).toContain('texture2D(playerSssMask, vPlayerSurfaceUv).g');
  expect(shader.fragmentShader).toContain('baseDiffuse * (1.0 - fresnel) * diffuseSun + fresnel * ndfVis * noL');
  native.dispose();
});
