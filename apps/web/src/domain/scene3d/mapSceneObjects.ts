/**
 * The Three objects of one map scene, owned by one renderer. Several renderers
 * can be alive over the same decoded scene: they share its typed arrays, never
 * a BufferGeometry or Texture, because disposing one frees it everywhere.
 */
import {
  BackSide, Box3, BoxGeometry, BufferAttribute, BufferGeometry, Data3DTexture, DataTexture, DoubleSide, FloatType, FrontSide, Frustum,
  Group, HalfFloatType, LinearFilter, Matrix4, Mesh, RepeatWrapping, RGFormat,
  MeshBasicMaterial, PerspectiveCamera, Ray, RGBAFormat, Scene, ShaderMaterial, Sphere, Triangle, Vector2, Vector3, Vector4,
  type Camera, type Material, type Plane, type Texture,
} from 'three';

import type { MapAtmosphere, MapBatch, MapBatchSection, MapFogLayer, MapLocalIbl, MapMaterial, MapReflectionProbe, MapScene } from '../../data/mapSceneBinary';
import { mapBatchBounds } from './mapBatchBounds';
import { tonemapCurve } from './mapSceneMath';
import { createSurfaceMaterial, isBlended, type SurfacePass, type Uniforms, type WaterOpaqueSceneUniforms } from './mapSceneMaterials';
import { BACKDROP_FRAGMENT, BACKDROP_VERTEX } from './mapSceneShaders';
import { createCubeTexture, createReflectionTexture, createTexture, CUBE_EXTENSION, textureExtension } from './mapSceneTextures';
import { mapVisibility } from './mapSceneVisibility';
import { sourcePoint } from './sceneMath';
import { createBakedLocalLightUniforms } from './mapLocalLights';
import { MapAmbientEffectsRenderer, sampleMapWind, type MapAmbientBundle } from './mapAmbientEffects';
import { SkyEffectsRenderer } from './skyEffects';
import type { SmokeSunShadowUniforms } from './smokeSunShadows';
import type { DynamicPointLightUniforms } from './combatEffects';
import type { PlayerSunShadowPass } from './playerSunShadows';
import type { RagdollSurfaceQuery } from './playerRagdoll';

type CollisionNode = { readonly bounds: Box3 } & (
  { readonly left: CollisionNode; readonly right: CollisionNode }
  | { readonly first: number; readonly end: number }
);
type CollisionMap = Pick<MapScene, 'origin' | 'step' | 'batches' | 'materials'>;
const collisionSurfaces = new WeakMap<CollisionMap, Required<RagdollSurfaceQuery>>();
const renderBatches = new WeakMap<MapScene, readonly MapBatch[]>();
const occluderPositions = new WeakMap<MapScene, readonly Float32Array[]>();

function isStaticSolid(batch: MapBatch, { alpha, water, blend, response }: MapMaterial): boolean {
  return !batch.overlay && alpha === 'opaque' && water === null && blend?.kind !== 'decal'
    && response?.glass == null && response?.effects?.foliage == null;
}

/** Large authored triangles cover most of the screen in one or two depth-only draws. */
function mapOccluders(map: MapScene): readonly Float32Array[] {
  const existing = occluderPositions.get(map);
  if (existing !== undefined) return existing;
  const positions: [number[], number[]] = [[], []];
  const [sx, sy, sz] = map.step;
  const minDoubleAreaSquared = (2 * 1000) ** 2;
  for (const batch of map.batches) {
    const material = map.materials[batch.material]!;
    if (!isStaticSolid(batch, material)) continue;
    const { positions: p, indices } = batch;
    const out = positions[material.twoSided ? 1 : 0];
    for (let i = 0; i < indices.length; i += 3) {
      const a = indices[i]! * 3, b = indices[i + 1]! * 3, c = indices[i + 2]! * 3;
      const abx = (p[b]! - p[a]!) * sx, aby = (p[b + 1]! - p[a + 1]!) * sy, abz = (p[b + 2]! - p[a + 2]!) * sz;
      const acx = (p[c]! - p[a]!) * sx, acy = (p[c + 1]! - p[a + 1]!) * sy, acz = (p[c + 2]! - p[a + 2]!) * sz;
      const x = aby * acz - abz * acy, y = abz * acx - abx * acz, z = abx * acy - aby * acx;
      if (x * x + y * y + z * z < minDoubleAreaSquared) continue;
      out.push(p[a]!, p[a + 1]!, p[a + 2]!, p[b]!, p[b + 1]!, p[b + 2]!, p[c]!, p[c + 1]!, p[c + 2]!);
    }
  }
  const streams = positions.map((data) => new Float32Array(data));
  occluderPositions.set(map, streams);
  return streams;
}

