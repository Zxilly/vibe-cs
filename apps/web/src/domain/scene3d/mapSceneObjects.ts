/**
 * The Three objects of one map scene, owned by one renderer. Several renderers
 * can be alive over the same decoded scene: they share its typed arrays, never
 * a BufferGeometry or Texture, because disposing one frees it everywhere.
 */
import {
  BackSide, Box3, BoxGeometry, BufferAttribute, BufferGeometry, Data3DTexture, DataTexture, DataUtils, DoubleSide, FloatType, FrontSide, Frustum,
  Euler, Group, HalfFloatType, LinearFilter, Matrix4, Mesh, Quaternion, RepeatWrapping, RGFormat,
  MeshBasicMaterial, type PerspectiveCamera, Ray, RGBAFormat, Scene, ShaderMaterial, Sphere, Triangle, Vector2, Vector3, Vector4,
  type Camera, type Material, type Plane, type Texture,
} from 'three';

import type { MapAtmosphere, MapBatch, MapBatchSection, MapDynamicProp, MapFogLayer, MapLocalIbl, MapMaterial, MapReflectionProbe, MapScene } from '../../data/mapSceneBinary';
import type { ReplayDynamicProp } from '../../shared/desktop/generated/ReplayDynamicProp';
import { interpolateDynamicPropState } from '../map/replayModel';
import { mapBatchBounds } from './mapBatchBounds';
import { tonemapCurve } from './mapSceneMath';
import { createSurfaceMaterial, isBlended, type SurfacePass, type Uniforms, type WaterOpaqueSceneUniforms } from './mapSceneMaterials';
import { BACKDROP_FRAGMENT, BACKDROP_VERTEX } from './mapSceneShaders';
import { mapFogWorldToCube } from './mapAtmosphereShader';
import { createBc7TextureArray, createCubeTexture, createReflectionTexture, createTexture, CUBE_EXTENSION, textureExtension } from './mapSceneTextures';
import type { AssetTexture } from '../../data/assetContainer';
import { mapVisibility, type VisibilitySurface } from './mapSceneVisibility';
import { sourcePoint } from './sceneMath';
import { createBakedLocalLightUniforms } from './mapLocalLights';
import { bindFoliageProbes } from './mapFoliageShading';
import type { MapActorProbeUniforms } from './mapActorProbes';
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
type CollisionGrid = Pick<MapScene, 'origin' | 'step' | 'batches'>;
type CollisionMap = CollisionGrid & Pick<MapScene, 'materials'>;
type SurfaceIndex = Required<RagdollSurfaceQuery> & { groundAlong(ray: Ray): number | null };
const collisionSurfaces = new WeakMap<CollisionGrid, SurfaceIndex>();
const renderBatches = new WeakMap<MapScene, readonly MapBatch[]>();
const occluderPositions = new WeakMap<MapScene, readonly Float32Array[]>();
const noReplayProps: readonly ReplayDynamicProp[] = [];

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
    const { positions, indices, visibilityRuns } = batch;
    const buckets = new Map<number, number[]>();
    for (let i = 0; i < indices.length; i += 3) {
      const a = indices[i]! * 3, b = indices[i + 1]! * 3, c = indices[i + 2]! * 3;
      const x = Math.floor((positions[a]! + positions[b]! + positions[c]!) * grid[0]!);
      const y = Math.floor((positions[a + 1]! + positions[b + 1]! + positions[c + 1]!) * grid[1]!);
      const z = Math.floor((positions[a + 2]! + positions[b + 2]! + positions[c + 2]!) * grid[2]!);
      const cell = (x * cellsY + y) * cellsZ + z;
      let bucket = buckets.get(cell);
      if (bucket === undefined) buckets.set(cell, bucket = []);
      bucket.push(i);
    }
    if (buckets.size === 1) return batch;
    const grouped = new Uint16Array(indices.length);
    const sections: MapBatchSection[] = [];
    const runs: number[] = [];
    let cursor = 0;
    for (const [, bucket] of [...buckets].toSorted(([a], [b]) => a - b)) {
      const min: [number, number, number] = [0xffff, 0xffff, 0xffff], max: [number, number, number] = [0, 0, 0];
      let run = 0;
      for (const triangle of bucket) {
        for (let corner = 0; corner < 3; corner++) {
          const index = indices[triangle + corner]!;
          grouped[cursor++] = index;
          for (let axis = 0; axis < 3; axis++) {
            const q = positions[index * 3 + axis]!;
            min[axis] = Math.min(q, min[axis]!);
            max[axis] = Math.max(q, max[axis]!);
          }
        }
        if (visibilityRuns !== undefined) {
          while (visibilityRuns[run]! <= triangle) run += 3;
          const start = visibilityRuns[run + 1]!, count = visibilityRuns[run + 2]!;
          const previous = runs.length - 3;
          if (runs[previous + 1] === start && runs[previous + 2] === count) {
            runs[previous] = cursor;
          } else {
            runs.push(cursor, start, count);
          }
        }
      }
      sections.push({ indexCount: bucket.length * 3, min, max });
    }
    return { ...batch, indices: grouped, sections, ...(visibilityRuns === undefined ? {} : { visibilityRuns: new Uint32Array(runs) }) };
  });
  renderBatches.set(map, batches);
  return batches;
}

