import { DataTexture, HalfFloatType, RGFormat, ShaderLib, Texture, type WebGLProgramParametersWithUniforms, type WebGLRenderer } from 'three';
import { expect, it, vi } from 'vitest';

import type { SkinnedMaterial } from '../../data/playerAssetBinary';
import { createBakedLocalLightUniforms } from './mapLocalLights';
import type { MapSceneObjects } from './mapSceneObjects';
import {
  createPlayerMaterial, playerLightingUniforms, setPlayerAtmosphere, setPlayerBakedLocalLights, viewmodelLightingUniforms,
} from './playerMaterials';

const material: SkinnedMaterial = {
  texture: 0, normal: 1, normalRoughnessInBlue: false, roughnessMetalness: 2,
  metalnessRange: [0, 1], metalnessTransitionBias: 2, occlusion: 2, occlusionChannel: 'b',
  tint: [1, 1, 1], alpha: 'opaque', alphaCutoff: 0.5, additive: false, twoSided: false, metal: 'none', label: null,
};

it('binds changing map light selections to compiled world and viewmodel shaders', () => {
  const world = playerLightingUniforms();
  const map = createBakedLocalLightUniforms([]);
  const variants = [undefined, viewmodelLightingUniforms()].map((viewmodel) => {
    const actor = createPlayerMaterial(material, () => new Texture(), world, undefined, viewmodel);
    const shader = { ...ShaderLib.basic, uniforms: {} } as WebGLProgramParametersWithUniforms;
    // oxlint-disable-next-line typescript/no-unsafe-class-instance-assignment -- onBeforeCompile only patches shader source and uniforms; the renderer argument is an unused stub
    actor.onBeforeCompile(shader, {} as WebGLRenderer);
    expect(shader.uniforms['mapLocalLightCount']!.value).toBe(0);
    expect(shader.uniforms['uDynamicPointCount']).toBe(world.uDynamicPointCount);
    expect(shader.fragmentShader).toContain('mapBakedLocalLights(worldPosition, playerNormal, view');
    return { actor, shader };
  });
  setPlayerBakedLocalLights(world, map.uniforms);
  map.uniforms.mapLocalLightCount.value = 3;
  for (const { shader } of variants) {
    expect(shader.uniforms['mapLocalLightData']!.value).toBe(map.uniforms.mapLocalLightData.value);
    expect(shader.uniforms['mapLocalLightCount']!.value).toBe(3);
  }
  setPlayerBakedLocalLights(world, null);
  for (const { actor, shader } of variants) {
    expect(shader.uniforms['mapLocalLightData']!.value).toBeNull();
    expect(shader.uniforms['mapLocalLightCount']!.value).toBe(0);
    actor.dispose();
  }
  map.dispose();
});

