import { readFileSync } from 'node:fs';

import {
  Box3, BufferAttribute, ClampToEdgeWrapping, Group, LinearFilter, Mesh, NoColorSpace,
  PerspectiveCamera, Plane, Vector3, type BufferGeometry, type Material, type Object3D,
} from 'three';
import { WGSLNodeBuilder, WebGPURenderer, type MeshBasicNodeMaterial } from 'three/webgpu';
import { describe, expect, it } from 'vitest';

import { decodeMapScene, type MapBatch, type MapDynamicProp, type MapScene } from '../../data/mapSceneBinary';
import { mockMapScene } from '../../dev/mockMapScene';
import type { ReplayDynamicProp } from '../../shared/desktop/generated/ReplayDynamicProp';
import type { SurfaceMaterialMeta } from './mapSceneMaterials';
import { buildMapSurfaceQuery, createMapSceneObjects, mapFogUniforms, mapLocalIblUniforms } from './mapSceneObjects';
import { isNodeMaterial } from './tslCommon';

const golden = () => decodeMapScene(Uint8Array.from(
  readFileSync(new URL('../../../../../crates/source-assets/tests/fixtures/map_scene.vmsc', import.meta.url)),
).buffer);

function compileMeshWgsl(mesh: Mesh): { vertexShader: string; fragmentShader: string } {
  const mat = Array.isArray(mesh.material) ? mesh.material[0]! : mesh.material;
  const singleMesh = new Mesh(mesh.geometry, mat);
  const renderer = new WebGPURenderer({ canvas: { width: 1, height: 1, style: {} } as unknown as HTMLCanvasElement });
  const r = renderer as unknown as {
    hasFeature: () => boolean;
    backend: { renderer: unknown; device: { limits: { maxUniformBufferBindingSize: number } } };
  };
  r.hasFeature = () => true;
  r.backend.renderer = renderer;
  r.backend.device = { limits: { maxUniformBufferBindingSize: 65536 } };
  const builder = new WGSLNodeBuilder(singleMesh, renderer) as unknown as {
    camera: PerspectiveCamera;
    build(): void;
    vertexShader: string;
    fragmentShader: string;
  };
  builder.camera = new PerspectiveCamera();
  builder.build();
  return { vertexShader: builder.vertexShader, fragmentShader: builder.fragmentShader };
}

function surfaceMeta(material: Material | Material[]): SurfaceMaterialMeta {
  const single = Array.isArray(material) ? material[0]! : material;
  return single.userData['surfaceMeta'] as SurfaceMaterialMeta;
}

describe('map ragdoll collision', () => {
  const map = decodeMapScene(mockMapScene());
  const { response: _response, ...base } = map.materials[0]!;
  const solid = { ...base, alpha: 'opaque' as const, water: null };
  const batch = (vertices: number[], material = 0, overlay = false): MapBatch => ({
    ...map.batches[0]!, material, overlay, positions: new Uint16Array(vertices),
    indices: Uint16Array.from({ length: vertices.length / 3 }, (_, i) => i), sections: [],
  });
  const floor = batch([0, 0, 0, 10, 0, 0, 0, 10, 0]);
  const stair = batch([4, 0, 4, 10, 0, 4, 4, 10, 4, 4, 0, 0, 4, 0, 4, 4, 10, 0]);
  const wall = batch([0, 0, 0, 0, 10, 0, 0, 0, 10]);
  const query = buildMapSurfaceQuery({
    origin: [-20, 80, 100], step: [2, 3, 1], batches: [floor, stair, wall], materials: [solid],
  });

  it('samples the floor and the upper tread from Source coordinates', () => {
    expect(query.sampleGround(-16, 86, 140)).toBe(100);
    expect(query.sampleGround(-10, 86, 105)).toBe(104);
    expect(query.sampleGround(-10, 86, 100)).toBe(100);
    expect(query.sampleGround(20, 86, 140)).toBeNull();
  });

  it('pushes spheres off the floor, stair riser and wall', () => {
    expect(query.resolveCollision([-16, 86, 101], 2)).toEqual({ normal: [0, 0, 1], depth: 1 });
    expect(query.resolveCollision([-13, 86, 102], 1.5)).toEqual({ normal: [-1, 0, 0], depth: 0.5 });
    expect(query.resolveCollision([-19, 86, 105], 2)).toEqual({ normal: [1, 0, 0], depth: 1 });
    expect(query.resolveCollision([-17, 86, 105], 2)).toBeNull();
  });

  it('uses triangle edges for glancing contacts and ignores visual-only surfaces', () => {
    const edges = buildMapSurfaceQuery({
      origin: [0, 0, 0], step: [1, 1, 1],
      batches: [batch([0, 0, 0, 10, 0, 0, 0, 10, 0]), batch([0, 0, 4, 10, 0, 4, 0, 10, 4], 0, true),
        batch([0, 0, 5, 10, 0, 5, 0, 10, 5], 1), batch([0, 0, 6, 10, 0, 6, 0, 10, 6], 2)],
      materials: [solid, { ...solid, alpha: 'cutout' }, { ...solid, water: map.materials.find((m) => m.water !== null)!.water }],
    });
    expect(edges.sampleGround(1, 1, 10)).toBe(0);
    expect(edges.resolveCollision([1, 1, 5], 0.5)).toBeNull();
    const edge = edges.resolveCollision([4, -1, 1], 2)!;
    expect(edge.normal[0]).toBe(0);
    expect(edge.normal[1]).toBeCloseTo(-Math.SQRT1_2);
    expect(edge.normal[2]).toBeCloseTo(Math.SQRT1_2);
    expect(edge.depth).toBeCloseTo(2 - Math.SQRT2);
  });

  it('finds a slope across BVH leaves and samples the highest surface below the probe', () => {
    const ramp = buildMapSurfaceQuery({
      origin: [0, 0, 0], step: [1, 1, 1], materials: [solid],
      batches: Array.from({ length: 32 }, (_, i) => batch([0, 0, 12 * i, 12, 0, 12 * i + 6, 0, 12, 12 * i])),
    });
    expect(ramp.sampleGround(4, 4, 49)).toBe(50);
    expect(ramp.sampleGround(4, 4, 46)).toBe(38);
    const contact = ramp.resolveCollision([4, 4, 51], 2)!;
    expect(contact.normal[0]).toBeCloseTo(-1 / Math.sqrt(5));
    expect(contact.normal[2]).toBeCloseTo(2 / Math.sqrt(5));
    expect(contact.depth).toBeCloseTo(2 - 2 / Math.sqrt(5));
  });
});

