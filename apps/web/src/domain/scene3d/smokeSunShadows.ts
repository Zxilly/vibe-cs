import { DataArrayTexture, LinearFilter, RGFormat, Vector3 } from 'three';

import type { SmokeFieldFrame } from './smokeField';
import { SMOKE_CELL, SMOKE_EDGE, type SmokeVoxelRuns } from './smokeGrid';
import type { Point3 } from './sceneMath';
import type { SmokeVolume } from './smokeVolume';

const TILE_EDGE = 48;
const TILE_BYTES = TILE_EDGE ** 2 * 2;
const RECENT_PROJECTIONS = 64;
const MAX_CASTERS = 16;
const CORNER_EDGE = SMOKE_EDGE + 1;
const CORNER_PLANE = CORNER_EDGE ** 2;
const CORE_HIT_DENSITY = 0.025;
const BLOCKER_SAMPLE_STEP = 1.5;
const BLOCKER_DEPTH_BIAS = 5 / SMOKE_CELL;
const SHADOW_COVERAGE_LIMIT = 0.95;

interface ShadowProjection {
  readonly minimum: Point3;
  readonly inverseSpan: Point3;
}

interface ShadowTile extends ShadowProjection {
  readonly id: string;
  readonly field: SmokeFieldFrame;
}

interface CachedProjection extends ShadowProjection {
  readonly core: WeakRef<SmokeVoxelRuns>;
  readonly expanded: WeakRef<SmokeVoxelRuns>;
  readonly pixels: Uint8Array;
}

const toByte = (value: number) => Math.round(Math.min(1, Math.max(0, value)) * 255);
const mix = (a: number, b: number, weight: number) => a + (b - a) * weight;

/** Pack the four XY corners at each Z plane and replicate boundary texels for edge clamping. */
function writeCornerGrid(
  history: Uint8Array, channel: number, grid: Uint32Array, bounds: ReturnType<typeof fitShadowBounds>,
): void {
  // Rays stay inside the clipped bounds. Pad one corner for rounding and keep
  // the additional upper Z plane read by trilinear interpolation.
  const firstX = Math.max(0, Math.floor(bounds.minX + 0.5) - 1);
  const firstY = Math.max(0, Math.floor(bounds.minY + 0.5) - 1);
  const firstZ = Math.max(0, Math.floor(bounds.minZ + 0.5) - 1);
  const lastX = Math.min(SMOKE_EDGE, Math.floor(bounds.maxX + 0.5) + 1);
  const lastY = Math.min(SMOKE_EDGE, Math.floor(bounds.maxY + 0.5) + 1);
  const lastZ = Math.min(SMOKE_EDGE + 1, Math.floor(bounds.maxZ + 0.5) + 2);
  const beforeX = Math.max(0, firstX - 1);
  for (let z = firstZ; z <= lastZ; z += 1) {
    const sourceSlice = Math.min(SMOKE_EDGE - 1, Math.max(0, z - 1)) * SMOKE_EDGE ** 2;
    for (let y = firstY; y <= lastY; y += 1) {
      const nearRow = sourceSlice + Math.max(0, y - 1) * SMOKE_EDGE;
      const farRow = sourceSlice + Math.min(SMOKE_EDGE - 1, y) * SMOKE_EDGE;
      const row = y * CORNER_EDGE + z * CORNER_PLANE;
      let near = history[(nearRow + beforeX) * 4 + channel]!;
      let far = history[(farRow + beforeX) * 4 + channel]!;
      for (let x = firstX; x <= lastX; x += 1) {
        const texel = Math.min(SMOKE_EDGE - 1, x);
        const nearNext = history[(nearRow + texel) * 4 + channel]!;
        const farNext = history[(farRow + texel) * 4 + channel]!;
        grid[row + x] = near | (nearNext << 8) | (far << 16) | (farNext << 24);
        near = nearNext;
        far = farNext;
      }
    }
  }
}

