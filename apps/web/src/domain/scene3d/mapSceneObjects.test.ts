import { ClampToEdgeWrapping, LinearFilter, MeshBasicMaterial, NoColorSpace, Plane, Sphere, SRGBColorSpace, type Material, type Texture, type Vector2, type Vector3 } from 'three';
import { describe, expect, it } from 'vitest';

import { decodeMapScene, type MapScene } from '../../data/mapSceneBinary';
import { litFromBehind } from '../../data/vmsc/materials';
import { mockMapScene } from '../../dev/mockMapScene';
import { compileMaterial, goldenMapScene, surfaceMeshes } from './mapScene.testing';
import { surfaceProgram } from './mapSceneMaterials';
import { createMapSceneObjects } from './mapSceneObjects';

describe.each<[string, () => MapScene]>([['the dev mock', () => decodeMapScene(mockMapScene())], ['the golden fixture', goldenMapScene]])(
  'the objects of %s', (_, load) => {
    it('give every surface its streams and textures, and release all of them', () => {
      const map = load();
      const objects = createMapSceneObjects(map, [new Plane()], [new Plane()]);
      const meshes = [...surfaceMeshes(objects.root), ...surfaceMeshes(objects.background!.scene)];
      const batches = [...map.batches, ...map.sky!.batches];
      expect(meshes).toHaveLength(batches.length);
      const owned = new Set<{ addEventListener(type: 'dispose', listener: () => void): void }>();
      meshes.forEach((mesh, index) => {
        const { light, lightmapUvs, shadows, backLight, material: data } = batches[index]!;
        const { blend, water, projected, keepBackNormals, transmissive, unlit, fog } = map.materials[data]!;
        const attributes = mesh.geometry.attributes;
        // A batch has lightmap coordinates or baked shadows, never both; one stream carries either.
        expect(lightmapUvs === null || shadows === null).toBe(true);
        expect([attributes['mapLight'] !== undefined, attributes['mapLightSource']?.array]).toEqual([light !== null, lightmapUvs ?? shadows ?? undefined]);
        // One height layer alone is not weighted.
        const weighted = (blend?.kind === 'height' && blend.layers.length > 1) || blend?.kind === 'mask';
        expect(attributes['mapPaint'] !== undefined).toBe(water !== null || weighted);
        expect(attributes['mapUv2'] !== undefined).toBe(blend?.kind === 'height' || blend?.kind === 'decal');
        expect(attributes['mapColor'] !== undefined).toBe(blend?.kind === 'height');
        // Every lit batch binds the light off its back, zeros where it has none: a lightmapped one goes without.
        const bound = attributes['mapBackLight']?.array;
        expect(bound === undefined ? 'none' : bound === backLight ? 'own' : bound.every((value, at) => value === (at % 4 === 3 ? 255 : 0)) && 'zero')
          .toBe(light === null ? 'none' : backLight === null ? 'zero' : 'own');
        expect(backLight === null || (litFromBehind(map.materials[data]!) && lightmapUvs === null)).toBe(true);
        const material = mesh.material as Material;
        // The shader declares exactly the streams the geometry binds; an unbound one would read as black.
        const defined = (name: string) => material.defines?.[name] !== undefined;
        expect([defined('MAP_PAINT'), defined('MAP_SECOND_UV'), defined('MAP_BLEND_HEIGHT')])
          .toEqual([attributes['mapPaint'] !== undefined, attributes['mapUv2'] !== undefined, attributes['mapColor'] !== undefined]);
        // Lit surfaces are shaded with the vertex normals their one position stream carries.
        expect(attributes['mapPosition']).toBe(attributes['position']);
        expect(defined('MAP_VERTEX_NORMAL')).toBe(!unlit);
        expect(!unlit).toBe(light !== null);
        // Lit surfaces of the map and its 3D skybox alike shade the run-time lights, which reach none of the skybox.
        const main = index < map.batches.length;
        expect(defined('MAP_LIGHTS')).toBe(light !== null && map.lighting.lights.length > 0);
        expect(defined('MAP_LIGHT_SOURCE')).toBe(attributes['mapLightSource'] !== undefined);
        // The program variant follows the material: projection, layer count and seam effects.
        const height = blend?.kind === 'height' ? blend : null;
        const biplanar = projected || (height !== null && (height.layers.some((layer) => layer.uvSet === 0) || height.overlay?.uvSet === 0));
        expect([defined('MAP_PROJECTED'), defined('MAP_BIPLANAR'), defined('MAP_BLEND_EFFECTS'), material.defines?.['MAP_LAYERS']])
          .toEqual([projected, biplanar, height?.layers.some((layer) => layer.effects !== null) ?? false, height?.layers.length]);
        const { alpha, selfIllum, colorAdjust, colorBoost, tintMaskLayers, depthWrite, depthTest } = map.materials[data]!;
        expect(defined('MAP_LAYER_TINTS')).toBe(tintMaskLayers);
        // Transmission and the light off the back are uniforms, in every lit program without a layer blend, water or
        // projection: no program of their own.
        expect(Object.keys(material.defines ?? {}).filter((name) => /TRANSMISSIVE|BEHIND|BACK/.test(name))).toEqual([]);
        // Opaque surfaces with a faded vertex fade out by their vertex alpha; a height blend's alpha is no fade, and
        // water is blended.
        const faded = batches[index]!.tints?.some((value, channel) => channel % 4 === 3 && value < 255) ?? false;
        expect(defined('MAP_VERTEX_FADE')).toBe(alpha === 'opaque' && blend?.kind !== 'height' && water === null && faded);
        expect([material.depthWrite, material.depthTest]).toEqual([depthWrite, depthTest]);
        owned.add(mesh.geometry).add(material);
        const { uniforms } = compileMaterial(material);
        expect(uniforms['colorBoost']!.value).toBe(colorBoost);
        // Uniforms, so that the material shares its program with others.
        expect([uniforms['keepBackNormals']!.value, uniforms['lightmapped']!.value, uniforms['fogMode']!.value])
          .toEqual([keepBackNormals, lightmapUvs !== null, ['tint', 'fade', 'mod2x', 'premixed', 'glass'].indexOf(fog)]);
        expect(Object.keys(material.defines ?? {}).filter((name) => name.startsWith('MAP_FOG'))).toEqual([]);
        // The light from behind comes through the albedo, or through a texture of its own, colour adjusted or not.
        expect([uniforms['transmissive']!.value, uniforms['transmissiveMapped']!.value, uniforms['transmissiveAdjusted']!.value, uniforms['backLit']!.value])
          .toEqual([transmissive !== null, transmissive?.texture != null, transmissive?.colorAdjust != null, backLight !== null]);
        expect(uniforms['transmissiveAdjust']!.value).toEqual(Float32Array.from(transmissive?.colorAdjust ?? Array.from({ length: 12 }, () => 0)));
        expect((uniforms['transmissiveMap']!.value as Texture).colorSpace).toBe(SRGBColorSpace);
        expect([uniforms['selfIlluminated']!.value, uniforms['colorAdjusted']!.value, uniforms['colorAdjustClamped']!.value])
          .toEqual([selfIllum !== null, colorAdjust !== null, map.materials[data]!.colorAdjustClamped]);
        // The skybox's grid of the lights has no cells.
        const grid = uniforms['lightGridSize']?.value as number[] | undefined;
        expect(grid?.every((cells) => cells > 0)).toBe(map.lighting.lights.length === 0 ? undefined : main);
        // A self illumination mask is colour, read as sRGB; its scale is linear as stored.
        expect((uniforms['selfIllumMask']!.value as Texture).colorSpace).toBe(SRGBColorSpace);
        expect((uniforms['selfIllumScale']!.value as Vector3).toArray()).toEqual(selfIllum?.scale ?? [0, 0, 0]);
        expect(uniforms['colorAdjust']!.value).toEqual(colorAdjust === null ? new Float32Array(12) : Float32Array.from(colorAdjust));
        // A projection only scales, by the diagonal of the material's affine.
        const { uv } = map.materials[data]!;
        expect(uniforms['projectedScale']!.value).toEqual([uv[0], uv[4]]);
        // Nothing shows through the 3D skybox's water, by a uniform, so that it shares the map's programs; the glint's
        // normal multiple and bloom boost are the material's.
        expect([uniforms['waterBody']?.value, uniforms['waterSpecular']?.value]).toEqual(water === null ? [undefined, undefined] : [
          [water.fogShadowStrength, water.darkening, main ? 1 : map.sky!.camera.scale, main ? 0 : 1],
          [water.specularNormalMultiple, water.bloomBoostStrength, water.bloomBoostThreshold],
        ]);
        for (const { value } of Object.values(uniforms)) {
          expect(value).not.toBeUndefined();
          if ((value as Texture | null)?.isTexture) owned.add(value as Texture);
        }
        if (lightmapUvs === null) return;
        // The probes' irradiance stands in where the baker left the lightmap unlit, and only there; the share of the
        // sun stays the lightmap's.
        expect(material.defines).toMatchObject({ MAP_LIGHT_SOURCE: '', MAP_LIGHT_VERTEX: '' });
        const { fragmentShader } = compileMaterial(material);
        expect(fragmentShader).toContain('#define MAP_UNBAKED_BELOW (1.0 / 1024.0)\n  #define MAP_BAKED_FROM (1.0 / 256.0)');
        expect(fragmentShader).toContain('1.0 - smoothstep(MAP_UNBAKED_BELOW, MAP_BAKED_FROM, max(max(baked.r, baked.g), baked.b) / probes)');
        expect(fragmentShader).toContain('light = vec4(mix(baked.rgb, vMapLight.rgb, unbaked), baked.a);');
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

    it('light a surface from behind: its back faces off its back, and through it in its transmissive colour', () => {
      const map = load();
      const objects = createMapSceneObjects(map, [new Plane()], [new Plane()]);
      const meshes = surfaceMeshes(objects.root);
      const through = meshes.filter((_, index) => map.materials[map.batches[index]!.material]!.transmissive !== null);
      expect(through.length).toBeGreaterThan(0);
      for (const mesh of through) {
        // The albedo takes the light in front, the transmissive colour the light from behind; the light of the back
        // faces is the back stream's.
        const shader = compileMaterial(mesh.material as Material);
        expect(shader.fragmentShader).toContain('#define MAP_LIT_FROM_BEHIND');
        expect(shader.fragmentShader).toContain('outgoingLight *= inFront + direct;\n      if (transmissive) outgoingLight += transmitted * (fromBehind + behind);');
        expect(shader.fragmentShader).toContain('if (backLit && !(gl_FrontFacing || keepBackNormals)) {\n        inFront = vMapBackLight;');
        expect(shader.vertexShader).toContain('vMapBackLight = mapBackLight.rgb * mapBackLight.rgb * MAP_LIGHT_RANGE;');
      }
      objects.dispose();
    });

    it('bound every surface in world space by the sphere of its world box, which culling and picking scale to', () => {
      const objects = createMapSceneObjects(load(), [new Plane()], [new Plane()]);
      objects.root.updateMatrixWorld(true);
      objects.background!.scene.updateMatrixWorld(true);
      for (const mesh of [...surfaceMeshes(objects.root), ...surfaceMeshes(objects.background!.scene)]) {
        const box = mesh.geometry.boundingBox!.clone().applyMatrix4(mesh.matrixWorld);
        const sphere = mesh.geometry.boundingSphere!.clone().applyMatrix4(mesh.matrixWorld);
        const expected = box.getBoundingSphere(new Sphere());
        expect(sphere.center.distanceTo(expected.center)).toBeLessThan(1e-3 * (1 + expected.radius));
        expect(sphere.radius).toBeCloseTo(expected.radius, 3);
      }
      objects.dispose();
    });

    // What Three links for them is asserted by the render check, for the opaque surfaces the sort orders.
    it('number the surfaces alike exactly where their defines, side, alpha test and clipping agree', () => {
      const objects = createMapSceneObjects(load(), [new Plane()], [new Plane()]);
      const variants = new Map<number, string>();
      for (const { material } of [...surfaceMeshes(objects.root), ...surfaceMeshes(objects.background!.scene)]) {
        const { defines, side, alphaTest, clippingPlanes } = material as Material;
        const variant = JSON.stringify([defines, side, alphaTest > 0, clippingPlanes?.length ?? 0]);
        const program = surfaceProgram(material as Material);
        expect(program).toBeGreaterThan(0);
        expect(variants.get(program) ?? variant).toBe(variant);
        variants.set(program, variant);
      }
      expect(new Set(variants.values()).size).toBe(variants.size);
      objects.dispose();
    });
  });

it('leaves materials other than surfaces unnumbered, before every surface', () => {
  expect(surfaceProgram(new MeshBasicMaterial())).toBe(0);
});

it('scrolls a self illumination mask on top of the colour coordinates', () => {
  const map = goldenMapScene();
  const objects = createMapSceneObjects(map, [new Plane()], [new Plane()]);
  const glowing = map.batches.findIndex((batch) => map.materials[batch.material]!.selfIllum !== null);
  const { uniforms } = compileMaterial(surfaceMeshes(objects.root)[glowing]!.material as Material);
  const offset = uniforms['selfIllumOffset']!.value as Vector2;
  expect(offset.toArray()).toEqual([0, 0]);
  // A quarter of the mask per second, wrapped.
  objects.setTime(5);
  expect(offset.toArray()).toEqual([0.25, 0]);
  objects.dispose();
});
