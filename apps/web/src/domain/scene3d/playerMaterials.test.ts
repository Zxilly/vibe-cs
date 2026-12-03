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
  expect(shader.fragmentShader).toContain('vec3 single = f0 * dfg.x + dfg.y;');
  expect(shader.fragmentShader).toContain('return single / max(1.0 - average * missing');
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

it('gates angular sticker reflectance on an explicit finish mask on a weapon', () => {
  const lighting = playerLightingUniforms();
  const mask = new DataTexture(new Uint8Array([255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255]), 3, 1);
  const compile = (source: Parameters<typeof createPlayerMaterial>[0], weapon: boolean) => {
    const actor = createPlayerMaterial(source, () => new Texture(), lighting, undefined, undefined, weapon);
    const shader = { ...ShaderLib.basic, uniforms: {} } as WebGLProgramParametersWithUniforms;
    actor.onBeforeCompile(shader, {} as WebGLRenderer);
    return { actor, shader };
  };
  const paper = compile(material, true);
  const finish = compile({ ...material, stickerFinishMask: mask }, true);
  const nonWeapon = compile({ ...material, stickerFinishMask: mask }, false);
  for (const { actor, shader } of [paper, nonWeapon]) {
    expect(actor.defines).not.toHaveProperty('PLAYER_STICKER_FINISH');
    expect(shader.uniforms).not.toHaveProperty('playerStickerFinishMask');
  }
  expect(finish.actor.defines?.['PLAYER_STICKER_FINISH']).toBe('');
  expect(finish.shader.uniforms['playerStickerFinishMask']!.value).toBe(mask);
  const fragment = finish.shader.fragmentShader;
  expect(fragment).toContain('playerStickerReflectance(vPlayerSurfaceUv, noV, playerRoughness)');
  expect(fragment).toContain('finish.r * (spectrum - 1.0)');
  expect(fragment).toContain('finish.g * 1.5 * sparkle + finish.b * 0.35 * grazing * grazing');
  expect(fragment).toContain('abs(noV - seed.x)');
  expect(fragment).toContain('radiance *= stickerReflectance');
  expect(fragment).toContain('fresnel *= stickerReflectance');
  expect(fragment).toContain('localSpecular *= stickerReflectance');
  for (const { actor } of [paper, finish, nonWeapon]) actor.dispose();
  mask.dispose();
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
  expect(shader.fragmentShader).toContain('float softness = playerNormalSoftness[i];');
  expect(shader.fragmentShader).toContain('#pragma unroll_loop_start');
  expect(shader.fragmentShader).toContain('softness *= skinMask;');
  expect(shader.fragmentShader).toContain('baseDiffuse * diffuseSun + fresnel * ndfVis * noL');
  expect(shader.fragmentShader).toContain('baseDiffuse * (1.0 - fresnel) * diffuseSun + fresnel * ndfVis * noL');
  native.dispose();
});
