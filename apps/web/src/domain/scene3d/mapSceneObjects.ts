/**
 * The Three objects of one map scene, owned by one renderer. Several renderers
 * can be alive over the same decoded scene: they share its typed arrays, never
 * a BufferGeometry or Texture, because disposing one frees it everywhere.
 */
import { Box3, BufferAttribute, BufferGeometry, Group, Mesh, Sphere, Vector3, type Plane, type Texture } from 'three';

import type { MapScene } from '../../data/mapSceneBinary';
import { MAX_BATCH_VERTICES, type MapBatch } from '../../data/vmsc/geometry';
import { createSceneLights, lightmapUniforms, lightSource, sunUniforms, unreachedLights } from './mapSceneLight';
import { fogUniforms, MAP_FOG_SPACE, skyFogSpace } from './mapSceneFog';
import { createSurfaceMaterial, isBlended, surfaceStreams, type SurfacePass, type Uniforms } from './mapSceneMaterials';
import { createBackground, createCubeTexture, skyUniforms, type MapSceneBackground } from './mapSceneSky';
import { createTexture, textureExtension } from './mapSceneTextures';

export interface MapSceneObjects {
  readonly root: Group;
  /** World space (Y up). The 3D skybox is not part of it. */
  readonly bounds: Box3;
  /** What is drawn before the map, then covered by it: the sky cube and the 3D skybox. */
  readonly background: MapSceneBackground | null;
  /** The WebGL extensions the textures in use need. */
  readonly extensions: ReadonlySet<string>;
  /** Moves animated surfaces to a time of the owner's clock. */
  setTime(seconds: number): void;
  dispose(): void;
}