function sampleDensity(grid: Readonly<Uint32Array>, x: number, y: number, z: number): number {
  const sx = x + 0.5, sy = y + 0.5, sz = z + 0.5;
  // The clipped sample lies inside the grid, so truncation equals floor here.
  const ix = sx | 0, iy = sy | 0, iz = sz | 0;
  const fx = sx - ix, fy = sy - iy, fz = sz - iz;
  const at = ix + CORNER_EDGE * iy + CORNER_PLANE * iz;
  const lower = grid[at]!, upper = grid[at + CORNER_PLANE]!;
  if ((lower | upper) === 0) return 0;
  const front = mix(mix(lower & 255, (lower >>> 8) & 255, fx), mix((lower >>> 16) & 255, lower >>> 24, fx), fy);
  const back = mix(mix(upper & 255, (upper >>> 8) & 255, fx), mix((upper >>> 16) & 255, upper >>> 24, fx), fy);
  return mix(front, back, fz) / 255;
}

function fitShadowBounds(runs: SmokeVoxelRuns, basis: readonly [Vector3, Vector3, Vector3]) {
  const minimum: [number, number, number] = [Infinity, Infinity, Infinity];
  const maximum = [-Infinity, -Infinity, -Infinity];
  const midpoint = (SMOKE_EDGE - 1) / 2;
  let minX = SMOKE_EDGE, minY = SMOKE_EDGE, minZ = SMOKE_EDGE;
  let maxX = 0, maxY = 0, maxZ = 0;
  for (const [start, count] of runs) {
    const end = start + count;
    // The projected extrema of a contiguous row lie at its endpoints.
    for (let from = start; from < end;) {
      const row = Math.floor(from / SMOKE_EDGE);
      const afterRow = (row + 1) * SMOKE_EDGE;
      const to = Math.min(end, afterRow);
      const firstX = from % SMOKE_EDGE;
      const lastX = (to - 1) % SMOKE_EDGE;
      const y = row % SMOKE_EDGE;
      const z = Math.floor(row / SMOKE_EDGE);
      minX = Math.min(minX, firstX);
      maxX = Math.max(maxX, lastX + 1);
      minY = Math.min(minY, y);
      maxY = Math.max(maxY, y + 1);
      minZ = Math.min(minZ, z);
      maxZ = Math.max(maxZ, z + 1);
      for (let i = 0; i < basis.length; i += 1) {
        const axis = basis[i]!;
        const first = (firstX - midpoint) * axis.x + (y - midpoint) * axis.y + (z - midpoint) * axis.z;
        const last = (lastX - midpoint) * axis.x + (y - midpoint) * axis.y + (z - midpoint) * axis.z;
        minimum[i] = Math.min(minimum[i]!, first, last);
        maximum[i] = Math.max(maximum[i]!, first, last);
      }
      from = to;
    }
  }
  basis.forEach(({ x, y, z }, i) => {
    // Trilinear filtering reaches a full cell from each occupied texel centre.
    const reach = Math.abs(x) + Math.abs(y) + Math.abs(z);
    minimum[i] = minimum[i]! - reach;
    maximum[i] = maximum[i]! + reach;
  });
  return { minimum, maximum,
    minX: Math.max(0, minX - 0.5), minY: Math.max(0, minY - 0.5), minZ: Math.max(0, minZ - 0.5),
    maxX: Math.min(SMOKE_EDGE, maxX + 0.5), maxY: Math.min(SMOKE_EDGE, maxY + 0.5), maxZ: Math.min(SMOKE_EDGE, maxZ + 0.5),
  };
}

function distanceToCellFace(at: number, direction: number, inverse: number): number {
  if (direction === 0) return Infinity;
  const next = direction > 0 ? Math.ceil(at) - 1 : Math.floor(at) + 1;
  return (at - next) * inverse;
}

