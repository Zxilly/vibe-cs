import { DataArrayTexture, LinearFilter, Vector3 } from 'three';

import { SMOKE_CELL, SMOKE_EDGE, type SmokeVoxelRuns } from './smokeGrid';
import type { Point3 } from './sceneMath';
import type { SmokeVolume } from './smokeVolume';

const TILE_EDGE = 48;
const MAX_CASTERS = 16;
const CELL_BOUNDARY_EPSILON = 1e-8;
const SHADOW_EDGE_PATH = 17 / (SMOKE_CELL * SMOKE_EDGE);
const SHADOW_EXTINCTION = 45;

interface ShadowTile {
  readonly id: string;
  readonly runs: SmokeVoxelRuns;
  readonly minimum: Point3;
  readonly inverseSpan: Point3;
}

const clampCell = (coordinate: number) => Math.max(0, Math.min(SMOKE_EDGE - 1, Math.floor(coordinate)));
const toByte = (value: number) => Math.round(Math.min(1, Math.max(0, value)) * 255);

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
    const reach = 0.5 * (Math.abs(x) + Math.abs(y) + Math.abs(z));
    minimum[i] = minimum[i]! - reach;
    maximum[i] = maximum[i]! + reach;
  });
  return { minimum, maximum, minX, minY, minZ, maxX, maxY, maxZ };
}

function projectVoxels(
  id: string, runs: SmokeVoxelRuns, grid: Readonly<Uint8Array>, basis: readonly [Vector3, Vector3, Vector3], pixels: Uint8Array, layer: number,
): ShadowTile {
  const [u, v, sun] = basis;
  const { minimum, maximum, minX, minY, minZ, maxX, maxY, maxZ } = fitShadowBounds(runs, basis);
  // Keep a transparent border around each tile for bilinear filtering.
  const du = (maximum[0]! - minimum[0]) / (TILE_EDGE - 2);
  const dv = (maximum[1]! - minimum[1]) / (TILE_EDGE - 2);
  const startDepth = minimum[2];
  const depthSpan = maximum[2]! - startDepth;
  minimum[0] = minimum[0] - du;
  minimum[1] = minimum[1] - dv;
  const half = SMOKE_EDGE / 2;
  const depthEnd = startDepth + depthSpan;
  const strideY = SMOKE_EDGE;
  const strideZ = SMOKE_EDGE ** 2;
  const stepX = Math.sign(sun.x), stepY = Math.sign(sun.y), stepZ = Math.sign(sun.z);
  const inverseX = stepX === 0 ? 0 : 1 / sun.x;
  const inverseY = stepY === 0 ? 0 : 1 / sun.y;
  const inverseZ = stepZ === 0 ? 0 : 1 / sun.z;
  const jumpX = stepX === 0 ? Infinity : Math.abs(inverseX);
  const jumpY = stepY === 0 ? Infinity : Math.abs(inverseY);
  const jumpZ = stepZ === 0 ? Infinity : Math.abs(inverseZ);
  const planeStart = layer * TILE_EDGE ** 2 * 4;
  pixels.fill(0, planeStart, planeStart + TILE_EDGE ** 2 * 4);
  for (let y = 1; y < TILE_EDGE - 1; y += 1) {
    const t = minimum[1] + (y + 0.5) * dv;
    for (let x = 1; x < TILE_EDGE - 1; x += 1) {
      const s = minimum[0] + (x + 0.5) * du;
      const originX = u.x * s + v.x * t + half;
      const originY = u.y * s + v.y * t + half;
      const originZ = u.z * s + v.z * t + half;
      if ((stepX === 0 && (originX < minX || originX >= maxX))
        || (stepY === 0 && (originY < minY || originY >= maxY))
        || (stepZ === 0 && (originZ < minZ || originZ >= maxZ))) continue;
      const entry = Math.max(startDepth,
        stepX === 0 ? -Infinity : ((stepX > 0 ? minX : maxX) - originX) * inverseX,
        stepY === 0 ? -Infinity : ((stepY > 0 ? minY : maxY) - originY) * inverseY,
        stepZ === 0 ? -Infinity : ((stepZ > 0 ? minZ : maxZ) - originZ) * inverseZ);
      const exit = Math.min(depthEnd,
        stepX === 0 ? Infinity : ((stepX > 0 ? maxX : minX) - originX) * inverseX,
        stepY === 0 ? Infinity : ((stepY > 0 ? maxY : minY) - originY) * inverseY,
        stepZ === 0 ? Infinity : ((stepZ > 0 ? maxZ : minZ) - originZ) * inverseZ);
      if (exit <= entry) continue;
      // Enter the first cell on the far side of the boundary.
      const ix = clampCell(originX + sun.x * (entry + CELL_BOUNDARY_EPSILON));
      const iy = clampCell(originY + sun.y * (entry + CELL_BOUNDARY_EPSILON));
      const iz = clampCell(originZ + sun.z * (entry + CELL_BOUNDARY_EPSILON));
      let boundX = stepX === 0 ? Infinity : (ix + Number(stepX > 0) - originX) * inverseX;
      let boundY = stepY === 0 ? Infinity : (iy + Number(stepY > 0) - originY) * inverseY;
      let boundZ = stepZ === 0 ? Infinity : (iz + Number(stepZ > 0) - originZ) * inverseZ;
      let at = ix + strideY * iy + strideZ * iz;
      let depth = entry, opticalLength = 0, first = 0, last = 0;
      // Integrate the density over the distance inside each cell along the sun ray.
      while (depth < exit) {
        const boundary = Math.min(boundX, boundY, boundZ, exit);
        const distance = boundary - depth;
        const density = grid[at]!;
        if (distance > CELL_BOUNDARY_EPSILON && density !== 0) {
          if (opticalLength === 0) first = depth;
          last = boundary;
          opticalLength += distance * (density / 255);
        }
        if (boundary >= exit - CELL_BOUNDARY_EPSILON) break;
        if (boundX === boundary) { boundX += jumpX; at += stepX; }
        if (boundY === boundary) { boundY += jumpY; at += stepY * strideY; }
        if (boundZ === boundary) { boundZ += jumpZ; at += stepZ * strideZ; }
        depth = boundary;
      }
      const pixel = planeStart + 4 * (x + TILE_EDGE * y);
      const thickness = Math.min(1, opticalLength / SMOKE_EDGE);
      pixels[pixel] = toByte(thickness);
      // Weight endpoints so filtered empty pixels do not pull depth forwards.
      pixels[pixel + 1] = toByte(thickness * (first - startDepth) / depthSpan);
      pixels[pixel + 2] = toByte(thickness * (last - startDepth) / depthSpan);
    }
  }
  return {
    id, runs,
    minimum: [minimum[0] * SMOKE_CELL, minimum[1] * SMOKE_CELL, minimum[2] * SMOKE_CELL],
    inverseSpan: [1 / (du * TILE_EDGE * SMOKE_CELL), 1 / (dv * TILE_EDGE * SMOKE_CELL), 1 / (depthSpan * SMOKE_CELL)],
  };
}