/** Tighten the draw ranges of large static batches while sharing their vertex streams. */
function spatialBatches(map: MapScene): readonly MapBatch[] {
  const cached = renderBatches.get(map);
  if (cached !== undefined) return cached;
  const cellSize = 1024;
  const grid = map.step.map((step) => step / (3 * cellSize));
  const cellsY = Math.floor(0xffff * map.step[1] / cellSize) + 1;
  const cellsZ = Math.floor(0xffff * map.step[2] / cellSize) + 1;
  const batches = map.batches.map((batch) => {
    if (batch.indices.length <= 3072 * 3 || !isStaticSolid(batch, map.materials[batch.material]!)) return batch;
    const { positions, indices } = batch;
    const buckets = new Map<number, number[]>();
    for (let i = 0; i < indices.length; i += 3) {
      const a = indices[i]! * 3, b = indices[i + 1]! * 3, c = indices[i + 2]! * 3;
      const x = Math.floor((positions[a]! + positions[b]! + positions[c]!) * grid[0]!);
      const y = Math.floor((positions[a + 1]! + positions[b + 1]! + positions[c + 1]!) * grid[1]!);
      const z = Math.floor((positions[a + 2]! + positions[b + 2]! + positions[c + 2]!) * grid[2]!);
      const cell = (x * cellsY + y) * cellsZ + z;
      let bucket = buckets.get(cell);
      if (bucket === undefined) buckets.set(cell, bucket = []);
      bucket.push(a, b, c);
    }
    if (buckets.size === 1) return batch;
    const grouped = new Uint16Array(indices.length);
    const sections: MapBatchSection[] = [];
    let cursor = 0;
    for (const [, bucket] of [...buckets].sort(([a], [b]) => a - b)) {
      const min: [number, number, number] = [0xffff, 0xffff, 0xffff], max: [number, number, number] = [0, 0, 0];
      for (const offset of bucket) {
        grouped[cursor++] = offset / 3;
        for (let axis = 0; axis < 3; axis++) {
          const q = positions[offset + axis]!;
          min[axis] = Math.min(q, min[axis]!);
          max[axis] = Math.max(q, max[axis]!);
        }
      }
      sections.push({ indexCount: bucket.length, min, max });
    }
    return { ...batch, indices: grouped, sections };
  });
  renderBatches.set(map, batches);
  return batches;
}

/** Static collision uses Source coordinates and the full map, independent of view culling and cutaways. */
export function buildMapSurfaceQuery(map: CollisionMap): Required<RagdollSurfaceQuery> {
  const existing = collisionSurfaces.get(map);
  if (existing !== undefined) return existing;
  const { origin, step } = map;
  const solid = map.batches.filter((batch) => isStaticSolid(batch, map.materials[batch.material]!));
  const count = solid.reduce((sum, batch) => sum + batch.indices.length / 3, 0);
  const vertices = new Uint16Array(count * 9);
  const order = new Uint32Array(count);
  const decode = (axis: number, value: number) => origin[axis]! + step[axis]! * value;
  const point = (x: number, y: number, z: number) => new Vector3(decode(0, x), decode(1, y), decode(2, z));

  const build = () => {
    const boxes = new Uint16Array(count * 6);
    let used = 0;
    for (const { positions, indices } of solid) {
      for (let i = 0; i < indices.length; i += 3) {
        const a = indices[i]! * 3, b = indices[i + 1]! * 3, c = indices[i + 2]! * 3;
        const abx = positions[b]! - positions[a]!, aby = positions[b + 1]! - positions[a + 1]!, abz = positions[b + 2]! - positions[a + 2]!;
        const acx = positions[c]! - positions[a]!, acy = positions[c + 1]! - positions[a + 1]!, acz = positions[c + 2]! - positions[a + 2]!;
        if (aby * acz === abz * acy && abz * acx === abx * acz && abx * acy === aby * acx) continue;
        for (let axis = 0; axis < 3; axis++) {
          const x = positions[a + axis]!, y = positions[b + axis]!, z = positions[c + axis]!;
          vertices[used * 9 + axis] = x;
          vertices[used * 9 + axis + 3] = y;
          vertices[used * 9 + axis + 6] = z;
          boxes[used * 6 + axis] = Math.min(x, y, z);
          boxes[used * 6 + axis + 3] = Math.max(x, y, z);
        }
        order[used] = used;
        used++;
      }
    }
    const min = [0, 0, 0], max = [0, 0, 0];
    const centreMin = [0, 0, 0], centreMax = [0, 0, 0];
    const node = (first: number, end: number): CollisionNode => {
      min.fill(Infinity); max.fill(-Infinity);
      centreMin.fill(Infinity); centreMax.fill(-Infinity);
      for (let i = first; i < end; i++) {
        const offset = order[i]! * 6;
        for (let axis = 0; axis < 3; axis++) {
          const lo = boxes[offset + axis]!, hi = boxes[offset + axis + 3]!;
          min[axis] = Math.min(min[axis]!, lo);
          max[axis] = Math.max(max[axis]!, hi);
          centreMin[axis] = Math.min(centreMin[axis]!, lo + hi);
          centreMax[axis] = Math.max(centreMax[axis]!, lo + hi);
        }
      }
      const bounds = new Box3(point(min[0]!, min[1]!, min[2]!), point(max[0]!, max[1]!, max[2]!));
      if (end - first <= 12) return { bounds, first, end };
      let axis = 0;
      let span = 0;
      for (let i = 0; i < 3; i++) {
        const extent = (centreMax[i]! - centreMin[i]!) * step[i]!;
        if (extent > span) { axis = i; span = extent; }
      }
      if (span === 0) return { bounds, first, end };
      const cut = (centreMin[axis]! + centreMax[axis]!) / 2;
      let middle = first;
      for (let i = first; i < end; i++) {
        const index = order[i]!, offset = index * 6 + axis;
        if (boxes[offset]! + boxes[offset + 3]! >= cut) continue;
        order[i] = order[middle]!;
        order[middle++] = index;
      }
      return { bounds, left: node(first, middle), right: node(middle, end) };
    };
    return used === 0 ? null : node(0, used);
  };
  const root = build();
  const triangle = new Triangle();
  const readTriangle = (index: number) => {
    let offset = order[index]! * 9;
    for (const vertex of corners) {
      vertex.set(decode(0, vertices[offset]!), decode(1, vertices[offset + 1]!), decode(2, vertices[offset + 2]!));
      offset += 3;
    }
  };
  const corners = [triangle.a, triangle.b, triangle.c];
  const down = new Ray(new Vector3(), new Vector3(0, 0, -1));
  const centre = new Vector3(), hit = new Vector3(), normal = new Vector3(), push = new Vector3();
  let floor = -Infinity;
  const ground = (node: CollisionNode): void => {
    const { min, max } = node.bounds;
    const { x, y, z } = down.origin;
    if (x < min.x || x > max.x || y < min.y || y > max.y || z < min.z || max.z <= floor) return;
    if ('left' in node) {
      const { left, right } = node;
      if (left.bounds.max.z >= right.bounds.max.z) { ground(left); ground(right); }
      else { ground(right); ground(left); }
      return;
    }
    for (let i = node.first; i < node.end; i++) {
      readTriangle(i);
      if (down.intersectTriangle(triangle.a, triangle.b, triangle.c, true, hit) !== null && hit.z > floor
        && triangle.getNormal(normal).z >= 0.65) floor = hit.z;
    }
  };
  let distanceSq = 0;
  const collide = (node: CollisionNode): void => {
    const { min, max } = node.bounds;
    const { x, y, z } = centre;
    const dx = Math.max(min.x - x, 0, x - max.x);
    const dy = Math.max(min.y - y, 0, y - max.y);
    const dz = Math.max(min.z - z, 0, z - max.z);
    if (dx * dx + dy * dy + dz * dz >= distanceSq) return;
    if ('left' in node) { collide(node.left); collide(node.right); return; }
    for (let i = node.first; i < node.end; i++) {
      readTriangle(i);
      triangle.closestPointToPoint(centre, hit);
      const offset = normal.subVectors(centre, hit).lengthSq();
      if (offset >= distanceSq) continue;
      distanceSq = offset;
      if (offset === 0) triangle.getNormal(push);
      else push.copy(normal).divideScalar(Math.sqrt(offset));
    }
  };
  const query: Required<RagdollSurfaceQuery> = {
    sampleGround(x, y, z) {
      floor = -Infinity;
      // Recover a node that has just crossed the floor during integration.
      down.origin.set(x, y, z + 3);
      if (root !== null) ground(root);
      return floor === -Infinity ? null : floor;
    },
    resolveCollision(position, radius) {
      const limit = radius * radius;
      distanceSq = limit;
      centre.fromArray(position);
      if (root !== null) collide(root);
      return distanceSq === limit ? null : { normal: [push.x, push.y, push.z], depth: radius - Math.sqrt(distanceSq) };
    },
  };
  collisionSurfaces.set(map, query);
  return query;
}