/** Surfaces only: the sky cube's box has no tint. */
function surfaces(root: Object3D): Mesh[] {
  const meshes: Mesh[] = [];
  root.traverse((object) => {
    if (object instanceof Mesh && object.geometry.getAttribute('tint') !== undefined) meshes.push(object);
  });
  return meshes;
}

describe('dynamic map props', () => {
  const source = decodeMapScene(mockMapScene());
  const asset = (entityIndex: number, pivotOrigin: MapDynamicProp['pivotOrigin'], options: Partial<MapDynamicProp> = {}): MapDynamicProp => ({
    entityIndex, pivotOrigin, kind: 'breakable', classname: 'func_breakable', name: null,
    hammerUniqueId: null, model: null, initialAngles: [0, 0, 0], initiallyVisible: true,
    health: 1, spawnflags: null, distance: null, origin: [0, 0, 0], step: [1, 1, 1],
    batches: [{
      ...source.batches[0]!, material: 0, overlay: false, sections: [],
      positions: new Uint16Array([0, 0, 0, 10, 0, 0, 0, 10, 0]), indices: new Uint16Array([0, 1, 2]),
    }],
    ...options,
  });
  const track = (id: number, spawn_origin: ReplayDynamicProp['spawn_origin'], options: Partial<ReplayDynamicProp> = {}): ReplayDynamicProp => ({
    id, kind: 'breakable', name: null, spawn_origin, spawn_angles: [0, 0, 0],
    states: [
      { tick: 10, intact: false, angles: [0, 0, 0], interpolate: false },
      { tick: 30, intact: true, angles: [0, 0, 0], interpolate: false },
    ], ...options,
  });
  const map = (dynamicProps: MapDynamicProp[]) => createMapSceneObjects({
    ...source, batches: [], sky: null,
    materials: [{ ...source.materials[0]!, alpha: 'opaque', blend: null, water: null }], dynamicProps,
  }, []);

  it('matches kind and the nearest spawn one-to-one, with a unique targetname fallback', () => {
    const scene = map([asset(1, [0, 0, 0]), asset(2, [4, 0, 0]), asset(3, [100, 0, 0], { name: 'shutter' }), asset(4, [200, 0, 0])]);
    scene.updateDynamicProps([track(1, [3, 0, 0]), track(2, [0, 0, 0], { kind: 'rotating_door' }),
      track(3, [130, 0, 0], { name: 'shutter' }), track(4, [209, 0, 0])], 10);
    expect([1, 2, 3, 4].map((id) => scene.root.getObjectByName(`dynamic-prop:${id}`)!.visible)).toEqual([true, false, false, true]);
    scene.dispose();
  });

  it('restores a breakable and its collision and shadow at the same absolute tick on repeated and reverse seeks', () => {
    const scene = map([asset(5, [24, -39, 18])]);
    const group = scene.root.getObjectByName('dynamic-prop:5')!;
    const shadow = scene.sunCasters.dynamicRoot.children[0]!;
    const tracks = [track(1, [24, -39, 18])];
    const { surfaceQuery } = scene;
    expect(group.position.toArray()).toEqual([24, 18, 39]);
    expect(surfaces(group)).toHaveLength(1);
    for (const [tick, intact] of [[9.999, true], [10, false], [10, false], [30, true], [10, false], [9.999, true]] as const) {
      scene.updateDynamicProps(tracks, tick);
      expect(group.visible).toBe(intact);
      expect(shadow.visible).toBe(intact);
      expect(surfaceQuery.sampleGround(26, -37, 23)).toBe(intact ? 18 : null);
      expect(surfaceQuery.resolveCollision([26, -37, 19], 2)).toEqual(intact ? { depth: 1, normal: [0, 0, 1] } : null);
      expect(surfaceQuery.sampleGround(26, -37, 23, 15)).toBeNull();
      expect(surfaceQuery.sampleGround(26, -37, 23, 31)).toBe(18);
      expect(scene.surfaceQuery).toBe(surfaceQuery);
    }
    scene.dispose();
  });

  it('applies initial Source pitch and roll and swings a door around its pivot with matching collision', () => {
    const scene = map([asset(7, [15, 10, 30], { kind: 'rotatingDoor', initialAngles: [30, 0, 90] })]);
    const group = scene.root.getObjectByName('dynamic-prop:7')!;
    expect(new Vector3(0, 0, -1).applyQuaternion(group.quaternion).toArray()).toEqual([
      expect.closeTo(0.5), expect.closeTo(Math.sqrt(3) / 2), expect.closeTo(0),
    ]);
    const tracks = [track(7, [15, 10, 30], { kind: 'rotating_door', states: [
      { tick: 10, intact: true, angles: [0, 0, 0], interpolate: false },
      { tick: 30, intact: true, angles: [0, 90, 0], interpolate: true },
    ] })];
    scene.updateDynamicProps(tracks, 20);
    expect(new Vector3(1, 0, 0).applyQuaternion(group.quaternion).toArray()).toEqual([
      expect.closeTo(Math.SQRT1_2), expect.closeTo(0), expect.closeTo(-Math.SQRT1_2),
    ]);
    expect(scene.sunCasters.dynamicRoot.children[0]!.quaternion.toArray()).toEqual(group.quaternion.toArray());
    scene.updateDynamicProps(tracks, 30);
    expect(scene.surfaceQuery.resolveCollision([17, 12, 31], 1.5)).toBeNull();
    expect(scene.surfaceQuery.resolveCollision([13, 12, 31], 1.5)?.depth).toBeCloseTo(0.5);
    scene.updateDynamicProps(tracks, 10);
    expect(scene.surfaceQuery.resolveCollision([17, 12, 31], 1.5)?.depth).toBeCloseTo(0.5);
    expect(scene.surfaceQuery.resolveCollision([13, 12, 31], 1.5)).toBeNull();
    scene.dispose();
  });
});