/** Fits small light-space tiles to active clouds and reprojects only changed shapes. */
export class SmokeSunShadows {
  private readonly tiles = Array<ShadowTile | null>(MAX_CASTERS).fill(null);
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
      if (tile && !volumes.get(tile.id)?.mesh.visible) this.tiles[layer] = null;
    }
    for (const [id, volume] of volumes) {
      if (!volume.mesh.visible) continue;
      if (count === MAX_CASTERS) break;
      const runs = volume.voxelRuns!;
      let layer = this.tiles.findIndex((tile) => tile?.id === id);
      if (layer === -1) layer = this.tiles.indexOf(null);
      if (layer === -1) continue;
      const atlas = uniforms.smokeShadowAtlas.value ??= this.createAtlas();
      let tile = this.tiles[layer];
      if (tile?.runs !== runs) {
        tile = projectVoxels(id, runs, volume.voxelCells, this.basis, atlas.image.data as Uint8Array, layer);
        this.tiles[layer] = tile;
        atlas.addLayerUpdate(layer);
        changed = true;
      }
      const { minimum, inverseSpan } = tile;
      const { x, y, z } = volume.mesh.position;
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

  private createAtlas(): DataArrayTexture {
    const texture = new DataArrayTexture(new Uint8Array(TILE_EDGE ** 2 * 4 * MAX_CASTERS),
      TILE_EDGE, TILE_EDGE, MAX_CASTERS);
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
  float opticalDepth = 0.0;
  for (int i = 0; i < ${MAX_CASTERS}; ++i) {
    if (i >= smokeShadowCount) break;
    vec4 rect = smokeShadowRects[i];
    vec2 uv = (projected - rect.xy) * rect.zw;
    if (any(lessThanEqual(uv, vec2(0.0))) || any(greaterThanEqual(uv, vec2(1.0)))) continue;
    vec4 interval = smokeShadowDepths[i];
    float receiver = (depth - interval.x) * interval.y;
    if (receiver >= 1.0) continue;
    vec3 column = texture(smokeShadowAtlas, vec3(uv, interval.w)).rgb;
    if (column.r <= 0.0) continue;
    vec2 fromTo = column.gb / column.r;
    float ahead = clamp((fromTo.y - receiver) / max(fromTo.y - fromTo.x, 0.02), 0.0, 1.0);
    float path = column.r * ahead;
    // Fade thin columns without subtracting occupied smoke from thicker ones.
    opticalDepth += path * smoothstep(0.0, ${SHADOW_EDGE_PATH.toFixed(6)}, path) * interval.z;
  }
  return exp2(-${SHADOW_EXTINCTION.toFixed(1)} * opticalDepth);
}
`;