export interface MapSceneObjects {
  readonly root: Group;
  /** World space (Y up). The 3D skybox is not part of it. */
  readonly bounds: Box3;
  /** What is drawn before the map, then covered by it: the sky cube and the 3D skybox. */
  readonly background: {
    readonly scene: Scene;
    readonly effects: SkyEffectsRenderer | null;
    readonly feathered: Scene | null;
    /** Turns `sky` the way `camera` looks, from where the camera is in the skybox. */
    aim(camera: PerspectiveCamera, sky: PerspectiveCamera): void;
  } | null;
  /** The WebGL extensions the textures in use need. */
  readonly extensions: ReadonlySet<string>;
  /** Shared GPU resources, valid for the lifetime of these map objects. */
  readonly localIbl: Uniforms;
  readonly bakedLocalLights: ReturnType<typeof createBakedLocalLightUniforms>['uniforms'] | null;
  readonly fog: Uniforms;
  readonly environmentBrdf: Texture | null;
  /** Resolved opaque HDR color and standard perspective depth, in framebuffer pixels. */
  readonly waterOpaqueScene: WaterOpaqueSceneUniforms;
  readonly visibleWater: boolean;
  readonly occluders: Scene | null;
  readonly sunCasters: { readonly root: Group; setView(camera: Camera): void };
  /** Moves animated surfaces to a time of the owner's clock. */
  setTime(seconds: number): void;
  /** Whether elapsed replay time can change the map depth. */
  readonly depthIsStatic: boolean;
  /** Cull the same static ranges for the depth and colour passes. */
  setView(camera: PerspectiveCamera): void;
  /** Render the same map geometry and cutout silhouettes for smoke occlusion. */
  setDepthPass(active: boolean): void;
  dispose(): void;
}

/** Bind with MAP_LOCAL_IBL_GLSL. The function takes Three world space. */
export function mapLocalIblUniforms(map?: MapSceneObjects | null): Uniforms {
  return map?.localIbl ?? { ...skyUniforms(null, null), ...reflectionUniforms() };
}

/** Bind with MAP_FOG_GLSL. The function takes Three world space. */
export function mapFogUniforms(map?: MapSceneObjects | null): Uniforms {
  return map?.fog ?? { ...skyUniforms(null, null), ...fogUniforms() };
}