it('binds neutral shared lighting uniforms before a map is installed', () => {
  const reflections = mapLocalIblUniforms(null);
  expect(reflections.mapHasLocalIbl.value).toBe(false);
  expect(reflections.mapHasSky.value).toBe(false);
  const fog = mapFogUniforms(null);
  expect(fog.mapCubemapFog.value.toArray()).toEqual([0, 0, 0]);
  expect(fog.mapCubemapFogAlpha.value).toBe(0);
  expect(fog.mapGradientFog.value.toArray()).toEqual([0, 0, 0, 0]);
});

describe.each<[string, () => MapScene]>([['the dev mock', () => decodeMapScene(mockMapScene())], ['the golden fixture', golden]])(
  'the WebGPU objects of %s', (_, load) => {
    it('gives every surface NodeMaterial its streams, compiles all surfaces + sky backdrop to WGSL, and releases all resources', () => {
      const map = load();
      const objects = createMapSceneObjects(map, [new Plane(new Vector3(0, -1, 0), 1000)]);
      expect(objects.mapPomStrength.value).toBe(1);
      expect(objects.mapClipPlane.value.toArray()).toEqual([0, -1, 0, 1000]);

      const meshes = [...surfaces(objects.root), ...surfaces(objects.background!.scene)];
      const batches = [...map.batches, ...map.dynamicProps!.flatMap((prop) => prop.batches), ...map.sky!.batches];
      expect(meshes).toHaveLength(batches.length);

      const owned = new Set<{ addEventListener(type: 'dispose', listener: () => void): void }>();
      meshes.forEach((mesh, index) => {
        const { light, lightmapUvs, material: data } = batches[index]!;
        const { blend, water } = map.materials[data]!;
        const attributes = mesh.geometry.attributes;
        expect([attributes['mapLight'] !== undefined, attributes['mapLightmapUv'] !== undefined]).toEqual([light !== null, lightmapUvs !== null]);
        expect(attributes['mapPaint'] !== undefined).toBe(water !== null || blend?.kind === 'height' || blend?.kind === 'mask');
        const needsSurfaceUv2 = map.materials[data]!.surfaceLayers.some((layer) =>
          (layer.normalRoughness !== null && layer.normalUvSet === 2) || (layer.occlusion !== null && layer.occlusionUvSet === 2));
        const needsDetailUv2 = map.materials[data]!.response?.detail.some((detail) => detail.uvSet === 2 || detail.maskUvSet === 2) ?? false;
        expect(attributes['mapUv2'] !== undefined).toBe(blend?.kind === 'height' || blend?.kind === 'decal' || (light !== null && (needsSurfaceUv2 || needsDetailUv2)));
        expect(attributes['mapColor'] !== undefined).toBe(blend?.kind === 'height');
        const material = Array.isArray(mesh.material) ? mesh.material[0]! : mesh.material;
        expect(isNodeMaterial(material)).toBe(true);
        owned.add(mesh.geometry).add(material);
        const meta = surfaceMeta(material);
        for (const tex of meta.ownedTextures) owned.add(tex);
        const wgsl = compileMeshWgsl(mesh);
        expect(wgsl.vertexShader.length).toBeGreaterThan(100);
        expect(wgsl.fragmentShader.length).toBeGreaterThan(100);
        expect(Boolean(meta.featureFlags.MAP_LIGHT_LIGHTMAP)).toBe(lightmapUvs !== null);
        expect(wgsl.vertexShader.includes('centroid')).toBe(lightmapUvs !== null);
      });

      // Compile 2D sky backdrop box to WGSL as well
      const backdropMesh = objects.background!.scene.children.find(
        (child): child is Mesh => child instanceof Mesh && child.geometry.getAttribute('tint') === undefined,
      );
      expect(backdropMesh === undefined || isNodeMaterial(backdropMesh.material)).toBe(true);
      expect(backdropMesh === undefined || compileMeshWgsl(backdropMesh).fragmentShader.length > 100).toBe(true);

      const released = new Set<unknown>();
      for (const value of owned) value.addEventListener('dispose', () => released.add(value));
      objects.dispose();
      expect(released.size).toBe(owned.size);
    });
  },
);