/** Static collision uses Source coordinates and the full map, independent of view culling and cutaways. */
export function buildMapSurfaceQuery(map: CollisionMap): Required<RagdollSurfaceQuery> {
  return surfaceIndex(map, (batch) => isStaticSolid(batch, map.materials[batch.material]!));
}

function surfaceIndex(grid: CollisionGrid, solidBatch: (batch: MapBatch) => boolean): SurfaceIndex {
  const existing = collisionSurfaces.get(grid);
  if (existing !== undefined) return existing;
  const { origin, step } = grid;
  const solid = grid.batches.filter(solidBatch);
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
  let rayDistance = Infinity;
  const rayGround = (node: CollisionNode, ray: Ray): void => {
    if (!ray.intersectsBox(node.bounds)) return;
    if ('left' in node) { rayGround(node.left, ray); rayGround(node.right, ray); return; }
    for (let i = node.first; i < node.end; i++) {
      readTriangle(i);
      if (ray.intersectTriangle(triangle.a, triangle.b, triangle.c, true, hit) === null
        || triangle.getNormal(normal).dot(ray.direction) > -0.65) continue;
      rayDistance = Math.min(rayDistance, ray.origin.distanceTo(hit));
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
  const query: SurfaceIndex = {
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
    groundAlong(ray) {
      rayDistance = Infinity;
      if (root !== null) rayGround(root, ray);
      return rayDistance === Infinity ? null : rayDistance;
    },
  };
  collisionSurfaces.set(grid, query);
  return query;
}

/** Prefer a matching targetname within the spawn tolerance. A unique name also survives a moved pivot. */
function matchDynamicProps(props: readonly MapDynamicProp[], tracks: readonly ReplayDynamicProp[]): Map<MapDynamicProp, ReplayDynamicProp> {
  const tolerance = 8;
  const candidates = props.flatMap((prop) => tracks.flatMap((track) => {
    const kind = prop.kind === 'rotatingDoor' ? 'rotating_door' : prop.kind;
    if (track.kind !== kind) return [];
    const distance = Math.hypot(...prop.pivotOrigin.map((value, i) => value - track.spawn_origin[i]!));
    const named = prop.name !== null && prop.name === track.name;
    if (distance <= tolerance) return [{ prop, track, distance, priority: named ? 0 : 1 }];
    if (named && props.filter((other) => other.kind === prop.kind && other.name === prop.name).length === 1
      && tracks.filter((other) => other.kind === track.kind && other.name === track.name).length === 1) {
      return [{ prop, track, distance, priority: 2 }];
    }
    return [];
  }));
  candidates.sort((a, b) => a.priority - b.priority || a.distance - b.distance
    || a.prop.entityIndex - b.prop.entityIndex || a.track.id - b.track.id);
  const matches = new Map<MapDynamicProp, ReplayDynamicProp>();
  const used = new Set<ReplayDynamicProp>();
  for (const { prop, track } of candidates) {
    if (matches.has(prop) || used.has(track)) continue;
    matches.set(prop, track);
    used.add(track);
  }
  return matches;
}

function propPose(prop: MapDynamicProp, track: ReplayDynamicProp | undefined, tick: number) {
  const state = track === undefined ? undefined : interpolateDynamicPropState(track, tick);
  return {
    visible: prop.kind === 'breakable' ? state?.intact ?? prop.initiallyVisible : prop.initiallyVisible,
    angles: prop.kind === 'rotatingDoor' ? state?.angles ?? prop.initialAngles : prop.initialAngles,
  };
}

/** Source model axes are Rz(yaw) Ry(pitch) Rx(roll). */
function propRotation(target: Quaternion, euler: Euler, [pitch, yaw, roll]: readonly [number, number, number]): Quaternion {
  const radians = Math.PI / 180;
  return target.setFromEuler(euler.set(roll * radians, pitch * radians, yaw * radians, 'ZYX'));
}

function dynamicSurfaceQuery(map: MapScene, props: readonly MapDynamicProp[], matches: () => ReadonlyMap<MapDynamicProp, ReplayDynamicProp>,
  currentTick: () => number): Required<RagdollSurfaceQuery> {
  const world = buildMapSurfaceQuery(map);
  if (props.length === 0) return world;
  const colliders = props.map((prop) => ({
    prop, pivot: new Vector3(...prop.pivotOrigin), rotation: new Quaternion(), inverse: new Quaternion(),
    index: surfaceIndex(prop, (batch) => !batch.overlay && map.materials[batch.material]!.water === null),
    visible: false,
  }));
  const euler = new Euler(), ray = new Ray(), point = new Vector3(), normal = new Vector3();
  const local: [number, number, number] = [0, 0, 0];
  let lastTick = NaN;
  let lastMatches: ReadonlyMap<MapDynamicProp, ReplayDynamicProp> | undefined;
  const sample = (tick: number) => {
    const tracks = matches();
    if (lastTick === tick && lastMatches === tracks) return;
    lastTick = tick;
    lastMatches = tracks;
    for (const collider of colliders) {
      const { prop, rotation, inverse } = collider;
      const pose = propPose(prop, tracks.get(prop), tick);
      collider.visible = pose.visible;
      if (pose.visible) inverse.copy(propRotation(rotation, euler, pose.angles)).invert();
    }
  };
  return {
    sampleGround(x, y, z, tick = currentTick()) {
      sample(tick);
      let floor = world.sampleGround(x, y, z);
      for (const { pivot, inverse, index, visible } of colliders) {
        if (!visible) continue;
        ray.origin.set(x, y, z + 3).sub(pivot).applyQuaternion(inverse);
        ray.direction.set(0, 0, -1).applyQuaternion(inverse);
        const distance = index.groundAlong(ray);
        if (distance !== null) floor = Math.max(floor ?? -Infinity, z + 3 - distance);
      }
      return floor;
    },
    resolveCollision(position, radius, tick = currentTick()) {
      sample(tick);
      let contact = world.resolveCollision(position, radius);
      for (const { pivot, rotation, inverse, index, visible } of colliders) {
        if (!visible) continue;
        point.fromArray(position).sub(pivot).applyQuaternion(inverse).toArray(local);
        const hit = index.resolveCollision(local, radius);
        if (hit !== null && (contact === null || hit.depth > contact.depth)) {
          contact = { depth: hit.depth, normal: normal.fromArray(hit.normal).applyQuaternion(rotation).toArray() };
        }
      }
      return contact;
    },
  };
}

/** The shader program a map surface's material shares with the others, numbered per map; 0 for anything else. */
export const surfaceProgram = (material: Material): number => (material.userData['program'] as number | undefined) ?? 0;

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
  readonly sunCasters: { readonly root: Group; readonly dynamicRoot: Group; setView(camera: Camera): void };
  readonly surfaceQuery: Required<RagdollSurfaceQuery>;
  updateDynamicProps(replayDynamicProps: readonly ReplayDynamicProp[] | undefined, tick: number): void;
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
  return map?.fog ?? fogUniforms();
}

function skyUniforms(backdrop: MapScene['backdrop'], cube: Texture | null): Uniforms {
  const yaw = (backdrop?.yaw ?? 0) * Math.PI / 180;
  return {
    skyCube: { value: cube },
    skyIntensity: { value: backdrop?.intensity ?? [0, 0, 0] },
    skyBackdrop: { value: backdrop?.shader ?? [0, 0, 1] },
    skyYaw: { value: [Math.cos(yaw), Math.sin(yaw)] },
    mapSkyMaxLod: { value: (backdrop?.mips.length ?? 1) - 1 },
    mapHasSky: { value: cube !== null },
  };
}

/** One nearest-filtered table for cell heads, candidate lists and probe records. */
function reflectionLookup(ibl: MapLocalIbl, brdf: Uint16Array | null | undefined, waves: MapScene['textures'][number] | undefined) {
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
  const brdfStart = firstProbe + 8 * ibl.probes.length;
  const wavesStart = brdfStart + (brdf?.length ?? 0) / 2;
  const waveMip = waves?.encoding === 'rgba8' && waves.mips.length === 1 ? waves.mips[0] : undefined;
  const width = 1024;
  const height = Math.ceil((wavesStart + (waveMip?.data.length ?? 0) / 4) / width);
  const data = new Float32Array(width * height * 4);
  data.set(headers);
  data.set(lists, headers.length);
  if (brdf) {
    for (let i = 0; i < brdf.length; i += 2) {
      const at = brdfStart * 4 + i * 2;
      data[at] = DataUtils.fromHalfFloat(brdf[i]!);
      data[at + 1] = DataUtils.fromHalfFloat(brdf[i + 1]!);
    }
  }
  if (waveMip) {
    for (const [index, byte] of waveMip.data.entries()) data[wavesStart * 4 + index] = byte / 255;
  }
  ibl.probes.forEach((probe, i) => {
    const { rows, origin, slice, mins, maxs, projectionMins, projectionMaxs, edgeFade } = probe;
    const inverseFade = edgeFade.map((distance) => 1 / Math.max(distance, 0.01));
    const at = (firstProbe + 8 * i) * 4;
    if (probe.normalization !== undefined) data.set(probe.normalization, at + 28);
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
  const wetWavesRegion = waveMip === undefined ? null : [wavesStart, waveMip.width, waveMip.height];
  return { texture, origin, dimensions, cellSize, firstProbe, brdfStart, wetWavesRegion };
}

function reflectionUniforms(ibl: MapLocalIbl | null = null, own?: (texture: Texture) => Texture, brdf?: Uint16Array | null,
  waves?: MapScene['textures'][number]): Uniforms {
  const grid = ibl === null || ibl.probes.length === 0 ? null : reflectionLookup(ibl, brdf, waves);
  return {
    mapHasLocalIbl: { value: grid !== null },
    mapIblAtlas: { value: ibl === null ? null : own!(createReflectionTexture(ibl)) },
    mapIblLookup: { value: grid === null ? null : own!(grid.texture) },
    mapIblGrid: { value: grid?.dimensions ?? new Vector3() },
    mapIblOrigin: { value: grid?.origin ?? new Vector3() },
    mapIblCell: { value: grid?.cellSize ?? 1 },
    mapIblFirstProbe: { value: grid?.firstProbe ?? 0 },
    mapIblColumns: { value: ibl?.columns ?? 1 },
    ...(grid && brdf ? { mapIblBrdfStart: { value: grid.brdfStart } } : {}),
    ...(grid?.wetWavesRegion ? { wetWavesRegion: { value: grid.wetWavesRegion } } : {}),
  };
}

function fogUniforms(fog?: MapAtmosphere, backdrop?: MapScene['backdrop'], texture: Texture | null = null): Uniforms {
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
  const cubeRange = range(texture === null ? null : cube);
  return {
    mapGradientFog: { value: range(gradient) },
    mapGradientFogHeight: { value: height(gradient) },
    mapGradientFogColor: { value: gradient?.color ?? [0, 0, 0] },
    mapCubemapFog: { value: new Vector3(cubeRange.x, cubeRange.y, cubeRange.w) },
    mapCubemapFogAlpha: { value: cubeRange.z },
    mapCubemapFogHeight: { value: height(cube) },
    mapCubemapFogLod: { value: cube?.lod ?? 0 },
    mapFogCube: { value: texture },
    mapFogWorldToCube: { value: mapFogWorldToCube(backdrop?.yaw ?? 0, backdrop?.shader?.[0] ?? 0) },
    mapFogCubeIntensity: { value: backdrop?.intensity ?? [0, 0, 0] },
    mapFogCubeMaxLod: { value: (backdrop?.mips.length ?? 1) - 1 },
    mapHorizonFogDistance: { value: Math.max(gradient?.enabled ? gradient.end : 0, cube?.enabled ? cube.end : 0) },
    mapFogWorldOrigin: { value: new Vector3() },
    mapFogWorldScale: { value: 1 },
    mapSkyAtmosphereEye: { value: new Vector3() },
  };
}

export function createMapSceneObjects(
  map: MapScene, clipping: Plane[], smokeShadows?: SmokeSunShadowUniforms, mapOutputLinear = { value: false },
  playerShadows?: PlayerSunShadowPass['uniforms'], pointLights?: DynamicPointLightUniforms,
  waterBlueNoise = { value: null as Texture | null },
  lightProbes?: MapActorProbeUniforms,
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
  const cubes = new WeakMap<ArrayBufferLike, Map<number, Texture>>();
  const acquireCube = (source: MapScene['backdrop']): Texture | null => {
    if (source === null) return null;
    const { buffer, byteOffset } = source.mips[0]!;
    let textures = cubes.get(buffer);
    if (textures === undefined) {
      textures = new Map();
      cubes.set(buffer, textures);
    }
    let texture = textures.get(byteOffset);
    if (texture === undefined) {
      texture = own(createCubeTexture(source));
      textures.set(byteOffset, texture);
      extensions.add(CUBE_EXTENSION);
    }
    return texture;
  };
  const cube = acquireCube(backdrop);
  const skyLight = skyUniforms(backdrop, cube);
  const brdf = map.environmentBrdf == null ? null : own(new DataTexture(map.environmentBrdf, 64, 64, RGFormat, HalfFloatType));
  if (brdf !== null) {
    brdf.magFilter = brdf.minFilter = LinearFilter;
    brdf.needsUpdate = true;
  }
  const wetWavesIndex = map.materials.find((material) => material.wetness)?.wetness?.waves;
  const { mapIblBrdfStart, wetWavesRegion, ...probeUniforms } = reflectionUniforms(lighting.localIbl ?? null, own, map.environmentBrdf,
    wetWavesIndex === undefined ? undefined : map.textures[wetWavesIndex]);
  const localIbl = { ...skyLight, ...probeUniforms };
  const fogBackdrop = map.fogBackdrop ?? backdrop;
  const fogCube = acquireCube(fogBackdrop);
  const fog = fogUniforms(lighting.fog, fogBackdrop, fogCube);
  const hasFog = (atmosphere: MapAtmosphere | undefined, texture: Texture | null) => Boolean(
    atmosphere?.gradient?.enabled && atmosphere.gradient.maxOpacity > 0
    || texture !== null && atmosphere?.cubemap?.enabled && atmosphere.cubemap.maxOpacity > 0);
  const worldHasFog = hasFog(lighting.fog, fogCube);
  const worldFogOwnCube = fogCube !== cube;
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
    ...(mapIblBrdfStart === undefined ? {} : { mapIblBrdfStart }),
    ...(wetWavesRegion === undefined ? {} : { wetWavesRegion }),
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
  const dynamicShadowRoot = new Group();
  const shadowSurfaces: { mesh: Mesh; sections: readonly MapBatchSection[] }[] = [];
  const depthMaterials = new Map<Material['side'], { surface: MeshBasicMaterial; group: MeshBasicMaterial[] }>();
  const opaqueDepth: { mesh: Mesh; colour: Material | Material[]; depth: Material | Material[] }[] = [];
  const waterMeshes: Mesh[] = [];
  // Every surface is one shader source; Three keys its programs by these. A key that differs from Three's
  // costs program switches, never a wrong draw.
  const programs = new Map<string, number>();
  const numberProgram = (material: MeshBasicMaterial) => {
    const key = `${JSON.stringify(material.defines)}|${material.side}|${material.alphaTest > 0}|${material.clippingPlanes?.length ?? 0}`;
    let program = programs.get(key);
    if (program === undefined) programs.set(key, program = programs.size + 1);
    material.userData['program'] = program;
  };
  const depthMaterial = ({ side, clippingPlanes }: MeshBasicMaterial) => {
    let depth = depthMaterials.get(side);
    if (depth === undefined) {
      const surface = own(new MeshBasicMaterial({ side, clippingPlanes, colorWrite: false }));
      depth = { surface, group: [surface] };
      depthMaterials.set(side, depth);
    }
    return depth;
  };
  const surfaces = (batches: readonly MapBatch[], pass: SurfacePass, dynamicShadow?: Group, visibility?: MapScene['visibility']) => {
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
    const [sx, sy, sz] = pass.grid.step;
    const maxStep = Math.max(sx, sy, sz);
    const gridDiagonal = Math.hypot(sx, sy, sz);
    const cullable: VisibilitySurface[] = [];
    let depthIsStatic = true;
    const shadowUniforms: Uniforms = { ...pass.uniforms, mapDepthOnly: { value: true } };
    delete shadowUniforms['playerSunShadowEnabled'];
    delete shadowUniforms['playerSunShadowDepth'];
    const meshes = batches.map((batch) => {
      const data = map.materials[batch.material]!;
      const geometry = own(new BufferGeometry());
      geometry.setAttribute('position', new BufferAttribute(batch.positions, 3));
      if (batch.normals != null) geometry.setAttribute('mapVertexNormal', new BufferAttribute(batch.normals, 2));
      geometry.setAttribute('uv', new BufferAttribute(batch.uvs, 2));
      geometry.setAttribute('tint', batch.tints === null ? whiteVertices : new BufferAttribute(batch.tints, 4, true));
      if (batch.lightmapUvs !== null) geometry.setAttribute('mapLightmapUv', new BufferAttribute(batch.lightmapUvs, 2, true));
      if (batch.light !== null) geometry.setAttribute('mapLight', new BufferAttribute(batch.light, 4, true));
      const kind = data.water !== null ? 'water' : data.blend?.kind;
      const visibilityRuns = visibility === undefined ? undefined : batch.visibilityRuns;
      const fade = batch.distanceFade === undefined ? undefined : { range: batch.distanceFade, opacity: { value: 1 } };
      const batchPass = fade === undefined ? pass : { ...pass, placementOpacity: fade.opacity };
      const surface = createSurfaceMaterial(batch, batchPass, gridDiagonal);
      if (fade !== undefined && surface.material.depthWrite) depthIsStatic = false;
      if ('MAP_PAINT' in surface.material.defines!) {
        geometry.setAttribute('mapPaint', batch.paint === null ? unpainted : new BufferAttribute(batch.paint, 4, true));
      }
      if ('MAP_SECOND_UV' in surface.material.defines!) {
        geometry.setAttribute('mapUv2', batch.uvs2 === null ? zeroUvs : new BufferAttribute(batch.uvs2.data, 2));
      }
      const animatedFoliage = 'MAP_FOLIAGE_WIND' in surface.material.defines!;
      const foliageLighting = 'MAP_FOLIAGE_VERTEX_LIGHTING' in surface.material.defines!;
      if (kind === 'height' || animatedFoliage || foliageLighting) {
        geometry.setAttribute('mapColor', batch.colors === null ? (kind === 'height' || foliageLighting ? whiteVertices : unpainted)
          : new BufferAttribute(batch.colors, 4, true));
      }
      if (animatedFoliage && surface.material.depthWrite) depthIsStatic = false;
      geometry.setIndex(new BufferAttribute(batch.indices, 1));
      geometry.boundingBox = mapBatchBounds(batch.positions).clone();
      // Three scales a mesh's bounding sphere by the largest grid step. Convert the
      // true world-space half-diagonal back into that scale so tall/narrow batches
      // (decals, translucent panels, dynamic props) keep a tight frustum sphere.
      const sphere = new Sphere();
      if (geometry.boundingBox.isEmpty()) {
        sphere.makeEmpty();
      } else {
        geometry.boundingBox.getCenter(sphere.center);
        const { min, max } = geometry.boundingBox;
        sphere.radius = maxStep > 0
          ? 0.5 * Math.hypot((max.x - min.x) * sx, (max.y - min.y) * sy, (max.z - min.z) * sz) / maxStep
          : 0;
      }
      geometry.boundingSphere = sphere;
      own(surface.material);
      numberProgram(surface.material);
      if (!pass.sky && !surface.material.depthWrite) colourOnly.push(surface.material);
      if (surface.setTime !== null) {
        timed.push(surface.setTime);
        if (surface.material.depthWrite && surface.material.alphaTest > 0) depthIsStatic = false;
      }
      const grouped = batch.sections.length > 0 || visibilityRuns !== undefined;
      if (grouped) geometry.addGroup(0, batch.indices.length, 0);
      const mesh = new Mesh(geometry, grouped ? [surface.material] : surface.material);
      if (!pass.sky && !batch.overlay && data.alpha === 'opaque' && data.water === null && !animatedFoliage && fade === undefined) {
        // These surfaces write depth using only their positions and the cutaway plane.
        const depth = depthMaterial(surface.material);
        const colour = mesh.material;
        opaqueDepth.push({ mesh, colour, depth: Array.isArray(colour) ? depth.group : depth.surface });
      }
      if (!pass.sky && !batch.overlay && !data.noShadowCast && surface.material.depthWrite && data.water === null) {
        // Share the buffers but keep draw groups independent of the color frustum.
        const shadowGeometry = own(new BufferGeometry());
        for (const [name, attribute] of Object.entries(geometry.attributes)) shadowGeometry.setAttribute(name, attribute);
        shadowGeometry.setIndex(geometry.index);
        shadowGeometry.boundingBox = geometry.boundingBox;
        shadowGeometry.boundingSphere = geometry.boundingSphere;
        let material = depthMaterial(surface.material).surface;
        if (data.alpha === 'cutout' || fade !== undefined) {
          // Retain authored alpha coverage without sampling the atlas being written.
          const caster = createSurfaceMaterial(batch, { ...batchPass, uniforms: shadowUniforms }, gridDiagonal);
          material = own(caster.material);
          numberProgram(material);
          material.colorWrite = false;
          if (caster.setTime !== null) timed.push(caster.setTime);
        }
        const shadow = new Mesh(shadowGeometry, batch.sections.length > 0 ? [material] : material);
        shadow.matrixAutoUpdate = false;
        shadow.matrix.copy(grid.matrix);
        if (dynamicShadow === undefined && fade === undefined) {
          shadow.frustumCulled = false;
          shadowRoot.add(shadow);
          shadowSurfaces.push({ mesh: shadow, sections: batch.sections });
        } else {
          if (batch.sections.length > 0) shadowGeometry.addGroup(0, batch.indices.length, 0);
          (dynamicShadow ?? dynamicShadowRoot).add(shadow);
        }
      }
      if (data.water !== null && !pass.sky) waterMeshes.push(mesh);
      const frustumByBounds = fade !== undefined || !batch.overlay && (!isBlended(data) || data.water !== null);
      if (dynamicShadow === undefined && (frustumByBounds || visibilityRuns !== undefined)) {
        // Three's transformed sphere grows by the largest scale axis, even
        // when the geometry is narrow on that axis. Test the actual box.
        mesh.frustumCulled = !frustumByBounds;
        cullable.push({ mesh, sections: batch.sections, ...(fade === undefined ? {} : { fade }),
          ...(visibilityRuns === undefined ? {} : { visibilityRuns, pvsOnly: !frustumByBounds }) });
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
      .toSorted((a, b) => a.order - b.order || Number(a.blended) - Number(b.blended));
    overlays.forEach(({ index }, rank) => { meshes[index]!.renderOrder = rank - overlays.length; });
    root.updateMatrixWorld(true);
    return { root, grid, meshes, depthIsStatic, setView: mapVisibility(cullable, pass.clipping, visibility) };
  };

  const heightArrays = new Map<string, Texture>();
  const heightArray = (indices: readonly number[]): Texture => {
    const key = indices.join(',');
    let array = heightArrays.get(key);
    if (!array) {
      array = own(createBc7TextureArray(indices.map((index) => map.textures[index]! as AssetTexture<'bc7'>)));
      heightArrays.set(key, array);
      extensions.add(CUBE_EXTENSION);
    }
    return array;
  };
  const shared = { textures: map.textures, materials: map.materials, texture, heightArray, white, fullMask, whiteOcclusion, foliageVolumes,
    reflective: cube !== null || lighting.localIbl != null, fog: worldHasFog, fogOwnCube: worldFogOwnCube, wetWeather: lighting.wetWeather,
    ...(wetWavesRegion === undefined ? {} : { packedWetWaves: wetWavesIndex! }),
  };
  const worldPass: SurfacePass = {
    ...shared, uniforms: { ...common, ...sun(lighting.sunDirection, lighting.sunColor), ...smokeShadows, ...playerShadows, ...pointLights,
      ...localLights?.uniforms, ...wind(map.ambient),
      ...(map.hasLightProbes && lightProbes !== undefined ? bindFoliageProbes(lightProbes) : {}) }, clipping,
    grid: { origin: map.origin, step: map.step }, worldScale: 1, sky: false, waterOpaqueScene,
    waterBlueNoise,
  };
  const main = surfaces(spatialBatches(map), worldPass, undefined, map.visibility);
  shadowRoot.updateMatrixWorld(true);
  const bounds = new Box3();
  const box = new Box3();
  for (const mesh of main.meshes) bounds.union(box.copy(mesh.geometry.boundingBox!).applyMatrix4(mesh.matrixWorld));

  const props = map.dynamicProps ?? [];
  const euler = new Euler(), sourceRotation = new Quaternion();
  const placements = props.map((prop) => {
    const group = new Group(), shadow = new Group();
    group.name = `dynamic-prop:${prop.entityIndex}`;
    group.position.fromArray(sourcePoint(prop.pivotOrigin));
    shadow.position.copy(group.position);
    const { root, meshes } = surfaces(prop.batches, { ...worldPass, grid: prop }, shadow);
    group.add(root);
    main.root.add(group);
    if (shadow.children.length > 0) dynamicShadowRoot.add(shadow);
    return { prop, group, shadow, meshes };
  });
  let replayProps = noReplayProps;
  let matches = new Map<MapDynamicProp, ReplayDynamicProp>();
  let propTick = -Infinity;
  const updateDynamicProps = (tracks: readonly ReplayDynamicProp[] = noReplayProps, tick: number) => {
    if (tracks !== replayProps) {
      replayProps = tracks;
      matches = matchDynamicProps(props, tracks);
    }
    propTick = tick;
    for (const { prop, group, shadow } of placements) {
      const { visible, angles } = propPose(prop, matches.get(prop), tick);
      group.visible = shadow.visible = visible;
      const { x, y, z, w } = propRotation(sourceRotation, euler, angles);
      group.quaternion.set(x, z, -y, w);
      shadow.quaternion.copy(group.quaternion);
    }
  };
  updateDynamicProps(undefined, propTick);
  main.root.updateMatrixWorld(true);
  for (const { meshes } of placements) for (const mesh of meshes) {
    bounds.union(box.copy(mesh.geometry.boundingBox!).applyMatrix4(mesh.matrixWorld));
  }
  const surfaceQuery = dynamicSurfaceQuery(map, props, () => matches, () => propTick);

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
        defines: worldHasFog ? { MAP_FOG: '', ...(worldFogOwnCube ? { MAP_FOG_OWN_CUBE: '' } : {}) } : {},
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
    const skyFogBackdrop = sky?.fog === undefined ? fogBackdrop : sky.fogBackdrop ?? backdrop;
    const skyFogCube = acquireCube(skyFogBackdrop);
    const skyAtmosphere = sky?.fog ?? lighting.fog;
    const skyHasFog = hasFog(skyAtmosphere, skyFogCube);
    const skyFogOwnCube = skyFogCube !== cube;
    const skyFog = sky === null ? fog : { ...fogUniforms(skyAtmosphere, skyFogBackdrop, skyFogCube), mapFogWorldScale: { value: sky.camera.scale },
      mapFogWorldOrigin: { value: reference!.clone().addScaledVector(origin!, -sky.camera.scale) } };
    const skyObjects = sky === null ? null : surfaces(sky.batches, {
      ...shared, reflective: cube !== null, fog: skyHasFog, fogOwnCube: skyFogOwnCube, uniforms: { ...common, ...sun(sky.sunDirection, sky.sunColor),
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
      ...(skyHasFog ? { fog: { ...skyLight, ...skyFog }, fogOwnCube: skyFogOwnCube } : {}),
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
    sunCasters: { root: shadowRoot, dynamicRoot: dynamicShadowRoot, setView: mapVisibility(shadowSurfaces, clipping) },
    surfaceQuery,
    updateDynamicProps,
    depthIsStatic: main.depthIsStatic && props.length === 0,
    setTime: (seconds) => {
      mapTime.value = seconds;
      for (const move of timed) move(seconds);
    },
    setView: (camera) => {
      const usesPvs = main.setView(camera);
      // The fused early-depth mesh has no source draw ranges. In a PVS view
      // depth must come from the same surviving surfaces as color.
      if (occluders !== null) occluders.visible = !usesPvs;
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