function skyUniforms(backdrop: MapScene['backdrop'], cube: Texture | null): Uniforms {
  const yaw = (backdrop?.yaw ?? 0) * Math.PI / 180;
  return {
    skyCube: { value: cube },
    skyIntensity: { value: backdrop?.intensity ?? [0, 0, 0] },
    skyYaw: { value: [Math.cos(yaw), Math.sin(yaw)] },
    mapSkyMaxLod: { value: (backdrop?.mips.length ?? 1) - 1 },
    mapHasSky: { value: cube !== null },
  };
}

/** One nearest-filtered table for cell heads, candidate lists and probe records. */
function reflectionLookup(ibl: MapLocalIbl) {
  const boundsOf = ({ origin, rows }: MapReflectionProbe, mins: readonly number[], maxs: readonly number[]) => {
    const extent = (bound: typeof Math.min) => new Vector3(...[0, 1, 2].map((axis) => origin[axis]!
      + rows.reduce((sum, row, i) => sum + bound(row[axis]! * mins[i]!, row[axis]! * maxs[i]!), 0)) as [number, number, number]);
    return new Box3(extent(Math.min), extent(Math.max));
  };
  const boxes = ibl.probes.map((probe) => boundsOf(probe, probe.mins, probe.maxs));
  const bounds = new Box3();
  for (const box of boxes) bounds.union(box);
  const origin = bounds.min;
  const extent = bounds.getSize(new Vector3());
  let cellSize = Math.max(128, Math.max(extent.x, extent.y, extent.z) / 128);
  const dimensions = new Vector3();
  const resize = () => dimensions.copy(extent).divideScalar(cellSize).ceil().max(new Vector3(1, 1, 1));
  resize();
  while (dimensions.x * dimensions.y * dimensions.z > 65_536) {
    cellSize *= 2;
    resize();
  }
  const cells = Array.from({ length: dimensions.x * dimensions.y * dimensions.z }, (): number[] => []);
  const high = dimensions.clone().subScalar(1);
  const cell = (position: Vector3) => position.clone().sub(origin).divideScalar(cellSize).floor().min(high);
  boxes.forEach((box, probe) => {
    const min = cell(box.min), max = cell(box.max);
    for (let z = min.z; z <= max.z; z += 1) for (let y = min.y; y <= max.y; y += 1) for (let x = min.x; x <= max.x; x += 1) {
      cells[x + dimensions.x * (y + dimensions.y * z)]!.push(probe);
    }
  });
  const index = new Map<string, number>();
  const lists: number[] = [];
  const headers = new Float32Array(4 * cells.length);
  cells.forEach((probes, i) => {
    const key = probes.join(',');
    let offset = index.get(key);
    if (offset === undefined) {
      offset = cells.length + lists.length / 4;
      index.set(key, offset);
      for (let at = 2; at < probes.length; at += 4) {
        lists.push(probes[at]!, probes[at + 1] ?? 0, probes[at + 2] ?? 0, probes[at + 3] ?? 0);
      }
    }
    headers.set([probes.length, offset, probes[0] ?? 0, probes[1] ?? 0], i * 4);
  });
  const firstProbe = cells.length + lists.length / 4;
  const width = 1024;
  const height = Math.ceil((firstProbe + 7 * ibl.probes.length) / width);
  const data = new Float32Array(width * height * 4);
  data.set(headers);
  data.set(lists, headers.length);
  ibl.probes.forEach((probe, i) => {
    const { rows, origin, slice, mins, maxs, projectionMins, projectionMaxs, edgeFade } = probe;
    const inverseFade = edgeFade.map((distance) => 1 / Math.max(distance, 0.01));
    const at = (firstProbe + 7 * i) * 4;
    const axes = [0, 1, 2].map((axis) => rows.findIndex((row) => Math.abs(row[axis]!) > 0.999_999
      && row.every((value, i) => i === axis || Math.abs(value) < 1e-5)));
    if (axes.every((axis) => axis >= 0)) {
      // A signed permutation needs neither rotation nor three plane-offset reads in the shader.
      const box = boxes[i]!;
      const sameProjection = mins.every((min, axis) => min === projectionMins[axis] && maxs[axis] === projectionMaxs[axis]);
      const projected = sameProjection ? box : boundsOf(probe, projectionMins, projectionMaxs);
      data.set([...origin, Number(sameProjection), ...axes.map((axis) => inverseFade[axis]!), 0], at);
      data.set([...box.min.toArray(), -slice - 1, ...box.max.toArray(), 0,
        ...projected.min.toArray(), 0, ...projected.max.toArray(), 0], at + 12);
    } else {
      const angle = rows.flatMap((row) => [...row, -row.reduce((sum, value, axis) => sum + value * origin[axis]!, 0)]);
      data.set([...angle, ...mins, slice, ...maxs, inverseFade[0]!, ...projectionMins, inverseFade[1]!, ...projectionMaxs, inverseFade[2]!], at);
    }
  });
  const texture = new DataTexture(data, width, height, RGBAFormat, FloatType);
  texture.needsUpdate = true;
  return { texture, origin, dimensions, cellSize, firstProbe };
}