it('uses the authored coordinate set and shares packed occlusion with the existing layer sampler', () => {
  const map = decodeMapScene(mockMapScene());
  const height = map.materials.find((material) => material.blend?.kind === 'height')!;
  if (height.blend?.kind !== 'height') throw new Error('height blend fixture');
  const surface = map.materials[0]!.surfaceLayers[0]!;
  const material = {
    ...height,
    surfaceLayers: height.blend.layers.map((layer, index) => ({
      ...surface,
      normalUvSet: 2 as const,
      normalUv: [0, -1, 1, 1, 0, 0] as const,
      occlusion: index === 0 ? layer.texture : layer.height,
      occlusionChannel: index === 0 ? 'a' as const : 'b' as const,
    })),
  };
  const objects = createMapSceneObjects({ ...map, sky: null, materials: [material], batches: [{ ...map.batches[0]!, material: 0 }] }, []);
  const mesh = surfaces(objects.root)[0]!;
  const meta = surfaceMeta(mesh.material);
  expect(meta.surface.layers[0]!.occlusionSource).toBe('color');
  expect(meta.surface.layers[1]!.occlusionSource).toBe('height');
  expect(meta.surface.layers[2]!.occlusionSource).toBe('height');
  expect(meta.surface.layers[0]!.occlusionTexture).toBeNull();
  expect(meta.surface.layers[0]!.normalNode).toBe(meta.surface.layers[1]!.normalNode);
  expect(meta.surface.layers[0]!.normalTexture?.colorSpace).toBe(NoColorSpace);
  expect(meta.surface.layers[0]!.normalUvValues).toEqual([0, -1, 1, 1, 0, 0]);
  expect(mesh.geometry.getAttribute('mapUv2')).toBeDefined();
  compileMeshWgsl(mesh);
  objects.dispose();
});