function projectVoxels(
  field: SmokeFieldFrame, volume: SmokeVolume, core: Uint32Array, expanded: Uint32Array,
  basis: readonly [Vector3, Vector3, Vector3], pixels: Uint8Array, layer: number,
): ShadowProjection {
  const [u, v, sun] = basis;
  const { x: sunX, y: sunY, z: sunZ } = sun;
  const bounds = fitShadowBounds(field.core, basis);
  const { minimum, maximum, minX, minY, minZ, maxX, maxY, maxZ } = bounds;
  const history = volume.densityTexture.image.data as Uint8Array;
  const endpoint = volume.fieldMix < 0.5 ? 0 : 1;
  writeCornerGrid(history, endpoint + 2, core, bounds);
  if (field.expanded === field.core) expanded = core;
  else writeCornerGrid(history, endpoint, expanded, bounds);
  // Keep a transparent border around each tile for bilinear filtering.
  const du = (maximum[0]! - minimum[0]) / (TILE_EDGE - 2);
  const dv = (maximum[1]! - minimum[1]) / (TILE_EDGE - 2);
  const startDepth = minimum[2];
  const depthSpan = maximum[2]! - startDepth;
  minimum[0] = minimum[0] - du;
  minimum[1] = minimum[1] - dv;
  const half = SMOKE_EDGE / 2;
  const depthEnd = startDepth + depthSpan;
  const stepX = Math.sign(sunX), stepY = Math.sign(sunY), stepZ = Math.sign(sunZ);
  const inverseX = stepX === 0 ? 0 : 1 / sunX;
  const inverseY = stepY === 0 ? 0 : 1 / sunY;
  const inverseZ = stepZ === 0 ? 0 : 1 / sunZ;
  const cellX = Math.abs(inverseX), cellY = Math.abs(inverseY), cellZ = Math.abs(inverseZ);
  const planeStart = layer * TILE_BYTES;
  pixels.fill(0, planeStart, planeStart + TILE_BYTES);
  for (let y = 1; y < TILE_EDGE - 1; y += 1) {
    const t = minimum[1] + (y + 0.5) * dv;
    for (let x = 1; x < TILE_EDGE - 1; x += 1) {
      const s = minimum[0] + (x + 0.5) * du;
      const originX = u.x * s + v.x * t + half;
      const originY = u.y * s + v.y * t + half;
      const originZ = u.z * s + v.z * t + half;
      if ((stepX === 0 && (originX < minX || originX > maxX))
        || (stepY === 0 && (originY < minY || originY > maxY))
        || (stepZ === 0 && (originZ < minZ || originZ > maxZ))) continue;
      const entry = Math.max(startDepth,
        stepX === 0 ? -Infinity : ((stepX > 0 ? minX : maxX) - originX) * inverseX,
        stepY === 0 ? -Infinity : ((stepY > 0 ? minY : maxY) - originY) * inverseY,
        stepZ === 0 ? -Infinity : ((stepZ > 0 ? minZ : maxZ) - originZ) * inverseZ);
      const exit = Math.min(depthEnd,
        stepX === 0 ? Infinity : ((stepX > 0 ? maxX : minX) - originX) * inverseX,
        stepY === 0 ? Infinity : ((stepY > 0 ? maxY : minY) - originY) * inverseY,
        stepZ === 0 ? Infinity : ((stepZ > 0 ? maxZ : minZ) - originZ) * inverseZ);
      if (exit <= entry) continue;
      let nextX = distanceToCellFace(originX + sunX * exit, sunX, inverseX);
      let nextY = distanceToCellFace(originY + sunY * exit, sunY, inverseY);
      let nextZ = distanceToCellFace(originZ + sunZ * exit, sunZ, inverseZ);
      let depth = exit;
      // The native depth pass traverses from the sun to the first core hit.
      while (depth > entry) {
        if (sampleDensity(core, originX + sunX * depth, originY + sunY * depth, originZ + sunZ * depth)
          > CORE_HIT_DENSITY) break;
        if (nextX <= nextY && nextX <= nextZ) {
          depth = exit - nextX;
          nextX += cellX;
        } else if (nextY <= nextZ) {
          depth = exit - nextY;
          nextY += cellY;
        } else {
          depth = exit - nextZ;
          nextZ += cellZ;
        }
      }
      if (depth <= entry) continue;
      // The four expanded-field taps determine stochastic coverage around that hit.
      // Use the dominant density term of the native noise-modulated transfer.
      let density = 0;
      for (let tap = 0; tap < 4; tap++) {
        const at = depth - tap * BLOCKER_SAMPLE_STEP;
        if (at < entry) break;
        density += sampleDensity(expanded, originX + sunX * at, originY + sunY * at, originZ + sunZ * at);
      }
      const pixel = planeStart + 2 * (x + TILE_EDGE * y);
      const weight = Math.min(1, 6 * density);
      pixels[pixel] = toByte(weight);
      // Premultiply depth so empty texels do not pull the filtered blocker forward.
      pixels[pixel + 1] = toByte(weight * Math.min(1, (depth + BLOCKER_DEPTH_BIAS - startDepth) / depthSpan));
    }
  }
  return {
    minimum: [minimum[0] * SMOKE_CELL, minimum[1] * SMOKE_CELL, minimum[2] * SMOKE_CELL],
    inverseSpan: [1 / (du * TILE_EDGE * SMOKE_CELL), 1 / (dv * TILE_EDGE * SMOKE_CELL), 1 / (depthSpan * SMOKE_CELL)],
  };
}