function reflectionUniforms(ibl: MapLocalIbl | null = null, own?: (texture: Texture) => Texture): Uniforms {
  const grid = ibl === null || ibl.probes.length === 0 ? null : reflectionLookup(ibl);
  return {
    mapHasLocalIbl: { value: grid !== null },
    mapIblAtlas: { value: ibl === null ? null : own!(createReflectionTexture(ibl)) },
    mapIblLookup: { value: grid === null ? null : own!(grid.texture) },
    mapIblGrid: { value: grid?.dimensions ?? new Vector3() },
    mapIblOrigin: { value: grid?.origin ?? new Vector3() },
    mapIblCell: { value: grid?.cellSize ?? 1 },
    mapIblFirstProbe: { value: grid?.firstProbe ?? 0 },
    mapIblColumns: { value: ibl?.columns ?? 1 },
  };
}

function fogUniforms(fog?: MapAtmosphere): Uniforms {
  const gradient = fog?.gradient, cube = fog?.cubemap;
  const range = (layer: MapFogLayer | null | undefined) => {
    if (!layer?.enabled) return new Vector4(0, 0, 0, 0);
    const scale = 1 / Math.max(layer.end - layer.start, 0.01);
    return new Vector4(-layer.start * scale, scale, layer.maxOpacity, layer.exponent);
  };
  const height = (layer: MapFogLayer | null | undefined) => {
    if (!layer?.height) return [0, 0, 0];
    const [start, end, exponent] = layer.height;
    const scale = 1 / (end - start);
    return [end * scale, -scale, exponent];
  };
  return {
    mapGradientFog: { value: range(gradient) },
    mapGradientFogHeight: { value: height(gradient) },
    mapGradientFogColor: { value: gradient?.color ?? [0, 0, 0] },
    mapCubemapFog: { value: range(cube) },
    mapCubemapFogHeight: { value: height(cube) },
    mapCubemapFogLod: { value: cube?.lod ?? 0 },
    mapHorizonFogDistance: { value: Math.max(gradient?.enabled ? gradient.end : 0, cube?.enabled ? cube.end : 0) },
    mapFogWorldOrigin: { value: new Vector3() },
    mapFogWorldScale: { value: 1 },
    mapSkyAtmosphereEye: { value: new Vector3() },
  };
}