it('omits constant white R8 occlusion and its second UV while preserving authored normal and roughness', () => {
  const map = decodeMapScene(mockMapScene());
  const source = map.materials[0]!;
  const neutral = map.textures.length;
  const tile = (lowerMip: number) => ({
    encoding: 'r8' as const,
    mips: [
      { width: 4, height: 4, data: new Uint8Array(16).fill(255) },
      { width: 2, height: 2, data: Uint8Array.of(255, lowerMip, 255, 255) },
    ],
  });
  const base = { ...source.surfaceLayers[0]!, occlusionUvSet: 2 as const };
  const layers = [
    { ...base, normalRoughness: null, occlusion: neutral },
    { ...base, occlusion: neutral },
    { ...base, normalRoughness: null, occlusion: neutral + 1 },
  ];
  const objects = createMapSceneObjects({
    ...map, sky: null, textures: [...map.textures, tile(255), tile(254)],
    materials: layers.map((layer) => ({ ...source, surfaceLayers: [layer], response: { ...source.response!, detail: [] } })),
    batches: layers.map((_, material) => ({ ...map.batches[0]!, material })),
  }, []);
  const [whiteOnly, withNormal, variable] = surfaces(objects.root);
  expect(surfaceMeta(whiteOnly!.material).featureFlags).not.toHaveProperty('MAP_SURFACE_LAYERS');
  expect(surfaceMeta(withNormal!.material).featureFlags).toHaveProperty('SURFACE_NORMAL_0');
  expect(surfaceMeta(withNormal!.material).featureFlags).not.toHaveProperty('SURFACE_AO_0');
  expect(withNormal!.geometry.getAttribute('mapUv2')).toBeUndefined();
  expect(surfaceMeta(variable!.material).featureFlags).toHaveProperty('SURFACE_AO_0', 2);
  expect(variable!.geometry.getAttribute('mapUv2')).toBeDefined();
  objects.dispose();
});

it('preserves packed bounds and updates world transforms after the map root is reparented', () => {
  const map = golden();
  const objects = createMapSceneObjects(map, [new Plane()]);
  const scene = new Group();
  const firstParent = new Group();
  const secondParent = new Group();
  firstParent.position.set(17, 23, -19);
  secondParent.rotation.y = Math.PI / 4;
  secondParent.position.set(-4, 8, 11);
  scene.add(firstParent, secondParent);

  const mesh = surfaces(objects.root)[0]!;
  const box = new Box3().setFromBufferAttribute(new BufferAttribute(map.batches[0]!.positions, 3));
  expect(mesh.geometry.boundingBox).toEqual(box);
  const grid = mesh.parent!;
  for (const parent of [firstParent, secondParent]) {
    parent.add(objects.root);
    scene.updateMatrixWorld();
    const world = parent.matrixWorld.clone().multiply(objects.root.matrix).multiply(grid.matrix).multiply(mesh.matrix);
    expect(mesh.matrixWorld.elements).toEqual(world.elements);
  }
  objects.dispose();
});

it('keeps separate bounds for packed views and for each renderer of the same map', () => {
  const source = decodeMapScene(mockMapScene());
  const data = new Uint16Array([
    0, 1, 2, 253, 4, 8, 12, 6, 14,
    258, 1, 2, 4096, 4, 8, 65_535, 6, 7, 60_000, 9, 14,
  ]);
  const views = [data.subarray(0, 9), data.subarray(9)];
  const batches = views.map((positions) => ({
    ...source.batches[0]!,
    positions,
    uvs: new Uint16Array(positions.length / 3 * 2),
    indices: new Uint16Array(positions.length === 9 ? [0, 1, 2] : [0, 1, 2, 0, 2, 3]),
    sections: [],
  }));
  const map: MapScene = { ...source, batches, sky: null };
  const first = createMapSceneObjects(map, [new Plane()]);
  const [near, far] = surfaces(first.root).map(({ geometry }) => geometry.boundingBox!);
  const expected = views.map((positions) => new Box3().setFromBufferAttribute(new BufferAttribute(positions, 3)));
  expect([near, far]).toEqual(expected);

  near!.min.x = -100;
  const second = createMapSceneObjects(map, [new Plane()]);
  first.dispose();
  const boxes = surfaces(second.root).map(({ geometry }) => geometry.boundingBox);
  expect(boxes).toEqual(expected);
  expect(boxes[0]).not.toBe(near);
  expect(boxes[1]).not.toBe(far);
  second.dispose();
});