/** Fits small light-space tiles to active clouds and reprojects only changed shapes. */
export class SmokeSunShadows {
  private readonly cornerGrid = new Uint32Array(CORNER_PLANE * (SMOKE_EDGE + 2));
  private readonly expandedCornerGrid = new Uint32Array(CORNER_PLANE * (SMOKE_EDGE + 2));
  private readonly tiles = Array<ShadowTile | null>(MAX_CASTERS).fill(null);
  private recentProjections = new WeakMap<SmokeVoxelRuns, CachedProjection>();
  private readonly recentSlots: CachedProjection[] = [];
  private nextProjectionSlot = 0;
  private readonly u = new Vector3();
  private readonly v = new Vector3();
  private readonly sun = new Vector3();
  private readonly sourcePosition = new Vector3();
  private readonly basis = [this.u, this.v, this.sun] as const;

  readonly uniforms = {
    smokeShadowAtlas: { value: null as DataArrayTexture | null },
    smokeShadowCount: { value: 0 },
    smokeShadowU: { value: this.u },
    smokeShadowV: { value: this.v },
    smokeShadowSun: { value: this.sun },
    smokeShadowRects: { value: new Float32Array(MAX_CASTERS * 4) },
    smokeShadowDepths: { value: new Float32Array(MAX_CASTERS * 4) },
  };

  setSun(direction: Point3 | null): void {
    this.uniforms.smokeShadowCount.value = 0;
    this.tiles.fill(null);
    this.recentProjections = new WeakMap();
    this.recentSlots.length = 0;
    this.nextProjectionSlot = 0;
    if (direction === null) {
      this.sun.set(0, 0, 0);
      return;
    }
    this.sun.fromArray(direction).normalize();
    const vertical = Math.abs(this.sun.z) > 0.99;
    this.u.set(vertical ? 1 : 0, 0, vertical ? 0 : 1).cross(this.sun).normalize();
    this.v.crossVectors(this.sun, this.u).normalize();
  }

  update(volumes: ReadonlyMap<string, SmokeVolume>): void {
    if (this.sun.lengthSq() === 0) return;
    const uniforms = this.uniforms;
    let count = 0;
    let changed = false;
    for (let layer = 0; layer < MAX_CASTERS; layer += 1) {
      const tile = this.tiles[layer];
      if (tile) {
        const volume = volumes.get(tile.id);
        if (!volume?.object.visible || !volume.shadowField?.core.length) this.tiles[layer] = null;
      }
    }
    for (const [id, volume] of volumes) {
      const field = volume.shadowField;
      if (!volume.object.visible || !field?.core.length) continue;
      if (count === MAX_CASTERS) break;
      let layer = this.tiles.findIndex((tile) => tile?.id === id);
      if (layer === -1) layer = this.tiles.indexOf(null);
      if (layer === -1) continue;
      const atlas = uniforms.smokeShadowAtlas.value ??= this.createAtlas();
      let tile = this.tiles[layer];
      if (tile?.field.core !== field.core || tile.field.expanded !== field.expanded) {
        const projection = this.projectTile(field, volume, atlas.image.data as Uint8Array, layer);
        tile = { id, field, ...projection };
        this.tiles[layer] = tile;
        atlas.addLayerUpdate(layer);
        changed = true;
      }
      const { minimum, inverseSpan } = tile;
      const { x, y, z } = volume.object.position;
      const source = this.sourcePosition.set(x, -z, y);
      const at = count * 4;
      const rects = uniforms.smokeShadowRects.value;
      rects[at] = this.u.dot(source) + minimum[0];
      rects[at + 1] = this.v.dot(source) + minimum[1];
      rects[at + 2] = inverseSpan[0];
      rects[at + 3] = inverseSpan[1];
      const depths = uniforms.smokeShadowDepths.value;
      depths[at] = this.sun.dot(source) + minimum[2];
      depths[at + 1] = inverseSpan[2];
      depths[at + 2] = volume.opacity ** 2;
      depths[at + 3] = layer;
      count += 1;
    }
    uniforms.smokeShadowCount.value = count;
    if (changed) uniforms.smokeShadowAtlas.value!.needsUpdate = true;
  }