export function createMapSceneObjects(
  map: MapScene, clipping: Plane[], smokeShadows?: SmokeSunShadowUniforms, mapOutputLinear = { value: false },
  playerShadows?: PlayerSunShadowPass['uniforms'], pointLights?: DynamicPointLightUniforms,
): MapSceneObjects {
  const disposables: { dispose(): void }[] = [];
  const own = <T extends { dispose(): void }>(value: T): T => { disposables.push(value); return value; };

  const textures = new Map<string, Texture>();
  const extensions = new Set<string>();
  const texture = (index: number, srgb: boolean, wrap: 'repeat' | 'clamp' = 'repeat'): Texture => {
    srgb = srgb && map.textures[index]!.encoding !== 'r8';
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
  const whiteVertices = new BufferAttribute(new Uint8Array(65_535 * 4).fill(255), 4, true);
  const unpainted = new BufferAttribute(Uint8Array.from({ length: 65_535 * 4 }, (_, index) => index % 4 === 3 ? 255 : 0), 4, true);
  const zeroUvs = new BufferAttribute(new Uint16Array(65_535 * 2), 2);

  const { lighting, backdrop, sky } = map;
  const localLights = map.bakedLocalLights?.length ? own(createBakedLocalLightUniforms(map.bakedLocalLights)) : null;
  const lightFrustum = new Frustum();
  const viewProjection = new Matrix4();
  const mapTime = { value: 0 };
  const foliageVolumes = map.foliageVolumes?.map(({ dimensions, data }) => {
    const volume = own(new Data3DTexture(data as Uint8Array<ArrayBuffer>, ...dimensions));
    volume.format = RGBAFormat;
    volume.wrapS = volume.wrapT = volume.wrapR = RepeatWrapping;
    volume.minFilter = volume.magFilter = LinearFilter;
    volume.needsUpdate = true;
    return volume;
  }) ?? [];
  const environment = (bundle: MapAmbientBundle | undefined, parent: Group | Scene) => {
    if (bundle === undefined) return;
    const effects = own(new MapAmbientEffectsRenderer(bundle));
    parent.add(effects.root);
    timed.push((seconds) => effects.update(seconds));
  };
  const wind = (ambient: MapAmbientBundle | undefined) => {
    const authored = ambient?.wind ?? null;
    const strength = { value: 0.5 };
    if (authored !== null) timed.push((seconds) => { strength.value = sampleMapWind(authored, seconds) / 100; });
    return { foliageWindDirection: { value: authored?.direction ?? [0, -1, 0] }, foliageWindStrength: strength };
  };
  // Source materials commonly share a 4×4 white AO asset. Check every shipped
  // mip once so these placeholders never need a sampler or secondary UV stream.
  const whiteOcclusion = new Set<number>();
  map.textures.forEach(({ encoding, mips }, index) => {
    if (encoding === 'r8' && mips[0]!.width <= 4 && mips[0]!.height <= 4
      && mips.every((mip) => mip.data.every((texel) => texel === 255))) whiteOcclusion.add(index);
  });
  const curve = tonemapCurve(lighting.tonemap);
  const cube = backdrop === null ? null : own(createCubeTexture(backdrop));
  if (cube !== null) extensions.add(CUBE_EXTENSION);
  const skyLight = skyUniforms(backdrop, cube);
  const brdf = map.environmentBrdf == null ? null : own(new DataTexture(map.environmentBrdf, 64, 64, RGFormat, HalfFloatType));
  if (brdf !== null) {
    brdf.magFilter = brdf.minFilter = LinearFilter;
    brdf.needsUpdate = true;
  }
  const localIbl = { ...skyLight, ...reflectionUniforms(lighting.localIbl ?? null, own) };
  const fog = { ...skyLight, ...fogUniforms(lighting.fog) };
  const hasFog = (lighting.fog?.gradient?.enabled && lighting.fog.gradient.maxOpacity > 0)
    || (cube !== null && lighting.fog?.cubemap?.enabled && lighting.fog.cubemap.maxOpacity > 0);
  // Tonemap, lightmaps and sky cube: one set of uniform objects for everything drawn.
  const depthPass = { value: false };
  const waterOpaqueScene: WaterOpaqueSceneUniforms = {
    tOpaqueColor: { value: null }, tOpaqueDepth: { value: null },
    uScreenSize: { value: new Vector2(1, 1) }, uCameraNearFar: { value: new Vector2(1, 2) },
    hasOpaqueScene: { value: false },
  };
  const common: Uniforms = {
    mapDepthOnly: depthPass,
    mapMaterialTime: mapTime,
    mapOutputLinear,
    toneCurve: { value: new Vector4(curve.p, curve.q, curve.r, curve.s) },
    toneRange: { value: new Vector4(curve.u, curve.scale, curve.white, curve.gain) },
    ...localIbl,
    ...fog,
    ...(brdf === null ? {} : { mapBrdf: { value: brdf } }),
    ...(lighting.lightmap === null ? {} : {
      irradianceMap: { value: texture(lighting.lightmap.irradiance, false, 'clamp') },
      shadowMap: { value: texture(lighting.lightmap.shadow, false, 'clamp') },
      shadowMask: { value: new Vector4(...lighting.lightmap.shadowMask) },
      lightmapScale: { value: lighting.lightmap.uvScale },
      ...(lighting.lightmap.directional == null ? {} : {
        directionalMap: { value: texture(lighting.lightmap.directional, false, 'clamp') },
      }),
    }),
  };
  const sun = (direction: readonly [number, number, number], color: readonly [number, number, number]): Uniforms => ({
    sunDirection: { value: new Vector3(...sourcePoint(direction)) },
    sunColor: { value: color },
  });

  /** Meshes of one batch list under its own position grid, Source Z up -> Three Y up. */
  const timed: ((seconds: number) => void)[] = [];
  const colourOnly: Material[] = [];
  const shadowRoot = new Group();
  const shadowSurfaces: { mesh: Mesh; sections: readonly MapBatchSection[] }[] = [];
  const depthMaterials = new Map<Material['side'], { surface: MeshBasicMaterial; group: MeshBasicMaterial[] }>();
  const opaqueDepth: { mesh: Mesh; colour: Material | Material[]; depth: Material | Material[] }[] = [];
  const waterMeshes: Mesh[] = [];
  const depthMaterial = ({ side, clippingPlanes }: MeshBasicMaterial) => {
    let depth = depthMaterials.get(side);
    if (depth === undefined) {
      const surface = own(new MeshBasicMaterial({ side, clippingPlanes, colorWrite: false }));
      depth = { surface, group: [surface] };
      depthMaterials.set(side, depth);
    }
    return depth;
  };
  const surfaces = (batches: readonly MapBatch[], pass: SurfacePass) => {
    const root = new Group();
    root.matrixAutoUpdate = false;
    const grid = new Group();
    grid.rotation.x = -Math.PI / 2;
    grid.position.set(...sourcePoint(pass.grid.origin));
    grid.scale.set(...pass.grid.step);
    // The position grid and batch meshes have fixed local transforms.
    grid.updateMatrix();
    grid.matrixAutoUpdate = false;
    root.add(grid);
    const gridDiagonal = Math.hypot(...pass.grid.step);
    const cullable: { mesh: Mesh; sections: readonly MapBatchSection[] }[] = [];
    let depthIsStatic = true;
    const shadowUniforms: Uniforms = { ...pass.uniforms, mapDepthOnly: { value: true } };
    delete shadowUniforms['playerSunShadowEnabled'];
    delete shadowUniforms['playerSunShadowDepth'];
    const meshes = batches.map((batch) => {
      const data = map.materials[batch.material]!;
      const geometry = own(new BufferGeometry());
      geometry.setAttribute('position', new BufferAttribute(batch.positions, 3));
      geometry.setAttribute('uv', new BufferAttribute(batch.uvs, 2));
      geometry.setAttribute('tint', batch.tints === null ? whiteVertices : new BufferAttribute(batch.tints, 4, true));
      if (batch.lightmapUvs !== null) geometry.setAttribute('mapLightmapUv', new BufferAttribute(batch.lightmapUvs, 2, true));
      if (batch.light !== null) geometry.setAttribute('mapLight', new BufferAttribute(batch.light, 4, true));
      const kind = data.water !== null ? 'water' : data.blend?.kind;
      const surface = createSurfaceMaterial(batch, pass, gridDiagonal);
      if (kind === 'water' || kind === 'height' || kind === 'mask') {
        geometry.setAttribute('mapPaint', batch.paint === null ? unpainted : new BufferAttribute(batch.paint, 4, true));
      }
      if ('MAP_SECOND_UV' in surface.material.defines!) {
        geometry.setAttribute('mapUv2', batch.uvs2 === null ? zeroUvs : new BufferAttribute(batch.uvs2.data, 2));
      }
      const animatedFoliage = 'MAP_FOLIAGE_WIND' in surface.material.defines!;
      if (kind === 'height' || animatedFoliage) {
        geometry.setAttribute('mapColor', batch.colors === null ? (kind === 'height' ? whiteVertices : unpainted)
          : new BufferAttribute(batch.colors, 4, true));
      }
      if (animatedFoliage && surface.material.depthWrite) depthIsStatic = false;
      geometry.setIndex(new BufferAttribute(batch.indices, 1));
      geometry.boundingBox = mapBatchBounds(batch.positions).clone();
      geometry.boundingSphere = geometry.boundingBox!.getBoundingSphere(new Sphere());
      own(surface.material);
      if (!pass.sky && !surface.material.depthWrite) colourOnly.push(surface.material);
      if (surface.setTime !== null) {
        timed.push(surface.setTime);
        if (surface.material.depthWrite && surface.material.alphaTest > 0) depthIsStatic = false;
      }
      if (batch.sections.length > 0) geometry.addGroup(0, batch.indices.length, 0);
      const mesh = new Mesh(geometry, batch.sections.length > 0 ? [surface.material] : surface.material);
      if (!pass.sky && !batch.overlay && data.alpha === 'opaque' && data.water === null && !animatedFoliage) {
        // These surfaces write depth using only their positions and the cutaway plane.
        const depth = depthMaterial(surface.material);
        const colour = mesh.material;
        opaqueDepth.push({ mesh, colour, depth: Array.isArray(colour) ? depth.group : depth.surface });
      }
      if (!pass.sky && !batch.overlay && surface.material.depthWrite && data.water === null) {
        // Share the buffers but keep draw groups independent of the color frustum.
        const shadowGeometry = own(new BufferGeometry());
        for (const [name, attribute] of Object.entries(geometry.attributes)) shadowGeometry.setAttribute(name, attribute);
        shadowGeometry.setIndex(geometry.index);
        shadowGeometry.boundingBox = geometry.boundingBox;
        let material = depthMaterial(surface.material).surface;
        if (data.alpha === 'cutout') {
          // Retain authored alpha coverage without sampling the atlas being written.
          const caster = createSurfaceMaterial(batch, { ...pass, uniforms: shadowUniforms }, gridDiagonal);
          material = own(caster.material);
          material.colorWrite = false;
          if (caster.setTime !== null) timed.push(caster.setTime);
        }
        const shadow = new Mesh(shadowGeometry, batch.sections.length > 0 ? [material] : material);
        shadow.frustumCulled = false;
        shadow.matrixAutoUpdate = false;
        shadowRoot.add(shadow);
        shadowSurfaces.push({ mesh: shadow, sections: batch.sections });
      }
      if (data.water !== null && !pass.sky) waterMeshes.push(mesh);
      if (!batch.overlay && (!isBlended(data) || data.water !== null)) {
        // Three's transformed sphere grows by the largest scale axis, even
        // when the geometry is narrow on that axis. Test the actual box.
        mesh.frustumCulled = false;
        cullable.push({ mesh, sections: batch.sections });
      }
      // Over the overlays (a pool floor's caustics), under smoke and fire,
      // whatever the distance sort of map-sized sheets would say.
      if (kind === 'water' || data.response?.glass != null) mesh.renderOrder = -0.5;
      mesh.matrixAutoUpdate = false;
      grid.add(mesh);
      return mesh;
    });

    // Overlays layer beneath other blended surfaces and effects: a higher order on
    // top, within one order the blended ones on the depth-writing ones, and
    // otherwise as listed (the sort is stable).
    const overlays = batches
      .map(({ overlay, order, material }, index) => ({ overlay, order, index, blended: isBlended(map.materials[material]!) }))
      .filter((batch) => batch.overlay)
      .sort((a, b) => a.order - b.order || Number(a.blended) - Number(b.blended));
    overlays.forEach(({ index }, rank) => { meshes[index]!.renderOrder = rank - overlays.length; });
    root.updateMatrixWorld(true);
    if (!pass.sky) {
      for (const { mesh } of shadowSurfaces) mesh.matrix.copy(grid.matrixWorld);
      shadowRoot.updateMatrixWorld(true);
    }
    return { root, grid, meshes, depthIsStatic, setView: mapVisibility(cullable, pass.clipping) };
  };

  const shared = { textures: map.textures, materials: map.materials, texture, white, fullMask, whiteOcclusion, foliageVolumes,
    reflective: cube !== null || lighting.localIbl != null, fog: Boolean(hasFog) };
  const main = surfaces(spatialBatches(map), {
    ...shared, uniforms: { ...common, ...sun(lighting.sunDirection, lighting.sunColor), ...smokeShadows, ...playerShadows, ...pointLights,
      ...localLights?.uniforms, ...wind(map.ambient) }, clipping,
    grid: { origin: map.origin, step: map.step }, worldScale: 1, sky: false, waterOpaqueScene,
  });
  const bounds = new Box3();
  const box = new Box3();
  for (const mesh of main.meshes) bounds.union(box.copy(mesh.geometry.boundingBox!).applyMatrix4(mesh.matrixWorld));

  let occluders: Scene | null = null;
  for (const [side, positions] of mapOccluders(map).entries()) {
    if (positions.length === 0) continue;
    const geometry = own(new BufferGeometry().setAttribute('position', new BufferAttribute(positions, 3)));
    // Keep the occluder slightly behind the real surface to leave shared edges and equal depth intact.
    const material = own(new MeshBasicMaterial({ colorWrite: false, clippingPlanes: clipping, side: side === 0 ? FrontSide : DoubleSide,
      polygonOffset: true, polygonOffsetUnits: 2 }));
    const mesh = new Mesh(geometry, material);
    mesh.matrixAutoUpdate = false;
    mesh.matrix.copy(main.grid.matrixWorld);
    (occluders ??= new Scene()).add(mesh);
  }

  environment(map.ambient, main.root);

  let background: MapSceneObjects['background'] = null;
  if (backdrop !== null || sky !== null) {
    const scene = new Scene();
    if (backdrop !== null) {
      const geometry = own(new BoxGeometry(2, 2, 2));
      const material = own(new ShaderMaterial({
        uniforms: common, vertexShader: BACKDROP_VERTEX, fragmentShader: BACKDROP_FRAGMENT,
        defines: hasFog ? { MAP_FOG: '' } : {},
        side: BackSide, depthTest: false, depthWrite: false,
      }));
      const mesh = new Mesh(geometry, material);
      // Around whatever position the camera has, and behind the 3D skybox.
      mesh.frustumCulled = false;
      mesh.renderOrder = -Number.MAX_SAFE_INTEGER;
      scene.add(mesh);
    }
    // A backdrop: the cutaway does not cut it.
    const reference = sky === null ? null : new Vector3(...sourcePoint(sky.reference));
    const origin = sky === null ? null : new Vector3(...sourcePoint(sky.camera.origin));
    const skyFog = sky === null ? fog : { ...fog, mapFogWorldScale: { value: sky.camera.scale },
      mapFogWorldOrigin: { value: reference!.clone().addScaledVector(origin!, -sky.camera.scale) } };
    const skyObjects = sky === null ? null : surfaces(sky.batches, {
      ...shared, reflective: cube !== null, uniforms: { ...common, ...sun(sky.sunDirection, sky.sunColor),
        ...skyFog, ...wind(sky.ambient), mapHasLocalIbl: { value: false },
      }, clipping: null,
      grid: { origin: sky.origin, step: sky.step }, worldScale: sky.camera.scale, sky: true,
    });
    if (skyObjects !== null) scene.add(skyObjects.root);
    environment(sky?.ambient, scene);
    const skyTextures = sky?.effectTextures;
    const layers = sky?.effects?.layers.filter((layer) => skyTextures?.has(layer.params.colorTexture)) ?? [];
    const effects = layers.length === 0 ? null : own(new SkyEffectsRenderer({ layers }, {
      texture: (path, role) => {
        const index = skyTextures!.get(path);
        if (index === undefined) return null;
        const source = map.textures[index]!;
        const needed = textureExtension(source.encoding, role === 'color');
        if (needed !== null) extensions.add(needed);
        return source;
      },
      ...(hasFog ? { fog: skyFog } : {}),
    }));
    let feathered: Scene | null = null;
    if (effects !== null) {
      scene.add(effects.root);
      timed.push((seconds) => effects.update(seconds));
      if (effects.featheredRoot.children.length > 0) {
        feathered = new Scene();
        feathered.add(effects.featheredRoot);
      }
    }
    background = {
      scene, effects, feathered,
      aim: (camera, target) => {
        (fog['mapSkyAtmosphereEye']!.value as Vector3).copy(camera.position);
        target.quaternion.copy(camera.quaternion);
        target.fov = camera.fov;
        target.aspect = camera.aspect;
        // The skybox is never scaled; its camera moves less than the map's.
        if (sky === null) target.position.set(0, 0, 0);
        else target.position.copy(camera.position).sub(reference!).divideScalar(sky.camera.scale).add(origin!);
        target.updateProjectionMatrix();
        skyObjects?.setView(target);
      },
    };
  }

  return {
    root: main.root,
    bounds,
    background,
    extensions,
    localIbl,
    bakedLocalLights: localLights?.uniforms ?? null,
    fog,
    environmentBrdf: brdf,
    waterOpaqueScene,
    get visibleWater() { return waterMeshes.some((mesh) => mesh.visible); },
    occluders,
    sunCasters: { root: shadowRoot, setView: mapVisibility(shadowSurfaces, clipping) },
    depthIsStatic: main.depthIsStatic,
    setTime: (seconds) => {
      mapTime.value = seconds;
      for (const move of timed) move(seconds);
    },
    setView: (camera) => {
      main.setView(camera);
      if (localLights !== null) {
        viewProjection.multiplyMatrices(camera.projectionMatrix, camera.matrixWorldInverse);
        localLights.update(camera.position, lightFrustum.setFromProjectionMatrix(viewProjection));
      }
    },
    setDepthPass: (active) => {
      depthPass.value = active;
      for (const material of colourOnly) material.visible = !active;
      for (const { mesh, colour, depth } of opaqueDepth) mesh.material = active ? depth : colour;
    },
    dispose: () => {
      main.root.removeFromParent();
      background?.scene.clear();
      occluders?.clear();
      for (const value of disposables) value.dispose();
    },
  };
}