it('culls spatial sections, coalesces adjacent visible ranges, and syncs cutaway clip plane', () => {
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
  expect(objects.mapClipPlane.value.w).toBe(-1);
  expect(mesh.visible).toBe(false);
  cutaway.constant = 10;
  objects.setView(camera);
  expect(objects.mapClipPlane.value.w).toBe(10);
  expect(mesh.visible).toBe(true);
  camera.rotation.y = Math.PI;
  objects.setView(camera);
  expect(mesh.visible).toBe(false);
  objects.dispose();
});

it('keeps camera PVS out of cutaways, sky and light-camera shadow draws', () => {
  const scene = decodeMapScene(mockMapScene());
  const batch: MapBatch = {
    ...scene.batches[0]!, material: 0, overlay: false, light: null, lightmapUvs: null, tints: null,
    positions: new Uint16Array([0, 0, 0, 2, 0, 0, 0, 0, 2, 3, 0, 0, 5, 0, 0, 3, 0, 2, 1, 0, 0, 3, 0, 0, 1, 0, 2]),
    indices: new Uint16Array([0, 1, 2, 3, 4, 5, 6, 7, 8]), uvs: new Uint16Array(18), sections: [],
    visibilityRuns: new Uint32Array([3, 0, 1, 6, 1, 1, 9, 0, 1]),
  };
  const map: MapScene = {
    ...scene, origin: [0, 0, 0], step: [4, 4, 4], batches: [batch],
    sky: {
      ...scene.sky!, origin: [0, 0, 0], step: [4, 4, 4], reference: [0, 0, 0],
      camera: { origin: [0, 0, 0], scale: 1 }, batches: [batch],
    },
    materials: [{ ...scene.materials[0]!, alpha: 'opaque', blend: null, water: null, noShadowCast: false }],
    visibility: {
      min: [0, -128, 0], max: [128, 0, 128], gridSize: 32, clusterCount: 3, rowBytes: 1, skyCluster: 3, sunCluster: 4,
      nodes: new Uint32Array([1, 2]), regions: new Uint32Array([1, 0, 2, 1 << 8]),
      masks: new Uint32Array([0x00ff_00ff, 0x00ff_00ff, 0xff00_ff00, 0xff00_ff00]),
      rows: new Uint8Array([7, 3, 5, 7, 7]), memberships: new Uint16Array([1, 2]),
    },
  };
  const clipping = new Plane(new Vector3(0, -1, 0), 100);
  const objects = createMapSceneObjects(map, [clipping]);
  const camera = new PerspectiveCamera(45, 1, 1, 1000);
  camera.position.set(10, 4, 100);
  camera.lookAt(10, 4, 0);
  objects.setView(camera);
  const mesh = surfaces(objects.root)[0]!;
  expect(mesh.geometry.groups).toEqual([{ start: 0, count: 6, materialIndex: 0 }]);
  expect([...mesh.geometry.index!.array.subarray(0, 6)]).toEqual([0, 1, 2, 6, 7, 8]);
  const skyCamera = new PerspectiveCamera(45, 1, 1, 1000);
  objects.background!.aim(camera, skyCamera);
  const sky = surfaces(objects.background!.scene)[0]!;
  expect(sky.visible).toBe(true);
  expect(sky.geometry.index!.array).toBe(batch.indices);
  expect(sky.geometry.groups).toEqual([]);

  objects.sunCasters.setView(camera);
  const caster = objects.sunCasters.root.children[0] as Mesh;
  expect(caster.visible).toBe(true);
  expect(caster.geometry.index!.array).toBe(batch.indices);
  expect(caster.geometry.groups).toEqual([]);

  camera.position.z = 45;
  objects.setView(camera);
  expect(mesh.geometry.groups).toEqual([{ start: 0, count: 3, materialIndex: 0 }]);
  expect([...mesh.geometry.index!.array.subarray(0, 3)]).toEqual([3, 4, 5]);
  clipping.constant = 4;
  objects.setView(camera);
  expect(mesh.geometry.groups).toEqual([{ start: 0, count: 9, materialIndex: 0 }]);
  expect(mesh.geometry.index!.array).toEqual(batch.indices);
  clipping.constant = 100;
  camera.position.z = 129;
  objects.setView(camera);
  expect(mesh.geometry.groups).toEqual([{ start: 0, count: 9, materialIndex: 0 }]);
  objects.dispose();
});

