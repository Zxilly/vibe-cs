import { readFileSync } from 'node:fs';

import {
  ClampToEdgeWrapping, LinearFilter, NoColorSpace, PerspectiveCamera, Plane, ShaderLib, Vector3,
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

it('culls spatial sections and coalesces adjacent visible ranges without changing their indices', () => {
  const scene = decodeMapScene(mockMapScene());
  const starts = [0, 4, 96, 8];
  const map: MapScene = {
    ...scene, origin: [0, 0, 0], step: [1, 1, 1], sky: null,
    materials: [{ ...scene.materials[0]!, alpha: 'opaque', blend: null, water: null }],
    batches: [{
      ...scene.batches[0]!, material: 0, overlay: false, light: null, lightmapUvs: null,
      positions: Uint16Array.from(starts.flatMap((x) => [x, 0, 0, x + 2, 0, 0, x, 0, 2])),
      uvs: new Uint16Array(starts.length * 6), tints: null,
      indices: Uint16Array.from({ length: starts.length * 3 }, (_, i) => i),
      sections: starts.map((x) => ({ indexCount: 3, min: [x, 0, 0] as const, max: [x + 2, 0, 2] as const })),
    }],
  };
  const cutaway = new Plane(new Vector3(0, -1, 0), 10);
  const objects = createMapSceneObjects(map, [cutaway]);
  const mesh = surfaces(objects.root)[0]!;
  const camera = new PerspectiveCamera(24, 1, 1, 1000);
  camera.position.z = 80;
  objects.setView(camera);
  expect(mesh.visible).toBe(true);
  expect(mesh.frustumCulled).toBe(false);
  expect(mesh.geometry.groups).toEqual([
    { start: 0, count: 6, materialIndex: 0 },
    { start: 9, count: 3, materialIndex: 0 },
  ]);
  expect(mesh.geometry.getIndex()!.array).toBe(map.batches[0]!.indices);

  camera.position.z = 600;
  objects.setView(camera);
  expect(mesh.geometry.groups).toEqual([{ start: 0, count: 12, materialIndex: 0 }]);
  cutaway.constant = -1;
  objects.setView(camera);
  expect(mesh.visible).toBe(false);
  cutaway.constant = 10;
  objects.setView(camera);
  expect(mesh.visible).toBe(true);
  camera.rotation.y = Math.PI;
  objects.setView(camera);
  expect(mesh.visible).toBe(false);
  objects.dispose();
});