it('shares directional probes and samples the packed roughness, metalness, AO and cloth in linear space', () => {
  const world = playerLightingUniforms();
  const eye = viewmodelLightingUniforms();
  const lookup = vi.fn(() => new Texture());
  const native = createPlayerMaterial(material, lookup, world, undefined, eye);
  const shader = { ...ShaderLib.basic, uniforms: {} } as WebGLProgramParametersWithUniforms;
  // oxlint-disable-next-line typescript/no-unsafe-class-instance-assignment -- onBeforeCompile only patches shader source and uniforms; the renderer argument is an unused stub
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
  // oxlint-disable-next-line typescript/no-unsafe-class-instance-assignment -- onBeforeCompile only patches shader source and uniforms; the renderer argument is an unused stub
  weapon.onBeforeCompile(shader, {} as WebGLRenderer);
  expect(weapon.defines?.['PLAYER_WEAPON']).toBe('');
  expect(shader.uniforms['playerMetalnessTransitionBias']!.value).toBe(1.332);
  expect(shader.uniforms['brdfLut']).toBe(world.brdfLut);
  expect(shader.fragmentShader).toContain('* 0.984375 + 0.0078125');
  expect(shader.fragmentShader).toContain('mix(vec3(endpoints.x), vec3(endpoints.y), f0)');
  expect(shader.fragmentShader).toContain('f0 + (1.0 - f0) * 0.0476190485060215');
  expect(shader.fragmentShader).toContain('fresnel * ndfVis * noL * compensation');
  expect(shader.fragmentShader).toContain('vec3 dielectric = vec3(0.02);');
  expect(shader.fragmentShader).toContain('radiance *= min(directionalIrradiance / max(capturedIrradiance, 0.01), maxGain);');
  expect(shader.fragmentShader).toContain('indirect += indirectFresnel * radiance * occlusion;');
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

it('binds authored holo spectra before evaluating the weapon BRDF', () => {
  const lighting = playerLightingUniforms();
  const mask = new DataTexture(new Uint8Array([255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255]), 3, 1);
  const compile = (source: Parameters<typeof createPlayerMaterial>[0], weapon: boolean) => {
    const actor = createPlayerMaterial(source, () => new Texture(), lighting, undefined, undefined, weapon);
    const shader = { ...ShaderLib.basic, uniforms: {} } as WebGLProgramParametersWithUniforms;
    // oxlint-disable-next-line typescript/no-unsafe-class-instance-assignment -- onBeforeCompile only patches shader source and uniforms; the renderer argument is an unused stub
    actor.onBeforeCompile(shader, {} as WebGLRenderer);
    return { actor, shader };
  };
  const paper = compile(material, true);
  const spectrum = new Texture();
  const source = { ...material, stickerLayers: { data: mask, colour: spectrum, projectionSize: [3, 1] as const,
    finishes: [{ kind: 'holo' as const, levelsBoost: [0.05, 0.6215, 0.85, 1] as const,
      sizeAndFit: [32, 16, 1 / 63, 1] as const }] } };
  const finish = compile(source, true);
  const nonWeapon = compile(source, false);
  for (const { actor, shader } of [paper, nonWeapon]) {
    expect(actor.defines).not.toHaveProperty('PLAYER_STICKER_FINISH');
    expect(shader.uniforms).not.toHaveProperty('playerStickerColour');
  }
  expect(finish.actor.defines?.['PLAYER_STICKER_FINISH']).toBe('');
  expect(finish.shader.uniforms['playerStickerData']!.value).toBe(mask);
  expect(finish.shader.uniforms['playerStickerColour']!.value).toBe(spectrum);
  const fragment = finish.shader.fragmentShader;
  expect(fragment).toContain('spectrumUv.x += dot(view, n) + dot(view, lightAxis)');
  expect(fragment.indexOf('albedo += stickerHolo(')).toBeLessThan(fragment.indexOf('vec3 f0 = mix'));
  for (const { actor } of [paper, finish, nonWeapon]) actor.dispose();
  mask.dispose();
  spectrum.dispose();
});

it('uses both authored gloss axes and applies masked skin diffuse independently of the sun specular gate', () => {
  const lookup = vi.fn(() => new Texture());
  const native = createPlayerMaterial({
    ...material,
    anisotropicGloss: 3,
    skinScattering: { mask: 4, diffuseFalloff: 5, curvatureScale: 1.5, normalSoftness: [0.4, 0.3, 0.2] },
  }, lookup, playerLightingUniforms());
  const shader = { ...ShaderLib.basic, uniforms: {} } as WebGLProgramParametersWithUniforms;
  // oxlint-disable-next-line typescript/no-unsafe-class-instance-assignment -- onBeforeCompile only patches shader source and uniforms; the renderer argument is an unused stub
  native.onBeforeCompile(shader, {} as WebGLRenderer);
  expect(lookup.mock.calls).toEqual([[0, true], [1, false], [2, false], [3, false], [4, false], [5, true]]);
  expect(shader.uniforms['playerCurvatureScale']!.value).toBe(1.5);
  expect(native.defines?.['PLAYER_ANISOTROPY']).toBe('');
  expect(native.defines?.['PLAYER_SKIN']).toBe('');
  expect(shader.fragmentShader).toContain('dot(h, tangent) / alpha.x, dot(h, bitangent) / alpha.y');
  expect(shader.fragmentShader).toContain('texture2D(playerSssMask, vPlayerSurfaceUv).g');
  expect(shader.fragmentShader).toContain('float softness = playerNormalSoftness[i];');
  expect(shader.fragmentShader).toContain('#pragma unroll_loop_start');
  expect(shader.fragmentShader).toContain('softness *= skinMask;');
  expect(shader.fragmentShader).toContain('baseDiffuse * diffuseSun + fresnel * ndfVis * noL');
  expect(shader.fragmentShader).toContain('baseDiffuse * (1.0 - fresnel) * diffuseSun + fresnel * ndfVis * noL');
  native.dispose();
});