it('tightens an unsectioned opaque batch with distant triangles into cullable draws', () => {
  const scene = decodeMapScene(mockMapScene());
  const source = scene.batches[0]!;
  const indices = Uint16Array.from({ length: 12_288 }, (_, index) => index % 6);
  const map: MapScene = {
    ...scene, origin: [0, 0, 0], step: [1, 1, 1], sky: null,
    materials: [{ ...scene.materials[0]!, alpha: 'opaque', blend: null, water: null }],
    batches: [{
      ...source, material: 0, overlay: false, light: null, lightmapUvs: null, tints: null,
      positions: new Uint16Array([0, 0, 0, 2, 0, 0, 0, 0, 2, 2048, 0, 0, 2050, 0, 0, 2048, 0, 2]),
      uvs: new Uint16Array(12), indices, sections: [],
    }],
  };
  const objects = createMapSceneObjects(map, []);
  const mesh = surfaces(objects.root)[0]!;
  const camera = new PerspectiveCamera(24, 1, 1, 1000);
  camera.position.z = 80;
  objects.setView(camera);
  expect(mesh.geometry.groups).toEqual([{ start: 0, count: 6144, materialIndex: 0 }]);
  expect(Array.from(mesh.geometry.index!.array.slice(0, 6))).toEqual([0, 1, 2, 0, 1, 2]);
  camera.position.x = 2048;
  objects.setView(camera);
  expect(mesh.geometry.groups).toEqual([{ start: 6144, count: 6144, materialIndex: 0 }]);
  expect(Array.from(indices.slice(0, 6))).toEqual([0, 1, 2, 3, 4, 5]);
  objects.dispose();
});

it('uses only large static solid triangles in the depth prepass with clip-plane WGSL', () => {
  const scene = decodeMapScene(mockMapScene());
  const solid = { ...scene.materials[0]!, alpha: 'opaque' as const, blend: null, water: null };
  const batch = {
    ...scene.batches[0]!, material: 0, overlay: false, light: null, lightmapUvs: null, tints: null,
    positions: new Uint16Array([0, 0, 0, 64, 0, 0, 0, 64, 0, 0, 1, 0]),
    uvs: new Uint16Array(8), indices: new Uint16Array([0, 1, 2, 0, 1, 3]), sections: [],
  };
  const clipping = [new Plane()];
  const objects = createMapSceneObjects({
    ...scene, step: [1, 1, 1], sky: null,
    batches: [batch, { ...batch, overlay: true }, { ...batch, material: 1 }],
    materials: [solid, { ...solid, alpha: 'cutout' }],
  }, clipping);
  // oxlint-disable-next-line typescript/no-unsafe-class-instance-assignment -- createMapSceneObjects builds occluders from Mesh children only
  const [mesh] = objects.occluders!.children as Mesh<BufferGeometry, MeshBasicNodeMaterial>[];
  expect(objects.occluders!.children).toHaveLength(1);
  expect(mesh!.geometry.getAttribute('position').count).toBe(3);
  expect(isNodeMaterial(mesh!.material)).toBe(true);
  expect(mesh!.material).toMatchObject({ colorWrite: false, depthWrite: true, clippingPlanes: clipping });
  expect(mesh!.matrix).toEqual(surfaces(objects.root)[0]!.matrixWorld);
  const wgsl = compileMeshWgsl(mesh!);
  expect(wgsl.fragmentShader).toContain('discard');
  objects.dispose();
});

it('shares position-only depth NodeMaterials without changing cutout and overlay depth', () => {
  const scene = decodeMapScene(mockMapScene());
  const opaque = { ...scene.materials[0]!, alpha: 'opaque', twoSided: false, water: null } as const;
  const batch = { ...scene.batches[0]!, material: 0, overlay: false, sections: [] };
  const map: MapScene = {
    ...scene, sky: null,
    materials: [
      opaque,
      { ...opaque, twoSided: true },
      { ...opaque, alpha: 'cutout', alphaCutoff: 0.5 },
      { ...opaque, alpha: 'blend' },
    ],
    batches: [
      batch,
      { ...batch, sections: [{ indexCount: batch.indices.length, min: [0, 0, 0], max: [65_535, 65_535, 65_535] }] },
      { ...batch, material: 1 },
      { ...batch, material: 2 },
      { ...batch, overlay: true },
      { ...batch, material: 3 },
    ],
  };
  const clipping = [new Plane(new Vector3(0, -1, 0), 10)];
  const objects = createMapSceneObjects(map, clipping);
  const meshes = surfaces(objects.root);
  const colour = meshes.map((mesh) => mesh.material);
  const grouped = meshes[1]!.geometry.groups;

  objects.setDepthPass(true);
  const depth = meshes[0]!.material as Material;
  const doubleSidedDepth = meshes[2]!.material as Material;
  expect(isNodeMaterial(depth)).toBe(true);
  expect(depth).not.toBe(colour[0]);
  expect((meshes[1]!.material as Material[])[0]).toBe(depth);
  expect(meshes[1]!.geometry.groups).toBe(grouped);
  expect(depth.clippingPlanes).toBe(clipping);
  expect(depth.colorWrite).toBe(false);
  expect(depth.depthWrite).toBe(true);
  expect(doubleSidedDepth.side).toBe((colour[2] as Material).side);
  expect(doubleSidedDepth).not.toBe(depth);
  expect(meshes[3]!.material).toBe(colour[3]);
  expect(meshes[4]!.material).toBe(colour[4]);
  expect((meshes[5]!.material as Material).visible).toBe(false);

  objects.setDepthPass(false);
  expect(meshes.map((mesh) => mesh.material)).toEqual(colour);
  expect((colour[5] as Material).visible).toBe(true);
  let releases = 0;
  for (const material of [depth, doubleSidedDepth]) material.addEventListener('dispose', () => { releases += 1; });
  objects.dispose();
  expect(releases).toBe(2);
});

