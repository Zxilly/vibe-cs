import { readFileSync } from 'node:fs';

import {
  ClampToEdgeWrapping, LinearFilter, NoColorSpace, Plane, ShaderLib,
  type Material, type Mesh, type Object3D, type Texture, type WebGLProgramParametersWithUniforms, type WebGLRenderer,
} from 'three';
import { describe, expect, it } from 'vitest';

import { decodeMapScene, type MapScene } from '../../data/mapSceneBinary';
import { mockMapScene } from '../../dev/mockMapScene';
import { createMapSceneObjects } from './mapSceneObjects';

const golden = () => decodeMapScene(Uint8Array.from(
  readFileSync(new URL('../../../../../crates/source-assets/tests/fixtures/map_scene.vmsc', import.meta.url)),
).buffer);

/** Surfaces only: the sky cube's box has no tint. */
function surfaces(root: Object3D): Mesh[] {
  const meshes: Mesh[] = [];
  root.traverse((object) => {
    if ((object as Mesh).isMesh && (object as Mesh).geometry.getAttribute('tint') !== undefined) meshes.push(object as Mesh);
  });
  return meshes;
}

function compile(material: Material) {
  const shader = { uniforms: {}, vertexShader: ShaderLib.basic.vertexShader, fragmentShader: ShaderLib.basic.fragmentShader } as WebGLProgramParametersWithUniforms;
  material.onBeforeCompile(shader, null as unknown as WebGLRenderer);
  return shader;
}

describe.each<[string, () => MapScene]>([['the dev mock', () => decodeMapScene(mockMapScene())], ['the golden fixture', golden]])(
  'the objects of %s', (_, load) => {
    it('give every surface its streams and textures, and release all of them', () => {
      const map = load();
      const objects = createMapSceneObjects(map, [new Plane()]);
      const meshes = [...surfaces(objects.root), ...surfaces(objects.background!.scene)];
      const batches = [...map.batches, ...map.sky!.batches];
      expect(meshes).toHaveLength(batches.length);
      const owned = new Set<{ addEventListener(type: 'dispose', listener: () => void): void }>();
      meshes.forEach((mesh, index) => {
        const { light, lightmapUvs, material: data } = batches[index]!;
        const { blend, water } = map.materials[data]!;
        const attributes = mesh.geometry.attributes;
        expect([attributes['mapLight'] !== undefined, attributes['mapLightmapUv'] !== undefined]).toEqual([light !== null, lightmapUvs !== null]);
        expect(attributes['mapPaint'] !== undefined).toBe(water !== null || blend?.kind === 'height' || blend?.kind === 'mask');
        expect(attributes['mapUv2'] !== undefined).toBe(blend?.kind === 'height' || blend?.kind === 'decal');
        expect(attributes['mapColor'] !== undefined).toBe(blend?.kind === 'height');
        const material = mesh.material as Material;
        owned.add(mesh.geometry).add(material);
        const { uniforms } = compile(material);
        for (const { value } of Object.values(uniforms)) {
          expect(value).not.toBeUndefined();
          if ((value as Texture | null)?.isTexture) owned.add(value as Texture);
        }
        if (lightmapUvs === null) return;
        // The probes' irradiance stands in where the baker left the lightmap unlit, and only there; the share of the
        // sun stays the lightmap's.
        expect(material.defines).toMatchObject({ MAP_LIGHT_LIGHTMAP: '', MAP_LIGHT_VERTEX: '' });
        const { fragmentShader } = compile(material);
        expect(fragmentShader).toContain('1.0 - smoothstep(1.0 / 1024.0, 1.0 / 256.0, max(max(baked.r, baked.g), baked.b) / probes)');
        expect(fragmentShader).toContain('return vec4(mix(baked.rgb, vMapLight.rgb, unbaked), baked.a);');
        // One level of an atlas: neighbouring charts must not be pulled in.
        for (const name of ['irradianceMap', 'shadowMap']) {
          const texture = uniforms[name]!.value as Texture;
          expect([texture.wrapS, texture.minFilter, texture.anisotropy, texture.colorSpace]).toEqual([ClampToEdgeWrapping, LinearFilter, 1, NoColorSpace]);
        }
      });
      const released = new Set<unknown>();
      for (const value of owned) value.addEventListener('dispose', () => released.add(value));
      objects.dispose();
      expect(released.size).toBe(owned.size);
    });
  });