/** `clipping` cuts the map; `skyClipping` never cuts, and keeps the 3D skybox on the map's programs. */
export function createMapSceneObjects(map: MapScene, clipping: Plane[], skyClipping: Plane[]): MapSceneObjects {
  const disposables: { dispose(): void }[] = [];
  const own = <T extends { dispose(): void }>(value: T): T => { disposables.push(value); return value; };

  const textures = new Map<string, Texture>();
  const extensions = new Set<string>();
  const texture = (index: number, srgb: boolean, wrap: 'repeat' | 'clamp' = 'repeat'): Texture => {
    const key = `${index}:${srgb}:${wrap}`;
    let existing = textures.get(key);
    if (existing === undefined) {
      const needed = textureExtension(map.textures[index]!.encoding, srgb);
      if (needed !== null) extensions.add(needed);
      existing = own(createTexture(map.textures[index]!, srgb, wrap));
      textures.set(key, existing);
    }
    return existing;
  };
  // Stand-ins keep plain materials on one shader: white colour, full mask.
  const white = own(createTexture({ encoding: 'rgba8', mips: [{ width: 1, height: 1, data: new Uint8Array([255, 255, 255, 255]) }] }, true));
  const fullMask = own(createTexture({ encoding: 'r8', mips: [{ width: 1, height: 1, data: new Uint8Array([255]) }] }, false));
  // A missing attribute reads as black. These serve every batch without the
  // stream: white tint and vertex colour, no paint, a second set at zero.
  const whiteVertices = new BufferAttribute(new Uint8Array(MAX_BATCH_VERTICES * 4).fill(255), 4, true);
  const unpainted = new BufferAttribute(Uint8Array.from({ length: MAX_BATCH_VERTICES * 4 }, (_, index) => index % 4 === 3 ? 255 : 0), 4, true);
  const zeroUvs = new BufferAttribute(new Uint16Array(MAX_BATCH_VERTICES * 2), 2);

  const cubes = new Map<number, Texture>();
  const cube = (index: number): Texture => {
    let existing = cubes.get(index);
    if (existing === undefined) {
      const source = map.cubes[index]!;
      // BC6H, or BC1 read as sRGB.
      extensions.add(textureExtension(source.encoding, source.encoding === 'bc1')!);
      existing = own(createCubeTexture(source));
      cubes.set(index, existing);
    }
    return existing;
  };

  const { lighting, backdrop, sky, fog } = map;
  // Lightmaps and sky cube: one set of uniform objects for everything drawn.
  const common: Uniforms = {
    ...lightmapUniforms(lighting.lightmap, texture, white),
    ...skyUniforms(backdrop, backdrop === null ? null : cube(backdrop.cube)),
  };
  // The 3D skybox's own gradient fog, else the map's, and the map's cubemap fog.
  const cubemapFog = {
    cubemap: fog.cubemap,
    cube: fog.cubemap === null ? null : map.cubes[fog.cubemap.cube]!,
    texture: fog.cubemap === null ? null : cube(fog.cubemap.cube),
  };

  /** Meshes of one batch list under its own position grid, Source Z up -> Three Y up. */
  const timed: ((seconds: number) => void)[] = [];
  const surfaces = (batches: readonly MapBatch[], pass: SurfacePass) => {
    const root = new Group();
    root.rotation.x = -Math.PI / 2;
    const grid = new Group();
    grid.position.fromArray(pass.grid.origin);
    grid.scale.fromArray(pass.grid.step);
    root.add(grid);
    const gridDiagonal = Math.hypot(...pass.grid.step);
    const step = new Vector3().fromArray(pass.grid.step);
    const largestStep = Math.max(...pass.grid.step);
    const meshes = batches.map((batch) => {
      const data = map.materials[batch.material]!;
      const geometry = own(new BufferGeometry());
      // Position and normal in one stream of four words, which ANGLE on Direct3D 11 draws faster than three words
      // and a second stream. The shader reads mapPosition; position, the same buffer, serves the bounds.
      const positions = new BufferAttribute(batch.positions, 4);
      geometry.setAttribute('position', positions);
      geometry.setAttribute('mapPosition', positions);
      geometry.setAttribute('uv', new BufferAttribute(batch.uvs, 2));
      geometry.setAttribute('tint', batch.tints === null ? whiteVertices : new BufferAttribute(batch.tints, 4, true));
      if (batch.light !== null) geometry.setAttribute('mapLight', new BufferAttribute(batch.light, 4, true));
      // Zeros where the batch has no light off its back, for the programs that read it (MAP_LIT_FROM_BEHIND).
      if (batch.light !== null) geometry.setAttribute('mapBackLight', batch.backLight === null ? unpainted : new BufferAttribute(batch.backLight, 4, true));
      const source = lightSource(batch);
      if (source !== null) geometry.setAttribute('mapLightSource', source);
      const streams = surfaceStreams(data);
      if (streams.paint) geometry.setAttribute('mapPaint', batch.paint === null ? unpainted : new BufferAttribute(batch.paint, 4, true));
      if (streams.secondUv) geometry.setAttribute('mapUv2', batch.uvs2 === null ? zeroUvs : new BufferAttribute(batch.uvs2.data, 2));
      if (streams.color) geometry.setAttribute('mapColor', batch.colors === null ? whiteVertices : new BufferAttribute(batch.colors, 4, true));
      geometry.setIndex(new BufferAttribute(batch.indices, 1));
      geometry.computeBoundingBox();
      // Three scales a bounding sphere by the largest step of the grid, so a radius in steps would swell along the
      // finer axes (height, mostly) and keep far batches from being culled. This one scales to the box's own sphere.
      const box = geometry.boundingBox!;
      const radius = box.getSize(new Vector3()).multiply(step).length() / 2 / largestStep;
      geometry.boundingSphere = new Sphere(box.getCenter(new Vector3()), radius);
      const surface = createSurfaceMaterial(batch, pass, gridDiagonal);
      own(surface.material);
      if (surface.setTime !== null) timed.push(surface.setTime);
      const mesh = new Mesh(geometry, surface.material);
      // Over the overlays (a pool floor's caustics), under smoke and fire,
      // whatever the distance sort of map-sized sheets would say.
      if (data.water !== null) mesh.renderOrder = -0.5;
      grid.add(mesh);
      return mesh;
    });

    // Overlays layer beneath other blended surfaces and effects: a higher order on
    // top, within one order the blended ones on the depth-writing ones, and
    // otherwise as listed (the sort is stable).
    const overlays = batches
      .map(({ overlay, order, material }, index) => ({ overlay, order, index, blended: isBlended(map.materials[material]!) }))
      .filter((batch) => batch.overlay);
    overlays.sort((a, b) => a.order - b.order || Number(a.blended) - Number(b.blended));
    overlays.forEach(({ index }, rank) => { meshes[index]!.renderOrder = rank - overlays.length; });
    return { root, meshes };
  };

  const shared = {
    textures: map.textures, materials: map.materials, texture, white, fullMask, reflective: backdrop !== null, cubes: map.cubes, cube,
    programs: new Map<string, number>(),
  };
  const lights = createSceneLights(lighting.lights);
  for (const value of lights?.textures ?? []) own(value);
  const main = surfaces(map.batches, {
    ...shared, clipping,
    uniforms: {
      ...common, ...sunUniforms(lighting.sunDirection, lighting.sunColor),
      ...fogUniforms({ ...cubemapFog, gradient: fog.gradient }, MAP_FOG_SPACE), ...lights?.uniforms,
    },
    grid: { origin: map.origin, step: map.step }, worldScale: 1, sky: false, lights: lights?.defines ?? {},
  });
  main.root.updateMatrixWorld(true);
  const bounds = new Box3();
  const box = new Box3();
  for (const mesh of main.meshes) bounds.union(box.copy(mesh.geometry.boundingBox!).applyMatrix4(mesh.matrixWorld));

  const background = createBackground({
    backdrop, sky, uniforms: common, own,
    // A backdrop: the cutaway does not cut it, and the lights shaded at run time do not reach it.
    skybox: (sky) => surfaces(sky.batches, {
      ...shared, clipping: skyClipping,
      uniforms: {
        ...common, ...sunUniforms(sky.sunDirection, sky.sunColor),
        ...fogUniforms({ ...cubemapFog, gradient: sky.gradient }, skyFogSpace(sky.reference, sky.camera.origin, sky.camera.scale)),
        ...(lights === null ? {} : unreachedLights(lights)),
      },
      grid: { origin: sky.origin, step: sky.step }, worldScale: sky.camera.scale, sky: true, lights: lights?.defines ?? {},
    }).root,
  });

  return {
    root: main.root,
    bounds,
    background,
    extensions,
    setTime: (seconds) => { for (const move of timed) move(seconds); },
    dispose: () => {
      main.root.removeFromParent();
      background?.scene.clear();
      for (const value of disposables) value.dispose();
    },
  };
}