it('shares the opaque render attachments with every world water material and preserves lightmap atlas settings', () => {
  const map = decodeMapScene(mockMapScene());
  const objects = createMapSceneObjects(map, []);
  const index = map.batches.findIndex((batch) => map.materials[batch.material]!.water !== null);
  const waterMesh = surfaces(objects.root)[index]!;
  const meta = surfaceMeta(waterMesh.material);
  expect(meta.featureFlags).toHaveProperty('MAP_WATER_OPAQUE_SCENE', true);
  expect(meta.waterOpaqueScene).toBe(objects.waterOpaqueScene);
  expect(meta.waterRefractionLimit?.value).toBe(0.1);
  expect(objects.waterOpaqueScene.hasOpaqueScene.value).toBe(false);
  objects.waterOpaqueScene.hasOpaqueScene.value = true;
  expect(meta.waterOpaqueScene?.hasOpaqueScene.value).toBe(true);
  compileMeshWgsl(waterMesh);

  // Verify lightmap clamp/filter/colorSpace on any lightmapped surface
  const lightmappedIndex = map.batches.findIndex((b) => b.lightmapUvs !== null);
  const lmMesh = lightmappedIndex !== -1 ? surfaces(objects.root)[lightmappedIndex]! : null;
  expect(lmMesh === null || compileMeshWgsl(lmMesh).vertexShader.includes('centroid')).toBe(true);
  expect(lmMesh === null || surfaceMeta(lmMesh.material).ownedTextures.length > 0).toBe(true);
  const clampedTextures = map.lighting.lightmap !== null
    ? surfaceMeta(surfaces(objects.root)[0]!.material).ownedTextures.filter((tex) => tex.wrapS === ClampToEdgeWrapping)
    : [];
  expect(clampedTextures.every((tex) =>
    tex.minFilter === LinearFilter && tex.anisotropy === 1 && tex.colorSpace === NoColorSpace,
  )).toBe(true);
  objects.dispose();
});

it('keeps world-space bounding spheres tight on anisotropic position grids', () => {
  const scene = decodeMapScene(mockMapScene());
  const decal: MapBatch = {
    ...scene.batches[0]!, material: 0, overlay: true, light: null, lightmapUvs: null, tints: null,
    positions: new Uint16Array([0, 0, 0, 10, 0, 0, 10, 10, 1000]),
    indices: new Uint16Array([0, 1, 2]), uvs: new Uint16Array(6), sections: [],
  };
  const map: MapScene = {
    ...scene, origin: [0, 0, 0], step: [0.2, 0.2, 0.02], sky: null, batches: [decal],
    materials: [{ ...scene.materials[0]!, alpha: 'blend', blend: null, water: null }],
  };
  const objects = createMapSceneObjects(map, []);
  const mesh = surfaces(objects.root)[0]!;
  const worldSphere = mesh.geometry.boundingSphere!.clone().applyMatrix4(mesh.matrixWorld);
  expect(worldSphere.radius).toBeCloseTo(0.5 * Math.hypot(2, 2, 20), 4);
  const corners = [new Vector3(0, 0, 0), new Vector3(10, 0, 0), new Vector3(10, 10, 1000)]
    .map((p) => p.applyMatrix4(mesh.matrixWorld));
  for (const corner of corners) {
    expect(worldSphere.distanceToPoint(corner)).toBeLessThanOrEqual(1e-4);
  }
  objects.dispose();
});