  /** Keep a bounded history for replay seeks without retaining old replay shapes. */
  private projectTile(field: SmokeFieldFrame, volume: SmokeVolume, pixels: Uint8Array, layer: number): ShadowProjection {
    const layerStart = layer * TILE_BYTES;
    const previous = this.recentProjections.get(field.expanded);
    if (previous?.core.deref() === field.core) {
      pixels.set(previous.pixels, layerStart);
      return { minimum: previous.minimum, inverseSpan: previous.inverseSpan };
    }

    const projection = projectVoxels(field, volume, this.cornerGrid, this.expandedCornerGrid, this.basis, pixels, layer);
    const slot = this.nextProjectionSlot;
    const replaced = this.recentSlots[slot];
    const discarded = replaced?.expanded.deref();
    if (discarded !== undefined && this.recentProjections.get(discarded) === replaced) {
      this.recentProjections.delete(discarded);
    }
    const savedPixels = replaced?.pixels ?? new Uint8Array(TILE_BYTES);
    savedPixels.set(pixels.subarray(layerStart, layerStart + TILE_BYTES));
    const saved: CachedProjection = {
      ...projection, core: new WeakRef(field.core), expanded: new WeakRef(field.expanded), pixels: savedPixels,
    };
    this.recentSlots[slot] = saved;
    this.recentProjections.set(field.expanded, saved);
    this.nextProjectionSlot = (slot + 1) % RECENT_PROJECTIONS;
    return projection;
  }

  private createAtlas(): DataArrayTexture {
    const texture = new DataArrayTexture(new Uint8Array(TILE_BYTES * MAX_CASTERS),
      TILE_EDGE, TILE_EDGE, MAX_CASTERS);
    texture.format = RGFormat;
    texture.minFilter = texture.magFilter = LinearFilter;
    return texture;
  }

  dispose(): void {
    this.uniforms.smokeShadowAtlas.value?.dispose();
    this.uniforms.smokeShadowAtlas.value = null;
    this.setSun(null);
  }
}

export type SmokeSunShadowUniforms = SmokeSunShadows['uniforms'];

export const SMOKE_SUN_SHADOWS = `
uniform highp sampler2DArray smokeShadowAtlas;
uniform int smokeShadowCount;
uniform vec3 smokeShadowU;
uniform vec3 smokeShadowV;
uniform vec3 smokeShadowSun;
uniform vec4 smokeShadowRects[${MAX_CASTERS}];
uniform vec4 smokeShadowDepths[${MAX_CASTERS}];

float smokeSunTransmission() {
  vec3 world = cameraPosition - vMapView * mat3(viewMatrix);
  vec3 source = vec3(world.x, -world.z, world.y);
  vec2 projected = vec2(dot(source, smokeShadowU), dot(source, smokeShadowV));
  float depth = dot(source, smokeShadowSun);
  float coverage = 0.0;
  for (int i = 0; i < ${MAX_CASTERS}; ++i) {
    if (i >= smokeShadowCount) break;
    vec4 rect = smokeShadowRects[i];
    vec2 uv = (projected - rect.xy) * rect.zw;
    if (any(lessThanEqual(uv, vec2(0.0))) || any(greaterThanEqual(uv, vec2(1.0)))) continue;
    vec4 interval = smokeShadowDepths[i];
    float receiver = (depth - interval.x) * interval.y;
    if (receiver >= 1.0) continue;
    vec2 column = textureLod(smokeShadowAtlas, vec3(uv, interval.w), 0.0).rg;
    // Expected coverage of the depth pass's uniform stochastic discard at full fade weight.
    if (column.r <= 0.425) continue;
    float blocked = min(1.0, 20.0 * column.r - 8.5);
    float ahead = clamp((column.g - receiver * column.r) / (8.0 * interval.y * column.r), 0.0, 1.0);
    coverage += blocked * interval.z * ahead;
  }
  // Calibrate the maximum blocked share to the archived ground receiver.
  return 1.0 - min(${SHADOW_COVERAGE_LIMIT}, coverage);
}
`;
